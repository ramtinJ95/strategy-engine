//! Tessellate shared site assemblies and the ground for drawing and picking.

use super::visibility::{Buildings, Chunk, Room};
use crate::{
    Part, Snapshot, World,
    geometry::{Cast, Paint, PartFrame, RoomWall, Shape, finish, ground, in_units, socket},
    kit::parts::Light,
    kit::villagers::Kind,
    routes::{PATH_RADIUS, ROAD_RADIUS},
};
use bytemuck::{Pod, Zeroable};
use glam::{DVec2, DVec3, Vec2, Vec3};
use std::f32::consts::TAU;

mod cart;
#[cfg(test)]
pub(crate) use cart::{footprint, measure_vehicle};
mod pick;
mod sites;
mod structures;
mod terrain;
mod villager;
pub(crate) use villager::Load;
pub(super) use villager::{CAP_TAG, TUNIC_TAG};

pub(super) const MOVING_FLAG: u32 = 1 << 8;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Vertex {
    pub(super) position: [f32; 3],
    pub(super) paint: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Block {
    center: [f32; 3],
    paint: Paint,
    axes: [[f32; 3]; 3],
}

/// One placement of a shared part (assets/parts.json): its frame as a
/// rest pose, the hub and rate in rad/s, the unit axle and the phase (the
/// angle at presentation time zero; all zero for parts that stay put),
/// then the paint of the part's wall slot. The pose carries the placed
/// slot's paint. The vertex shader turns it to `rate * seconds + phase`
/// about the axle, so a rotor uploads nothing more.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Placed {
    block: Block,
    spin: [f32; 4],
    axle: [f32; 4],
    wall: Paint,
}

/// A light a placed part carries, in the world.
#[derive(Clone)]
pub(super) struct Lit {
    pub at: Vec3,
    /// The side it shines to, or zero for all around.
    pub out: Vec3,
    /// When it is lit among lamps of the same hours, in 0..1.
    pub lead: f32,
    /// The walls of the building it is in, which stop it where they stand.
    /// Their tops are heights in the world here.
    pub walls: std::sync::Arc<[RoomWall]>,
    pub light: &'static Light,
}

/// How a placement moves: the hub and rate, then the axle and phase, from 0.
/// Zero stays put. A phase below 0 marks a hinge that the wind swings it about.
#[derive(Clone, Copy, Default)]
struct Motion {
    spin: [f32; 4],
    axle: [f32; 4],
}

impl Motion {
    fn hinged(at: Vec3, along: Vec3) -> Self {
        Self {
            spin: at.extend(0.).to_array(),
            axle: along.extend(-1.).to_array(),
        }
    }
}

/// Give rebuilt rotor placements the angle their rotor had reached at
/// `now` among the moving placements `before`, so a change of rate
/// continues from the shown pose instead of jumping to where the new rate
/// would have been. A rotor is matched by its hub and axle; a new one
/// starts at rest. Placements that stay put have no axle and never match.
pub(super) fn carry(
    placed: &mut [(crate::kit::parts::PartId, Placed)],
    before: &[Placed],
    now: f32,
) {
    let key = |t: &Placed| {
        let [x, y, z, _] = t.spin.map(f32::to_bits);
        let [a, b, c, _] = t.axle.map(f32::to_bits);
        [x, y, z, a, b, c]
    };
    for (_, t) in placed.iter_mut().filter(|(_, t)| t.turns()) {
        if let Some(old) = before.iter().find(|old| key(old) == key(t)) {
            t.axle[3] = (old.angle(now) - t.spin[3] * now).rem_euclid(TAU);
        }
    }
}

impl Placed {
    /// Whether this placement sits on a rotor, even one at rest.
    pub(super) fn turns(&self) -> bool {
        self.axle[..3] != [0.; 3] && !self.swings()
    }

    /// Whether the wind swings it about a hinge.
    pub(super) fn swings(&self) -> bool {
        self.axle[3] < 0.
    }

    /// Whether its pose changes with the clock: a rotor that turns now.
    pub(super) fn moves(&self) -> bool {
        self.spin[3] != 0.
    }

    /// The angle shown at a presentation time, in [0, TAU).
    pub(super) fn angle(&self, seconds: f32) -> f32 {
        (self.spin[3] * seconds + self.axle[3]).rem_euclid(TAU)
    }

    /// World bounds of everything this placement sweeps, if it turns.
    /// `reach` bounds the part's offsets in metres along its axes.
    pub(super) fn sweep(&self, reach: Vec3) -> Option<[DVec3; 2]> {
        self.moves().then(|| self.around(reach))
    }

    /// World bounds of it at any angle about its hub or hinge.
    fn around(&self, reach: Vec3) -> [DVec3; 2] {
        let [hub @ .., _] = self.spin.map(f64::from);
        let hub = DVec3::from(hub);
        let center = DVec3::from(self.block.center.map(f64::from));
        let reach = (center - hub).length()
            + self
                .block
                .axes
                .iter()
                .map(|a| Vec3::from(*a).length() as f64)
                .sum::<f64>()
            + f64::from(reach.length());
        [hub - reach, hub + reach]
    }
}

/// Shared part meshes. Each corner keeps its recipe anchor and offset,
/// so one mesh fits every placement frame. Placed and wall slots carry
/// marker alphas that the shader replaces with the instance's paints.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct PartVertex {
    pub(super) anchor: [f32; 3],
    pub(super) offset: [f32; 3],
    paint: Paint,
    /// The height it hangs from, a fraction and metres like the others. What
    /// stands is never below it.
    hangs: [f32; 2],
}

pub(super) const PLACED_SLOT: u8 = 255;
pub(super) const WALL_SLOT: u8 = 254;

#[derive(Default)]
pub(super) struct PartMeshes {
    pub vertices: Vec<PartVertex>,
    pub indices: Vec<u32>,
    /// Index range of each part, by PartId.
    pub ranges: Vec<std::ops::Range<u32>>,
}

impl PartMeshes {
    pub(super) fn build() -> Self {
        use crate::kit::parts::{Corner, PartId, Prim, parts};
        let kit = crate::kit::kit().expect("building kit");
        let slots = [[255, 255, 255, PLACED_SLOT], [255, 255, 255, WALL_SLOT]];
        let mut meshes = Self::default();
        for id in 0..parts().len() {
            let start = meshes.indices.len() as u32;
            let id = PartId(id as u16);
            for (prim, hangs) in parts().prims(id).iter().zip(parts().hangs(id)) {
                let base = meshes.vertices.len() as u32;
                let hangs = hangs.unwrap_or([0., -1000.]);
                let mut push = |c: Corner, paint| {
                    meshes.vertices.push(PartVertex {
                        anchor: c.anchor.to_array(),
                        offset: c.offset.to_array(),
                        paint,
                        hangs,
                    })
                };
                match *prim {
                    Prim::Box([lo, hi], surface) => {
                        let paint = crate::geometry::surface_paint(kit, surface, slots);
                        // Corner i takes hi along x, y and z for bits 1, 2 and 4.
                        for i in 0..8 {
                            let pick = |bit, a: f32, b: f32| if i & bit != 0 { b } else { a };
                            let mix = |l: Vec3, h: Vec3| {
                                Vec3::new(pick(1, l.x, h.x), pick(2, l.y, h.y), pick(4, l.z, h.z))
                            };
                            let corner = Corner {
                                anchor: mix(lo.anchor, hi.anchor),
                                offset: mix(lo.offset, hi.offset),
                            };
                            push(corner, paint);
                        }
                        meshes
                            .indices
                            .extend(CUBE.as_flattened().iter().map(|i| base + i));
                    }
                    Prim::Triangle(corners, surface) => {
                        let paint = crate::geometry::surface_paint(kit, surface, slots);
                        for c in corners {
                            push(c, paint);
                        }
                        meshes.indices.extend(base..base + 3);
                    }
                }
            }
            meshes.ranges.push(start..meshes.indices.len() as u32);
        }
        meshes
    }
}

/// Snap a turning rate so that every rotor completes whole turns in one
/// presentation period and the clock wraps without a jump.
pub(super) fn wrapped_rate(rate: f32) -> f32 {
    let period = super::MOTION_PERIOD as f32;
    (rate * period / TAU).round() * TAU / period
}

fn placement_at(
    model: &crate::geometry::Model,
    piece: usize,
) -> Option<&crate::geometry::Placement> {
    let i = model.placements.partition_point(|p| p.pieces.end <= piece);
    model
        .placements
        .get(i)
        .filter(|p| p.pieces.contains(&piece))
}

#[derive(Default)]
pub(super) struct Blocks {
    pub poses: Vec<Block>,
    /// Part placements, grouped by part once the page is complete. Rotor
    /// pieces are placements of the block part.
    pub placed: Vec<(crate::kit::parts::PartId, Placed)>,
    /// World bounds each placement can occupy, for culling.
    pub placed_bounds: Vec<[DVec3; 2]>,
    /// The lights those placements carry.
    pub lights: Vec<Lit>,
    /// The flues they carry.
    pub flues: Vec<super::smoke::Flue>,
    /// Placements in each site's roof, which the eye hides with the roof.
    pub placed_roofs: std::collections::BTreeMap<String, Vec<u32>>,
    pub chunks: Vec<Chunk>,
    pub roofs: std::collections::BTreeMap<String, std::ops::Range<u32>>,
}

impl Blocks {
    /// Takes `from`'s placements with their bounds, lights and flues.
    pub(super) fn copy_placements(&mut self, from: &Blocks) {
        self.placed.clone_from(&from.placed);
        self.placed_bounds.clone_from(&from.placed_bounds);
        self.lights.clone_from(&from.lights);
        self.flues.clone_from(&from.flues);
    }
}

pub(super) const BANK_GREEN: u8 = 151;
pub(super) const BANK_WET_SPAN: f32 = 35.;
const GRASS: Paint = [126, BANK_GREEN, 92, finish::GRASS];
const ROAD: Paint = [186, 139, 88, finish::DIRT];
const PATH: Paint = [225, 185, 124, finish::DIRT];

// Each corner names three offsets from the centre, in evaluation
// order, in [x, y, z, -x, -y, -z]. The tree template carries those
// same three indices, not another implementation of the face layout.
// Keep corner order [a, b, c, d] stable so moving door quads preserve
// their vertex-index UV basis; `BLOCK_FACE_FLIP` reverses the index
// winding of faces 1, 2, 4 so every face is outward CCW.
pub(crate) const BLOCK_FACES: [[[usize; 3]; 4]; 6] = {
    const fn face(axis: usize, u: usize, v: usize) -> [[usize; 3]; 4] {
        [
            [axis, u + 3, v + 3],
            [axis, u, v + 3],
            [axis, u, v],
            [axis, u + 3, v],
        ]
    }
    [
        face(2, 0, 1),
        face(5, 0, 1),
        face(0, 2, 1),
        face(3, 2, 1),
        face(1, 0, 2),
        face(4, 0, 2),
    ]
};

pub(super) const BLOCK_FACE_FLIP: [bool; 6] = [false, true, true, false, true, false];

// Bits 0,1,2 select the positive X,Y,Z side respectively.
pub(super) static CUBE: std::sync::LazyLock<[[u32; 6]; 6]> = std::sync::LazyLock::new(|| {
    std::array::from_fn(|i| {
        let [a, b, c, d] =
            BLOCK_FACES[i].map(|axes| axes.map(|a| [1, 2, 4, 0, 0, 0][a]).iter().sum());
        quad_indices(if BLOCK_FACE_FLIP[i] {
            [a, d, c, b]
        } else {
            [a, b, c, d]
        })
    })
});

// Outward counter-clockwise faces for a right-handed unit cube (bits 0,1,2 = +X,+Y,+Z).
// Used by the instanced Block pipeline with backface culling enabled in the camera pass.
pub(super) const BLOCK_CUBE: [[u32; 6]; 6] = [
    [4, 5, 7, 4, 7, 6], // +z
    [1, 0, 2, 1, 2, 3], // -z
    [5, 1, 3, 5, 3, 7], // +x
    [0, 4, 6, 0, 6, 2], // -x
    [6, 7, 3, 6, 3, 2], // +y
    [0, 1, 5, 0, 5, 4], // -y
];

/// The surface current in m/s that a water paint carries (see finish::water).
#[cfg(any(test, feature = "viewer"))]
pub(super) fn water_current(paint: Paint) -> Option<Vec2> {
    (paint[3] == finish::WATER).then(|| {
        Vec2::from([paint[0], paint[1]].map(|b| (f32::from(b) - 128.) * finish::CURRENT_STEP))
    })
}

/// The paint of one stone or board, lighter or darker by `by` in every
/// channel, so a course of them does not read as one slab.
fn weathered([r, g, b, finish]: Paint, by: i8) -> Paint {
    let [r, g, b] = [r, g, b].map(|c| c.saturating_add_signed(by));
    [r, g, b, finish]
}

pub(super) fn quad_indices([a, b, c, d]: [u32; 4]) -> [u32; 6] {
    [a, b, c, a, c, d]
}

// One 32-byte instance, shared by the colour and sun passes.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct Walker {
    center: [f32; 3],
    // 0.1 mm units cover the 2 m by 3 m body limit with room to spare.
    size: [u16; 2],
    forward: [i16; 2],
    outfit: u32,
    feet: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct BodyVertex {
    vertex: Vertex,
    ankle: f32,
    arm: f32,
    // Height and depth of the hub a wheel turns about; on a body, how far
    // cloth has come below what it hangs from. Zero elsewhere.
    hub: [f32; 2],
}

// One 28-byte instance for a rigid template such as a cart, shared by the
// colour and sun passes. Wheels turn by the distance rolled.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct Rigid {
    // The template origin, on the ground.
    center: [f32; 3],
    // Unit direction of +Z, which may climb or fall with the road.
    forward: [i16; 4],
    rolled: f32,
    outfit: u32,
}

impl Rigid {
    pub(crate) fn pose(center: DVec3, forward: DVec3, rolled: f64, outfit: u32) -> Self {
        let f = forward.normalize();
        Self {
            center: center.as_vec3().to_array(),
            forward: [f.x, f.y, f.z, 0.].map(|v| (v * 32767.).round() as i16),
            rolled: rolled as f32,
            outfit,
        }
    }
}

// Bake local attachments into the shared mesh, not per-resident matrices.
// The parent's arm weight selects the same committed swing in both passes.
#[derive(Clone, Copy)]
pub(super) enum Socket {
    Torso,
    Sleeve(f32),
    Hand(f32),
    Leg(f32),
    Boot(f32),
}

impl Socket {
    pub(super) fn block(
        self,
        mesh: &mut Mesh,
        vertices: &mut Vec<BodyVertex>,
        local: [f64; 3],
        [x, y, z]: [f32; 3],
        paint: Paint,
    ) {
        let (origin, leg, arm) = match self {
            Self::Torso => ([0., 0.51, 0.], 0., 0.),
            Self::Hand(side) | Self::Sleeve(side) => ([0.34 * f64::from(side), 0.39, 0.], 0., side),
            Self::Leg(side) => ([0.16 * f64::from(side), 0.18, 0.], side, 0.),
            Self::Boot(side) => ([0.; 3], side, 0.),
        };
        // Round only the final rest position, as for the original rigid mesh.
        let offset = (DVec3::from(origin) + DVec3::from(local)).as_vec3();
        mesh.oriented_block(
            offset - Vec3::Y * 0.5,
            Vec3::X * (x * 0.5),
            Vec3::Y * (y * 0.5),
            Vec3::Z * (z * 0.5),
            paint,
        );
        vertices.extend(mesh.indices.drain(..).map(|index| {
            let mut vertex = mesh.vertices[index as usize];
            // A boot follows the foot as a whole; only the trouser hem
            // follows the foot. The hip and shoulder stay on the torso.
            let top = vertex.position[1] > offset.y - 0.5;
            let ankle = if matches!(self, Self::Boot(_)) {
                leg
            } else if leg != 0. && !top {
                vertex.position[0] -= offset.x;
                vertex.position[2] = vertex.position[2].signum() * 0.04;
                leg
            } else {
                0.
            };
            let arm = if matches!(self, Self::Sleeve(_)) && top {
                0.
            } else {
                arm
            };
            BodyVertex {
                vertex,
                ankle,
                arm,
                hub: [0.; 2],
            }
        }));
        mesh.vertices.clear();
    }
}

// Signed 10:10:12, low bits first. Round to nearest (ties away from
// zero), saturate each axis independently. Y is relative to box bottom.
fn pack_foot(forward: f64, lateral: f64, y: f64) -> u32 {
    let horizontal = |v: f64| (v * 1024.).round().clamp(-512., 511.) as i32 as u32 & 1023;
    let vertical = (y * 2560.).round().clamp(-2048., 2047.) as i32 as u32;
    horizontal(forward) | horizontal(lateral) << 10 | vertical << 20
}

impl Walker {
    pub(crate) fn hurt(mut self) -> Self {
        self.outfit = crate::kit::villagers::bandaged(self.outfit);
        self
    }

    pub(crate) fn pose(
        kind: Kind,
        id: usize,
        position: DVec3,
        size: DVec3,
        heading: DVec3,
        pose: crate::Pose,
    ) -> Self {
        let side = DVec3::new(-heading.z, 0., heading.x);
        Self {
            center: position.as_vec3().to_array(),
            size: [size.x, size.y].map(|v| (v * 10_000.).round() as u16),
            forward: [heading.x, heading.z].map(|v| (v * 32767.).round() as i16),
            outfit: kind.roll_outfit(id),
            // At a turn an anchor can already be on the next segment.
            // A loaded walk also has wider foot spacing, not a wider body.
            feet: [pose.left, pose.right].map(|foot| {
                let d = foot.position - position;
                pack_foot(d.dot(heading), d.dot(side), d.y + size.y * 0.5)
            }),
        }
    }
}

pub(super) struct Section<'a> {
    pub id: &'a str,
    pub part: Part,
    pub range: std::ops::Range<usize>,
}

#[derive(Default)]
struct Tail {
    indices: Vec<u32>,
    spans: Vec<(usize, Room)>,
}

// Identical clipping cells for index spans and tree instance spans.
pub(super) fn chunks<'a>(
    sites: &mut [(&'a str, &crate::PlacedSite)],
    mut end: usize,
    clip_buildings: bool,
    mut emit: impl FnMut(&'a str, &crate::PlacedSite) -> usize,
) -> Vec<Chunk> {
    let key = |p: DVec2| ((p.y / 16.).floor() as i32, (p.x / 16.).floor() as i32);
    sites.sort_by_key(|(_, s)| key(s.center));
    sites
        .chunk_by(|a, b| key(a.1.center) == key(b.1.center))
        .map(|group| {
            let start = end;
            let [mut lo, mut hi] = group[0].1.model.bounds;
            for &(id, site) in group {
                end = emit(id, site);
                lo = lo.min(site.model.bounds[0]);
                hi = hi.max(site.model.bounds[1]);
            }
            let mut chunk = Chunk::new(start, end, [lo, hi]);
            chunk.has_building = clip_buildings && group.iter().any(|(_, s)| s.door.is_some());
            chunk
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Mesh<'a> {
    pub blocks: Blocks,
    pub vertices: Vec<Vertex>,
    pub moving_vertices: u32,
    // Both section and visibility ranges address this index stream.
    pub indices: Vec<u32>,
    pub chunks: Vec<Chunk>,
    pub buildings: Buildings,
    pub sections: Vec<Section<'a>>,
    /// The indices of every water-finished face, the last run of the page,
    /// tiled by its own chunks (see close_water). Only the camera draws it,
    /// after every solid surface, in its own pass.
    pub water: std::ops::Range<u32>,
    /// Water faces set aside until the page closes, and the end of each
    /// chunk of them with its bounds.
    pub wet: Vec<u32>,
    pub wet_chunks: Vec<(usize, [DVec3; 2])>,
    /// The solved water that turns rotors on instanced shells.
    pub flow: Option<&'a (dyn Fn(DVec2) -> Option<crate::terrain::Water> + Sync)>,
}

impl<'a> Mesh<'a> {
    pub fn datum(wet_side: Option<u16>) -> Self {
        let mut mesh = Self::default();
        // Cover the allowed camera targets plus the widest orthographic view.
        // The entire vertex buffer can then be reused while the camera moves.
        let x = Vec3::X * 30_000.;
        let z = Vec3::Z * 30_000.;
        if let Some(side) = wet_side {
            // Wet patches supply their own complete ground, including
            // the level pass. Leave the bed visible below the datum.
            let a = Vec3::X * f32::from(side / 2);
            let b = Vec3::Z * f32::from(side / 2);
            mesh.quad([-x - z, x - z, x - b, -x - b], GRASS);
            mesh.quad([-x + b, x + b, x + z, -x + z], GRASS);
            mesh.quad([-x - b, -a - b, -a + b, -x + b], GRASS);
            mesh.quad([a - b, x - b, x + b, a + b], GRASS);
        } else {
            mesh.quad([-x - z, x - z, x + z, -x + z], GRASS);
        }
        mesh
    }

    pub fn bytes(&self) -> u64 {
        (self.vertices.len() * size_of::<Vertex>() + self.indices.len() * size_of::<u32>()) as u64
    }

    fn corner(&mut self, point: Vec3, paint: Paint, recent: &mut [u32; 128], retain: bool) -> u32 {
        let [x, y, z] = point.to_array().map(f32::to_bits);
        let key = x ^ y.rotate_left(11) ^ z.rotate_left(22) ^ u32::from_le_bytes(paint);
        let mut i = (key.wrapping_mul(0x9e3779b9) >> 25) as usize;
        for _ in 0..recent.len() {
            let Some(old) = self.vertices.get(recent[i] as usize) else {
                break;
            };
            if old.paint == paint && old.position == point.to_array() {
                return recent[i];
            }
            if !retain {
                break;
            }
            i = (i + 1) % recent.len();
        }
        recent[i] = self.vertex(point, paint);
        recent[i]
    }

    fn vertex(&mut self, point: Vec3, paint: Paint) -> u32 {
        super::atlas::check_code(paint[3]);
        let index = self.vertices.len() as u32;
        self.vertices.push(Vertex {
            position: point.to_array(),
            paint,
        });
        index
    }

    fn face(&mut self, corners: [u32; 4]) {
        self.indices.extend(quad_indices(corners));
    }

    fn quad(&mut self, points: [Vec3; 4], paint: Paint) {
        let face = points.map(|v| self.vertex(v, paint));
        self.face(face);
    }

    fn oriented_block(&mut self, center: Vec3, x: Vec3, y: Vec3, z: Vec3, paint: Paint) {
        // Axis-aligned faces share the exact same eight corners. Keep the
        // old per-face evaluation order on rotated parts where reassociating
        // f32 additions can move a corner (and change a hit at a seam).
        if x.y == 0. && x.z == 0. && y.x == 0. && y.z == 0. && z.x == 0. && z.y == 0. {
            let base = self.vertices.len() as u32;
            for dz in [-z, z] {
                for dy in [-y, y] {
                    self.vertex(center + dz + dy - x, paint);
                    self.vertex(center + dz + dy + x, paint);
                }
            }
            for face in *CUBE {
                self.indices.extend(face.map(|i| base + i));
            }
            return;
        }
        self.block_faces(center, x, y, z, paint);
    }

    // A squared timber between two points, its width kept horizontal.
    fn beam(&mut self, origin: Vec3, from: Vec3, to: Vec3, [w, d]: [f32; 2], paint: Paint) {
        let half = (to - from) * 0.5;
        let x = Vec3::Y.cross(half).try_normalize().unwrap_or(Vec3::X) * (w * 0.5);
        let y = half.cross(x).normalize() * (d * 0.5);
        self.oriented_block(origin + from + half, x, y, half, paint);
    }

    // Rim segments, spokes and a hub, all in the plane across the X axis.
    fn wheel(&mut self, origin: Vec3, hub: Vec3, width: f32, rim: f32, spokes: u8, paint: Paint) {
        let radius = hub.y;
        let x = Vec3::X * (width * 0.5);
        let ray = |turn: f32| {
            let (sin, cos) = (TAU * turn).sin_cos();
            (Vec3::new(0., cos, sin), Vec3::new(0., -sin, cos))
        };
        let segments = 2 * u32::from(spokes);
        let chord = TAU * radius / segments as f32;
        for i in 0..segments {
            let (out, along) = ray((i as f32 + 0.5) / segments as f32);
            let center = origin + hub + out * (radius - rim * 0.5);
            self.oriented_block(center, x, out * (rim * 0.5), along * (chord * 0.55), paint);
        }
        let spoke = radius - rim;
        for i in 0..spokes {
            let (out, along) = ray(f32::from(i) / f32::from(spokes));
            let center = origin + hub + out * (spoke * 0.5);
            self.oriented_block(
                center,
                x * 0.6,
                out * (spoke * 0.5),
                along * (rim * 0.3),
                paint,
            );
        }
        let boss = Vec3::splat(rim * 0.9);
        self.oriented_block(
            origin + hub,
            x * 1.8,
            Vec3::Y * boss.y,
            Vec3::Z * boss.z,
            paint,
        );
    }

    // Join clipped-corner sections with quads, like the faces of a kit
    // block. Offset the centres to lean the profile to one side.
    fn turned(&mut self, origin: Vec3, rows: &[[f32; 5]], paint: Paint) {
        let ring = |[x, y, z, w, d]: [f32; 5]| {
            [
                (-0.55, -1.),
                (0.55, -1.),
                (1., -0.55),
                (1., 0.55),
                (0.55, 1.),
                (-0.55, 1.),
                (-1., 0.55),
                (-1., -0.55),
            ]
            .map(|(u, v)| origin + Vec3::new(x + u * w, y, z + v * d))
        };
        assert!(rows.len() >= 2);
        let mut lower = ring(rows[0]);
        for row in &rows[1..] {
            let upper = ring(*row);
            for i in 0..8 {
                let j = (i + 1) % 8;
                self.quad([lower[i], lower[j], upper[j], upper[i]], paint);
            }
            lower = upper;
        }
        for cap in [ring(rows[0]), lower] {
            for i in [1, 3, 5] {
                self.quad([cap[0], cap[i], cap[i + 1], cap[i + 2]], paint);
            }
        }
    }

    fn block_faces(&mut self, center: Vec3, x: Vec3, y: Vec3, z: Vec3, paint: Paint) {
        let axes = [x, y, z, -x, -y, -z];
        for (face, flip) in BLOCK_FACES.into_iter().zip(BLOCK_FACE_FLIP) {
            let [a, b, c, d] =
                face.map(|[i, j, k]| self.vertex(center + axes[i] + axes[j] + axes[k], paint));
            self.face(if flip { [a, d, c, b] } else { [a, b, c, d] });
        }
    }

    fn disc(&mut self, c: Vec3, paint: Paint, rim: impl Fn(Vec2) -> Vec3) {
        let ring = |i: u32| {
            let (sin, cos) = (TAU * i as f32 / 16.).sin_cos();
            rim(Vec2::new(cos, sin))
        };
        let center = self.vertex(c, paint);
        let mut a = self.vertex(ring(0), paint);
        for i in 1..=16 {
            let b = self.vertex(ring(i), paint);
            self.indices.extend([center, a, b]);
            a = b;
        }
    }
}

#[cfg(test)]
mod tests;
