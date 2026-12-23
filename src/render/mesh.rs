//! Tessellate shared site assemblies and the ground for drawing and picking.

use super::visibility::{Buildings, Chunk, Room};
use crate::{
    Part, Snapshot, World,
    geometry::{Cast, Paint, RoomWall, Shape, finish, ground},
    kit::parts::Light,
    kit::villagers::Kind,
    routes::{PATH_RADIUS, ROAD_RADIUS},
};
use bytemuck::{Pod, Zeroable};
use glam::{DVec2, DVec3, Vec2, Vec3};
use std::f32::consts::TAU;

mod cart;
#[cfg(test)]
pub(crate) use cart::footprint;
pub(crate) use cart::measure_vehicle;
mod villager;
pub(crate) use villager::Load;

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

/// Where a part is placed: its middle, its axes and its half size.
type PartFrame = (Vec3, [Vec3; 3], Vec3);

fn turned(units: [Vec3; 3], v: Vec3) -> Vec3 {
    units[0] * v.x + units[1] * v.y + units[2] * v.z
}

/// A spot of a part in the world, and what sets it apart from the like of it
/// on other parts, in 0..1.
fn socket((center, units, half): PartFrame, c: crate::kit::parts::Corner) -> (Vec3, f32) {
    let at = center + turned(units, c.anchor * half + c.offset);
    // Any even spread over the lamps of a street will do.
    (
        at,
        (at.x * 0.377 + at.z * 0.619 + at.y * 0.23).rem_euclid(1.),
    )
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

const GRASS: Paint = [126, 151, 92, finish::GRASS];
const ROAD: Paint = [186, 139, 88, finish::DIRT];
const PATH: Paint = [225, 185, 124, finish::DIRT];

// Each corner names three offsets from the centre, in evaluation
// order, in [x, y, z, -x, -y, -z]. The tree template carries those
// same three indices, not another implementation of the face layout.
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

// Bits 0,1,2 select the positive X,Y,Z side respectively.
pub(super) static CUBE: std::sync::LazyLock<[[u32; 6]; 6]> = std::sync::LazyLock::new(|| {
    BLOCK_FACES
        .map(|face| quad_indices(face.map(|axes| axes.map(|i| [1, 2, 4, 0, 0, 0][i]).iter().sum())))
});

/// The surface current in m/s that a water paint carries (see finish::water).
#[cfg(any(test, feature = "viewer"))]
pub(super) fn water_current(paint: Paint) -> Option<Vec2> {
    (paint[3] == finish::WATER).then(|| {
        Vec2::from([paint[0], paint[1]].map(|b| (f32::from(b) - 128.) * finish::CURRENT_STEP))
    })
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

    pub fn base_ground(world: &World) -> Self {
        let mut mesh = Self::datum(
            world
                .relief
                .as_ref()
                .filter(|f| f.grid.water.is_some())
                .map(|f| f.plan.side),
        );
        if let Some(field) = &world.relief {
            mesh.add_terrain(&field.grid, &field.fills, Some(field));
            for &fill in &field.fills {
                let start = mesh.indices.len();
                for (face, wall) in fill.faces(field) {
                    let paint = if wall {
                        [148, 135, 118, finish::STONE]
                    } else {
                        [151, 148, 101, finish::SCREE]
                    };
                    let indices = face.map(|p| mesh.vertex(p, paint));
                    mesh.indices.extend(indices);
                }
                mesh.chunks
                    .push(Chunk::new(start, mesh.indices.len(), fill.envelope(field)));
            }
        }
        if let Some(t) = world.terrace {
            mesh.terrace(t);
        }
        mesh
    }

    pub fn ground(world: &'a World) -> Self {
        let mut mesh = Self::base_ground(world);
        for (id, span) in world.spans.iter() {
            let start = mesh.indices.len();
            mesh.span(id, *span, world.spans.links(id));
            // Include the painted landing ribbons and their round caps.
            let [mut lo, mut hi] = span.envelope();
            let [_, across] = span.axes();
            let axis = [0, 2][across]; // XZ → XYZ
            lo[axis] -= 1. + ROAD_RADIUS;
            hi[axis] += 1. + ROAD_RADIUS;
            if span.north_terrace_x.is_some() {
                lo.z -= 2. * ROAD_RADIUS;
            }
            hi.y += 0.02;
            mesh.chunks
                .push(Chunk::new(start, mesh.indices.len(), [lo, hi]));
        }
        mesh
    }

    pub fn add_terrain(
        &mut self,
        field: &crate::terrain::Lattice,
        fills: &[crate::Fill],
        ground: Option<&crate::terrain::Field>,
    ) {
        let mut recent = [u32::MAX; 128];
        for tri in field.base_faces() {
            let face = tri.map(|p| self.corner(p, GRASS, &mut recent, false));
            self.indices.extend(face);
        }
        // One vertex per referenced lattice point, even on tile seams.
        let mut corners = vec![None; field.sample_count()];
        for (bounds, triangles) in field.patches(fills) {
            let start = self.indices.len();
            for triangle in triangles {
                // Face the cut in masonry, including its submerged portion.
                // Keep the solved bank geometry and the natural bed beyond.
                let lining = field
                    .water
                    .as_ref()
                    .is_some_and(|w| triangle.iter().any(|&i| w[i].depth > 0.))
                    && ground
                        .is_some_and(|g| triangle.iter().any(|&i| g.race_cut(field.vertex(i))));
                let face = triangle.map(|i| {
                    if lining {
                        return self.vertex(field.vertex(i), [109, 106, 91, finish::STONE]);
                    }
                    *corners[i].get_or_insert_with(|| {
                        let w = field.water.as_ref().map_or(0., |s| s[i].wetness);
                        self.vertex(
                            field.vertex(i),
                            [
                                (126. - 15. * w) as u8,
                                (151. - 35. * w) as u8,
                                (92. - 12. * w) as u8,
                                finish::SCREE,
                            ],
                        )
                    })
                });
                self.indices.extend(face);
                if field.water.is_some() {
                    for tri in field.water_faces(triangle) {
                        // The bed meets the surface at a clipped bank.
                        // A face average draws triangles across narrow races.
                        let face = tri.map(|p| {
                            let (current, depth) = field.flow_on(triangle, p);
                            let deep = (depth * 1.86).clamp(0., 1.);
                            self.corner(p, finish::water(current, deep), &mut recent, false)
                        });
                        self.wet.extend(face);
                    }
                }
            }
            self.chunks
                .push(Chunk::new(start, self.indices.len(), bounds));
            self.close_wet_chunk(bounds);
        }
    }

    fn close_wet_chunk(&mut self, bounds: [DVec3; 2]) {
        if self.wet_chunks.last().map_or(0, |&(end, _)| end) < self.wet.len() {
            self.wet_chunks.push((self.wet.len(), bounds));
        }
    }

    /// Append the water faces set aside, whatever drew them, as the
    /// page's last run.
    pub fn close_water(&mut self) {
        let start = self.indices.len();
        let mut from = start;
        for (end, bounds) in self.wet_chunks.drain(..) {
            self.chunks.push(Chunk::new(from, start + end, bounds));
            from = start + end;
        }
        self.indices.append(&mut self.wet);
        self.water = start as u32..self.indices.len() as u32;
    }

    pub fn bytes(&self) -> u64 {
        (self.vertices.len() * size_of::<Vertex>() + self.indices.len() * size_of::<u32>()) as u64
    }

    pub fn with_ribbons(mut self, scene: &Snapshot<'a>) -> Self {
        // Like the built-in upper link, paint over a removable cap must
        // disappear with it. Keep one contiguous exclusion per span.
        let mut lifted = std::collections::BTreeMap::<_, Vec<_>>::new();
        let roads = scene.roads().map(|r| (r, r.radius(), 0.02, ROAD));
        let paths = scene
            .paths
            .values()
            .flatten()
            .map(|r| (r, PATH_RADIUS, 0.012, PATH));
        for (road, radius, offset, paint) in roads.chain(paths) {
            let level = road.owner(scene.world);
            if let crate::Road::Native { native_width, .. } = road {
                let field = scene.world.relief.as_ref().expect("native road on relief");
                field
                    .native_ribbon(road, *native_width, |face| {
                        let indices =
                            face.map(|p| self.vertex(p.as_vec3() + Vec3::Y * offset, paint));
                        self.indices.extend(indices);
                    })
                    .expect("validated native road");
                continue;
            }
            let y = scene.world.road_height(road[0], level) as f32 + offset;
            let Some(span) = scene.world.spans.get(level) else {
                self.ribbon(road, radius as f32, y, paint);
                continue;
            };
            // The gap runs the full depth of this deck. Split crossing
            // strokes one radius back so the remaining round ends rest
            // on rock, even when both endpoints are far from the gap.
            let gap = span.opening().expanded(radius);
            if !road.windows(2).any(|p| gap.cuts(p[0], p[1])) {
                self.ribbon(road, radius as f32, y, paint);
                continue;
            }
            let [along, _] = span.axes();
            let (lo, hi) = (gap.min[along], gap.max[along]);
            for edge in road.windows(2) {
                let (mut a, mut b) = (edge[0], edge[1]);
                if a[along] > b[along] {
                    std::mem::swap(&mut a, &mut b);
                }
                if b[along] <= lo || a[along] >= hi {
                    self.ribbon(&[a, b], radius as f32, y, paint);
                    continue;
                }
                if a[along] < lo {
                    let end = a.lerp(b, (lo - a[along]) / (b[along] - a[along]));
                    self.ribbon(&[a, end], radius as f32, y, paint);
                    a = end;
                }
                if b[along] > hi {
                    let start = a.lerp(b, (hi - a[along]) / (b[along] - a[along]));
                    self.ribbon(&[start, b], radius as f32, y, paint);
                    b = start;
                }
                lifted
                    .entry(level)
                    .or_default()
                    .push(([a, b], radius, y, paint));
            }
        }
        if let Some(field) = &scene.world.relief
            && !field.decks.is_empty()
        {
            // A deck's sides stay open wherever an admitted leg meets them.
            // Only a decked world is admitted with its graph.
            let legs = scene.walked_bodies();
            for deck in field.decks.iter() {
                self.deck(deck, field, &legs, |_| true);
            }
        }
        if let Some(field) = &scene.world.relief {
            self.retaining(field, |_| true);
        }
        for (id, lines) in lifted {
            let start = self.indices.len();
            for (edge, radius, y, paint) in lines {
                self.ribbon(&edge, radius as f32, y, paint);
            }
            self.sections.push(Section {
                id,
                part: Part::Roof,
                range: start..self.indices.len(),
            });
        }
        self
    }

    /// Yard props ride with the ribbons that they keep clear of, so they
    /// are rebuilt whenever a road, path or plot changes. Each is one
    /// instance of its shared part, culled with its 16 m cell; a broken one
    /// is drawn by the piece.
    pub(crate) fn with_dressing<'p>(
        mut self,
        props: impl Iterator<Item = &'p crate::PlacedSite>,
    ) -> Self {
        let unit = crate::kit::parts::parts().id("block");
        for site in props {
            let model = &site.model;
            for p in &model.placements {
                // A light goes out with the part it burns in.
                let on = |l: &Light| l.of.as_deref().is_none_or(|of| site.holds(of));
                let at = (p.center, p.units, p.half);
                self.shine(p.part, at, &Default::default(), on);
            }
            // A whole prop has a placement for each of its fittings; what is left
            // of a broken one hangs still.
            let whole = site.plan.broken.is_empty();
            let mut fittings = site
                .dressing()
                .filter(|_| whole)
                .into_iter()
                .flat_map(|p| &p.fittings);
            for (i, &(shape, paint)) in model.pieces.iter().enumerate() {
                let mut motion = Motion::default();
                let (part, axes, center, [paint, wall]) = match (placement_at(model, i), shape) {
                    (Some(p), _) if p.pieces.start != i => continue,
                    (Some(p), _) => {
                        if let Some((f, hinge)) = fittings.next().and_then(|f| Some((f, f.hinge?)))
                        {
                            motion = Motion::hinged(
                                p.center + turned(p.units, hinge.at - f.center),
                                turned(p.units, hinge.along),
                            );
                        }
                        let axes = [0, 1, 2].map(|k| p.units[k] * p.half[k]);
                        (p.part, axes, p.center, p.slots)
                    }
                    (None, Shape::Block { center, axes }) => (unit, axes, center, [paint, [0; 4]]),
                    (None, Shape::Triangle(points)) => {
                        let face = points.map(|p| self.vertex(p, paint));
                        self.indices.extend(face);
                        continue;
                    }
                };
                let pose = Block {
                    center: center.to_array(),
                    paint,
                    axes: axes.map(|a| a.to_array()),
                };
                self.push_placed(part, pose, wall, motion, model.bounds);
            }
        }
        self.group_placements();
        self
    }

    /// Paint the native ribbons on ground that supplies its own cell corners,
    /// at the same lift as the resident ribbon. See `relief::paint_ribbon`.
    pub(crate) fn native_ribbons<'r>(
        mut self,
        roads: impl Iterator<Item = &'r crate::Road>,
        ground: Option<&crate::terrain::Field>,
        mut cell: impl FnMut(DVec2) -> Option<[DVec3; 4]>,
    ) -> Result<Self, &'static str> {
        for road in roads {
            if let crate::Road::Native { native_width, .. } = road {
                crate::terrain::paint_ribbon(road, *native_width, ground, &mut cell, |face| {
                    let indices = face.map(|p| self.vertex(p.as_vec3() + Vec3::Y * 0.02, ROAD));
                    self.indices.extend(indices);
                })?;
            }
        }
        Ok(self)
    }

    pub fn ribbons_at<'r>(
        mut self,
        roads: impl Iterator<Item = &'r crate::Road>,
        paths: impl Iterator<Item = &'r [DVec2]>,
        fitted: impl Iterator<Item = [Vec3; 3]>,
        elevation: impl Fn(DVec2) -> f32,
    ) -> Self {
        for road in roads {
            self.ribbon(road, road.radius() as f32, elevation(road[0]) + 0.02, ROAD);
        }
        for path in paths {
            self.ribbon(path, PATH_RADIUS as f32, elevation(path[0]) + 0.012, PATH);
        }
        for face in fitted {
            let indices = face.map(|p| self.vertex(p + Vec3::Y * 0.012, PATH));
            self.indices.extend(indices);
        }
        self
    }

    #[cfg(test)]
    pub fn sites(sites: &mut [(&'a str, &crate::PlacedSite)]) -> Self {
        Self::default().with_sites::<false>(sites)
    }

    // REFERENCE is instantiated only by the original-order graphics oracle.
    pub fn with_sites<const REFERENCE: bool>(
        mut self,
        sites: &mut [(&'a str, &crate::PlacedSite)],
    ) -> Self {
        debug_assert!(self.chunks.is_empty());
        let mesh = &mut self;
        let mut moving = Self::default();
        let mut tails = [Tail::default(), Tail::default()];
        mesh.chunks = chunks(sites, mesh.indices.len(), !REFERENCE, |id, site| {
            let start = mesh.indices.len();
            let first = mesh.sections.len();
            mesh.site(
                id,
                site,
                Some(&mut moving),
                !REFERENCE && (site.workshop() || site.defence()),
            );
            if !REFERENCE && site.door.is_some() {
                // Only fitted shells have the closed envelope and glazed
                // bays checked by the assembly sweeps.
                if site.construction.is_some() {
                    mesh.detach_room(first, site, &mut tails);
                }
                mesh.buildings.shells.push(Chunk::new(
                    start,
                    mesh.indices.len(),
                    site.model.bounds,
                ));
            }
            mesh.indices.len()
        });
        // The sun always keeps hearths, so spatial neighbours clip
        // together. Furnishings have direction-dependent exposure.
        tails[1]
            .spans
            .sort_by_key(|(_, room)| room.furnishing_order());
        for Tail { indices, spans } in tails {
            for (j, mut room) in spans {
                let start = mesh.indices.len();
                mesh.indices.extend_from_slice(
                    &indices[room.range.start as usize..room.range.end as usize],
                );
                let end = mesh.indices.len();
                let section = &mut mesh.sections[j];
                section.range = start..end;
                room.range = start as u32..end as u32;
                mesh.buildings.rooms.push(room);
            }
        }
        // Moving quads occupy a contiguous tail of the same vertex buffer.
        // Only rebase their indices: section and culling ranges stay intact.
        let first = mesh.vertices.len() as u32;
        mesh.moving_vertices = moving.vertices.len() as u32;
        for section in &mesh.sections {
            if section.part == Part::Door {
                for i in &mut mesh.indices[section.range.clone()] {
                    *i += first;
                }
            }
        }
        mesh.vertices.extend(moving.vertices);
        mesh.group_placements();
        self
    }

    // The fitted builder finishes with hearth, optional furniture, roof.
    // Slide only the roof forward. Section order and vertex IDs (including
    // the moving door tail) are unchanged; rebase each tail at page end.
    fn detach_room(&mut self, first: usize, site: &crate::PlacedSite, tails: &mut [Tail; 2]) {
        // Only a final Roof allows detachment, as before. without_roof
        // leaves Interior last, so the room stays in the shell for eye and sun.
        let Some((roof, body)) = self.sections[first..]
            .split_last_mut()
            .filter(|(last, _)| last.part == Part::Roof)
        else {
            return;
        };
        let shell = [Part::Floor, Part::Wall, Part::Door, Part::Door];
        let Some((prefix, room)) = body.split_at_checked(shell.len()) else {
            return;
        };
        if !prefix.iter().map(|s| s.part).eq(shell)
            || !(1..=tails.len()).contains(&room.len())
            || room.iter().any(|s| s.part != Part::Interior)
        {
            return;
        }
        for (j, section) in room.iter().enumerate() {
            let src = &self.indices[section.range.clone()];
            let corners = src
                .iter()
                .map(|&v| Vec3::from(self.vertices[v as usize].position));
            let tail = &mut tails[j];
            let start = tail.indices.len() as u32;
            tail.indices.extend_from_slice(src);
            let group = Room::new(
                site,
                self.buildings.shells.len(),
                j == 0,
                corners,
                start..tail.indices.len() as u32,
            );
            tail.spans.push((first + shell.len() + j, group));
        }
        let start = room[0].range.start;
        self.indices.copy_within(roof.range.clone(), start);
        roof.range = start..start + roof.range.len();
        self.indices.truncate(roof.range.end);
    }

    fn span(&mut self, id: &'a str, span: crate::Span, links: crate::Crossing) {
        let [first, last, cap] = span.slabs_over(span.extent());
        self.rock(first, finish::ROCK);
        self.rock(last, finish::ROCK);
        if let Some(f) = span.flight() {
            self.stairs(f, span.height, finish::STONE);
        }
        self.crossing(links.ground, 0.02);
        for grade in links.grades() {
            self.crossing(grade, span.top() as f32 + 0.02);
        }
        // The cap and its road are one eye-only exclusion. The sun
        // still sees the entire terrain page and casts into the passage.
        let start = self.indices.len();
        self.rock(cap, finish::STONE);
        self.crossing(links.upper, span.top() as f32 + 0.02);
        self.sections.push(Section {
            id,
            part: Part::Roof,
            range: start..self.indices.len(),
        });
    }

    // The reserved ends of a crossing are measured in f64. Apply the
    // full offset before rounding, including on the landing discs.
    fn crossing(&mut self, [a, b]: [DVec2; 2], height: f32) {
        let offset = if a.x == b.x { DVec2::X } else { -DVec2::Y } * ROAD_RADIUS;
        self.quad(
            [a - offset, b - offset, b + offset, a + offset].map(|p| ground(p, height)),
            ROAD,
        );
        self.landing(a, height);
        self.landing(b, height);
    }

    fn landing(&mut self, p: DVec2, height: f32) {
        self.disc(ground(p, height), ROAD, |d| {
            ground(p + d.as_dvec2() * ROAD_RADIUS, height)
        });
    }

    // Round each face once, rather than recovering the minimum from
    // max - width in f32. The latter can lose the gap near the origin.
    fn slab_top(s: &crate::terrain::Slab) -> [Vec3; 4] {
        let a = s.min.as_vec3();
        let b = s.max.as_vec3();
        [
            Vec3::new(a.x, b.y, a.z),
            Vec3::new(b.x, b.y, a.z),
            b,
            Vec3::new(a.x, b.y, b.z),
        ]
    }

    fn rock(&mut self, s: crate::terrain::Slab, finish: u8) {
        let h = Vec3::Y * (s.max.y as f32 - s.min.y as f32);
        let stone = [148, 135, 118, finish];
        let top = Self::slab_top(&s);
        self.quad(top, GRASS);
        self.quad(top.map(|p| p - h), stone);
        for i in 0..4 {
            let (a, b) = (top[i], top[(i + 1) % 4]);
            self.quad([a - h, b - h, b, a], stone);
        }
    }

    fn terrace(&mut self, t: crate::Terrace) {
        let shelf = t.slabs().next().unwrap();
        let top = Self::slab_top(&shelf);
        let [_, _, b, a] = top;
        let h = Vec3::Y * b.y;
        self.quad(top, GRASS);
        self.quad([a - h, b - h, b, a], [148, 135, 118, finish::STONE]);
        self.stairs(t.flight(), t.rise(), finish::PLAIN);
    }

    fn stairs(&mut self, t: crate::terrain::Flight, height: f64, tread: u8) {
        let stone = [148, 135, 118, finish::STONE];
        for (i, s) in t.treads().enumerate() {
            let top = Self::slab_top(&s);
            let [nw, ne, b, a] = top;
            let h = Vec3::Y * b.y;
            let surface = if i % 2 == 1 {
                [211, 191, 151, tread]
            } else {
                [193, 175, 139, tread]
            };
            self.quad(top, surface);
            self.quad([a - h, b - h, b, a], stone);
            for (south, north) in [(a, nw), (b, ne)] {
                self.quad([south - h, north - h, north, south], stone);
            }
        }
        let [top, bottom] = t.landings();
        // Keep the ground ribbons on their level. The treads themselves
        // supply the sloping connection; never drape a road over them.
        for (p, end, y) in [(top, t.edge_z, height), (bottom, t.toe(), 0.)] {
            let h = y as f32 + 0.02;
            let b = DVec2::new(t.stair_x, end);
            let x = DVec2::X * ROAD_RADIUS;
            self.quad([p - x, p + x, b + x, b - x].map(|q| ground(q, h)), ROAD);
            self.landing(p, h);
        }
    }

    fn site(
        &mut self,
        id: &'a str,
        site: &crate::PlacedSite,
        mut moving: Option<&mut Self>,
        instance_shell: bool,
    ) {
        let model = &site.model;
        let first = self.blocks.poses.len();
        // Adjacent facets on a crown or rock share many corners. A
        // match requires identical position and material. Raised crowns
        // retain all their corners to bound the upload size of a page.
        let mut recent = [u32::MAX; 128];
        let rates: Vec<f32> = model
            .rotors
            .iter()
            .map(|r| self.flow.map_or(0., |water| wrapped_rate(r.rate(water))))
            .collect();
        for (k, (part, pieces)) in model.parts().enumerate() {
            // Tree parts carry no section and so no rotor pieces.
            let base = model.sections.get(k).map(|s| s.range.start);
            let block_start = self.blocks.poses.len();
            let start = self.indices.len();
            // Gate poses replace the entire model on a closure; they never
            // use the continuously hinged door vertex buffer.
            let instance_blocks = instance_shell
                && (matches!(part, Part::Floor | Part::Wall | Part::Roof) || site.gate());
            for (j, (shape, paint)) in pieces.enumerate() {
                let index = base.map(|base| base + j);
                // Every rotor turns as one instanced rigid body, whatever
                // the site; without solved water (picking) it stands at rest.
                let motion = index
                    .and_then(|i| model.rotors.iter().position(|r| r.pieces.contains(&i)))
                    .map(|k| Motion {
                        spin: model.rotors[k].hub.extend(rates[k]).to_array(),
                        axle: model.rotors[k].axle.extend(0.).to_array(),
                    });
                // Drawing instances each shared part once. The picker
                // walks the pieces of a placement that stays put; it picks
                // a rotor by the volume it sweeps.
                if (moving.is_some() || motion.is_some())
                    && let Some(placement) = index.and_then(|i| placement_at(model, i))
                {
                    if index == Some(placement.pieces.start) {
                        let motion = motion.unwrap_or_default();
                        self.place(id, site, part, placement, motion);
                    }
                    continue;
                }
                let piece = self.indices.len();
                if let Some(motion) = motion {
                    let Shape::Block {
                        center,
                        axes: [x, y, z],
                    } = shape
                    else {
                        panic!("rotor pieces must be blocks");
                    };
                    super::atlas::check_code(paint[3]);
                    let block = Block {
                        center: center.to_array(),
                        paint,
                        axes: [x, y, z].map(|v| v.to_array()),
                    };
                    let block_part = crate::kit::parts::parts().id("block");
                    self.push_placed(block_part, block, paint, motion, model.bounds);
                    continue;
                }
                if part == Part::Door
                    && !instance_blocks
                    && let Some(leaf) = moving.as_deref_mut()
                {
                    let Shape::Block {
                        center,
                        axes: [x, y, z],
                    } = shape
                    else {
                        panic!("door faces require quad corners");
                    };
                    // Even closed, each face needs its own ordered corners.
                    leaf.block_faces(center, x, y, z, paint);
                    self.indices.append(&mut leaf.indices);
                    continue;
                }
                match shape {
                    Shape::Triangle(points) => {
                        let face = points
                            .map(|p| self.corner(p, paint, &mut recent, model.tree.is_some()));
                        self.indices.extend(face);
                    }
                    Shape::Block {
                        center,
                        axes: [x, y, z],
                    } => {
                        // Keep hinged quads and room tails on their existing
                        // paths. Only static solids repeat.
                        if instance_blocks && paint[3] != finish::WATER {
                            super::atlas::check_code(paint[3]);
                            self.blocks.poses.push(Block {
                                center: center.to_array(),
                                paint,
                                axes: [x, y, z].map(|v| v.to_array()),
                            });
                            continue;
                        }
                        self.oriented_block(center, x, y, z, paint);
                    }
                }
                if paint[3] == finish::WATER {
                    let face: Vec<_> = self.indices.drain(piece..).collect();
                    self.wet.extend(face);
                }
            }
            if part == Part::Roof && block_start < self.blocks.poses.len() {
                self.blocks.roofs.insert(
                    id.to_owned(),
                    block_start as u32..self.blocks.poses.len() as u32,
                );
            }
            self.sections.push(Section {
                id,
                part,
                range: start..self.indices.len(),
            });
        }
        if first < self.blocks.poses.len() {
            self.blocks
                .chunks
                .push(Chunk::new(first, self.blocks.poses.len(), model.bounds));
        }
        self.close_wet_chunk(model.bounds);
    }

    // One instance per placement. A placement on a rotor turns with it.
    fn place(
        &mut self,
        id: &str,
        site: &crate::PlacedSite,
        part: Part,
        placement: &crate::geometry::Placement,
        motion: Motion,
    ) {
        let [placed, wall] = placement.slots;
        if part == Part::Roof {
            self.blocks
                .placed_roofs
                .entry(id.to_owned())
                .or_default()
                .push(self.blocks.placed.len() as u32);
        }
        let [x, y, z] = placement.units;
        let half = placement.half;
        let pose = Block {
            center: placement.center.to_array(),
            paint: placed,
            axes: [x * half.x, y * half.y, z * half.z].map(|v| v.to_array()),
        };
        // Light inside a building leaves it only where no wall stands.
        let lit = !crate::kit::parts::parts().lights(placement.part).is_empty();
        let walls = if part == Part::Interior && lit {
            let floor = site.support.as_ref().map_or(0., |s| s.elevation) as f32;
            let raised = |w: RoomWall| RoomWall {
                top: w.top + floor,
                ..w
            };
            site.room_walls().into_iter().map(raised).collect()
        } else {
            std::sync::Arc::default()
        };
        let frame = (placement.center, placement.units, half);
        self.shine(placement.part, frame, &walls, |_| true);
        self.fume((id, site), placement.part, frame);
        self.push_placed(placement.part, pose, wall, motion, site.model.bounds);
    }

    /// Light the scene with those lights of a part placed here that are `on`.
    fn shine(
        &mut self,
        part: crate::kit::parts::PartId,
        frame: PartFrame,
        walls: &std::sync::Arc<[RoomWall]>,
        on: impl Fn(&Light) -> bool,
    ) {
        for light in (crate::kit::parts::parts().lights(part).iter()).filter(|l| on(l)) {
            let (at, lead) = socket(frame, light.corner());
            self.blocks.lights.push(Lit {
                at,
                out: light.out.map_or(Vec3::ZERO, |o| turned(frame.1, o.into())),
                lead,
                walls: walls.clone(),
                light,
            });
        }
    }

    /// Let the flues of a part placed on a site smoke.
    fn fume(
        &mut self,
        (id, site): (&str, &crate::PlacedSite),
        part: crate::kit::parts::PartId,
        frame: PartFrame,
    ) {
        let parts = crate::kit::parts::parts();
        for (smoke, fire) in parts.smokes(part, &site.model.placements) {
            let (at, lead) = socket(frame, smoke.corner());
            // It starts and stops with the light of its fire.
            let fire = fire.map_or(frame, |f| (f.center, f.units, f.half));
            let (_, lit) = socket(fire, parts.lights(smoke.fire)[0].corner());
            self.blocks.flues.push(super::smoke::Flue {
                site: id.into(),
                room: super::smoke::Room::of(site),
                at,
                lit,
                lead,
                smoke,
            });
        }
    }

    fn push_placed(
        &mut self,
        part: crate::kit::parts::PartId,
        block: Block,
        wall: Paint,
        Motion { spin, axle }: Motion,
        [lo, hi]: [DVec3; 2],
    ) {
        let placed = Placed {
            block,
            spin,
            axle,
            wall,
        };
        let parts = crate::kit::parts::parts();
        let [a, b] = if placed.moves() || placed.swings() {
            placed.around(parts.reach(part))
        } else {
            [lo, hi]
        };
        let [lo, hi] = [lo.min(a), hi.max(b)];
        let swing = f64::from(parts.drop(part, Vec3::from(block.axes[1]).length()));
        let bounds = [lo - swing, hi + swing];
        self.blocks.placed.push((part, placed));
        self.blocks.placed_bounds.push(bounds);
    }

    // Group placements by part so each part draws as one instance range.
    fn group_placements(&mut self) {
        let blocks = &mut self.blocks;
        let mut order: Vec<u32> = (0..blocks.placed.len() as u32).collect();
        order.sort_by_key(|&i| blocks.placed[i as usize].0);
        let mut moved = vec![0; order.len()];
        for (new, &old) in order.iter().enumerate() {
            moved[old as usize] = new as u32;
        }
        blocks.placed = order.iter().map(|&i| blocks.placed[i as usize]).collect();
        blocks.placed_bounds = order
            .iter()
            .map(|&i| blocks.placed_bounds[i as usize])
            .collect();
        for roof in blocks.placed_roofs.values_mut() {
            for i in roof.iter_mut() {
                *i = moved[*i as usize];
            }
            roof.sort_unstable();
        }
    }

    pub fn pick(world: &'a World, cast: Cast, cutaway: Option<&str>) -> Option<(String, Part)> {
        Self::pick_sites(world.sites.iter(), cast, cutaway)
    }

    pub fn pick_sites(
        sites: impl Iterator<Item = (&'a String, &'a crate::PlacedSite)>,
        cast: Cast,
        cutaway: Option<&str>,
    ) -> Option<(String, Part)> {
        let (origin, step) = (cast.start, cast.delta);
        let mut nearest = cast.limit;
        // Model bounds include overhangs and open leaves. Allow for f32
        // corner rounding far from the origin or with a very wide view.
        let scale = origin.abs().max_element() + step.abs().max_element() * cast.limit;
        let ray = Cast {
            half: DVec3::splat(f64::from(16. * f32::EPSILON) * scale),
            ..cast
        };
        let mut selected = None;
        // Selection needs neither a GPU nor a route rebuild. Reuse scratch
        // space for the same site triangles used by the colour pass.
        let mut mesh = Self::default();
        // Double-sided ray/triangle intersection, clipped to the terrain hit.
        for (id, site) in sites {
            if site
                .support
                .as_ref()
                .is_some_and(|s| s.cap.is_some() && Some(s.level.as_str()) == cutaway)
            {
                continue;
            }
            if !ray.reaches(site.model.bounds) {
                continue;
            }
            mesh.vertices.clear();
            mesh.indices.clear();
            mesh.sections.clear();
            mesh.blocks.placed.clear();
            mesh.blocks.placed_bounds.clear();
            mesh.site(id, site, None, false);
            // Rotors are picked by the volume they sweep, which holds the
            // wheel at every angle it can be drawn.
            let model = &site.model;
            for rotor in &model.rotors {
                if let Some(depth) = rotor.swept(&model.pieces[rotor.pieces.clone()], origin, step)
                    && depth < nearest
                {
                    let section = model
                        .sections
                        .iter()
                        .find(|s| s.range.contains(&rotor.pieces.start));
                    nearest = depth;
                    selected = section.map(|s| (id, s.part));
                }
            }
            for section in &mesh.sections {
                if section.part == Part::Roof && Some(section.id) == cutaway {
                    continue;
                }
                for triangle in mesh.indices[section.range.clone()].as_chunks::<3>().0 {
                    let [a, b, c] =
                        triangle.map(|i| Vec3::from(mesh.vertices[i as usize].position).as_dvec3());
                    let edge = b - a;
                    let cross = step.cross(c - a);
                    let determinant = edge.dot(cross);
                    if determinant.abs() < 1e-7 {
                        continue;
                    }
                    let offset = origin - a;
                    let u = offset.dot(cross) / determinant;
                    if !(0.0..=1.0).contains(&u) {
                        continue;
                    }
                    let perpendicular = offset.cross(edge);
                    let v = step.dot(perpendicular) / determinant;
                    if v < 0. || u + v > 1. {
                        continue;
                    }
                    let depth = (c - a).dot(perpendicular) / determinant;
                    if depth >= 0. && depth < nearest {
                        nearest = depth;
                        selected = Some((id, section.part));
                    }
                }
            }
        }
        selected.map(|(id, part)| (id.clone(), part))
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

    /// The retaining masonry of a graded plan: a coped wall over every cell
    /// where the ground steps down, a pier where a run ends or turns, and
    /// paving from the coping to the level ground behind it. A flight
    /// breaks the wall with its own cheeks. `owned` picks this page's cells.
    pub(crate) fn retaining(
        &mut self,
        field: &crate::terrain::Field,
        owned: impl Fn(DVec2) -> bool,
    ) {
        let Some(bench) = field.bench else { return };
        let Some(step) = bench.incline.and_then(|r| r.step) else {
            return;
        };
        let kit = step.wall.kit();
        let flat = |v: DVec2| Vec3::new(v.x as f32, 0., v.y as f32);
        let mut cells = field.retained();
        cells.retain(|c| {
            let mid = c.nw.as_dvec2() + 0.5;
            !field.decks.iter().any(|d| d.station(mid).is_some())
        });
        let runs = |at: glam::IVec2, out| cells.iter().any(|c| c.nw == at && c.out == Some(out));
        let [rise, depth, proud] = kit.cope;
        for cell in &cells {
            let mid = cell.nw.as_dvec2() + 0.5;
            if !owned(cell.nw.as_dvec2()) {
                continue;
            }
            let foot = cell.low - 0.35;
            let pier = |mesh: &mut Self, at: DVec2, top: f32| {
                let half = kit.pier[0] * 0.5;
                let cap = top + (rise + kit.pier[1]) as f32;
                let tall = Vec3::Y * ((cap - foot) * 0.5);
                let [x, z] = [Vec3::X, Vec3::Z].map(|v| v * half as f32);
                let base = flat(at) + Vec3::Y * foot;
                mesh.oriented_block(base + tall, x, tall, z, kit.pier_paint());
                let slab = Vec3::Y * 0.05;
                let lip = 1. + (proud / half) as f32;
                let top = base + tall * 2. + slab;
                mesh.oriented_block(top, x * lip, slab, z * lip, kit.cope_paint());
            };
            // The face stands a hand's breadth inside the low edge of the
            // cell, so that the coping's lip hides the ground's own facet.
            let front = 0.5 - proud;
            let axis = front - depth * 0.5;
            // One cell's masonry facing `out`, along part of its side.
            let course =
                |mesh: &mut Self, out: glam::IVec2, [from, to]: [f64; 2], ends: [f32; 2]| {
                    let along = out.perp().as_dvec2();
                    let out = out.as_dvec2();
                    let level = |t: f64| {
                        let [a, b] = ends.map(f64::from);
                        a + (b - a) * (t + 0.5)
                    };
                    let stones = ((to - from) / kit.block).round().max(1.) as usize;
                    for k in 0..stones {
                        let [t0, t1] =
                            [k, k + 1].map(|k| from + (to - from) * k as f64 / stones as f64);
                        let t = (t0 + t1) * 0.5;
                        let half = along * ((t1 - t0) * 0.5);
                        let z = flat(half) + Vec3::Y * ((level(t1) - level(t0)) * 0.5) as f32;
                        let tone = |[r, g, b, finish]: Paint| {
                            let p = mid + along * t;
                            let k = (p.x * 7.3 + p.y * 12.7).rem_euclid(5.) as i8 * 4 - 8;
                            let [r, g, b] = [r, g, b].map(|c| c.saturating_add_signed(k));
                            [r, g, b, finish]
                        };
                        // Where two runs cross at a corner, one lies lower.
                        let top = level(t) - out.x.abs() * 0.008;
                        for (back, face, low, high, paint, gap) in [
                            (
                                front - depth,
                                front,
                                f64::from(foot),
                                top,
                                kit.face_paint(),
                                1.,
                            ),
                            (
                                front - depth,
                                0.5,
                                top,
                                top + rise,
                                tone(kit.cope_paint()),
                                0.97,
                            ),
                            (
                                -0.75,
                                front - depth,
                                top - 0.6,
                                top + 0.04,
                                tone(kit.paving_paint()),
                                0.97,
                            ),
                        ] {
                            let center = mid + along * t + out * ((back + face) * 0.5);
                            mesh.oriented_block(
                                flat(center) + Vec3::Y * ((low + high) * 0.5) as f32,
                                flat(out * ((face - back) * 0.5)),
                                Vec3::Y * ((high - low) * 0.5) as f32,
                                z * gap,
                                paint,
                            );
                        }
                    }
                };
            let Some(out) = cell.out else {
                // The runs beside a corner carry on until they meet, and
                // the pier stands where they do.
                let ways = [
                    glam::IVec2::X,
                    glam::IVec2::Y,
                    glam::IVec2::NEG_X,
                    glam::IVec2::NEG_Y,
                ];
                let arms: Vec<_> = (ways.into_iter())
                    .filter_map(|way| {
                        let next = cells.iter().find(|c| c.nw == cell.nw + way)?;
                        next.out
                            .filter(|out| out.dot(way) == 0)
                            .map(|out| (way, out))
                    })
                    .collect();
                let meet = |along: bool| {
                    let held = arms.iter().find(|(way, _)| (way.x != 0) == along);
                    held.map_or(DVec2::ZERO, |(_, out)| out.as_dvec2() * axis)
                };
                let at = meet(true) + meet(false);
                for &(way, out) in &arms {
                    let side = out.perp();
                    let stop = at.dot(side.as_dvec2());
                    let span = if way == side {
                        [stop, 0.5]
                    } else {
                        [-0.5, stop]
                    };
                    course(self, out, span, cell.top);
                }
                pier(self, mid + at, cell.top[0]);
                continue;
            };
            course(self, out, [-0.5, 0.5], cell.top);
            let side = out.perp();
            for (way, end, top) in [(side, 0.5_f64, cell.top[1]), (-side, -0.5, cell.top[0])] {
                let next = cell.nw + way;
                let turns = cells.iter().any(|c| c.nw == next && c.out.is_none());
                if !turns && !runs(next, out) {
                    let inset = end - end.signum() * kit.pier[0] * 0.5;
                    let at = side.as_dvec2() * inset + out.as_dvec2() * axis;
                    pier(self, mid + at, top);
                }
            }
        }
    }

    /// A flight from its kit: solid treads with a proud lip, down to the
    /// ground they stand on, between coped cheek walls, and a paved landing
    /// on the ground at each end.
    fn flight(
        &mut self,
        deck: &crate::terrain::Deck,
        kit: &crate::terrain::Steps,
        field: &crate::terrain::Field,
        owned: impl Fn(DVec2) -> bool,
    ) {
        let flat = (deck.b - deck.a) / deck.len();
        let falls = deck.top(0.) > deck.top(deck.len());
        let down = if falls { flat } else { -flat };
        let brow = if falls { deck.a } else { deck.b };
        let [along, across] = [down, down.perp()].map(|v| Vec3::new(v.x as f32, 0., v.y as f32));
        let at = |d: f64, y: f64| {
            let p = brow + down * d;
            Vec3::new(p.x as f32, y as f32, p.y as f32)
        };
        let half = deck.half as f32;
        let wall = deck.cheek() as f32;
        let low = deck.top(0.).min(deck.top(deck.len()));
        let foot = low - 0.35;
        let mut solid =
            |from: f64, to: f64, bottom: f64, top: f64, side: [f32; 2], paint: Paint| {
                if !owned(brow + down * ((from + to) * 0.5)) {
                    return;
                }
                let mid = at((from + to) * 0.5, (top + bottom) * 0.5);
                let [l, r] = side;
                self.oriented_block(
                    mid + across * ((l + r) * 0.5),
                    along * ((to - from) * 0.5) as f32,
                    Vec3::Y * ((top - bottom) * 0.5) as f32,
                    across * ((r - l) * 0.5),
                    paint,
                );
            };
        let run = deck.len();
        let tread = run / deck.treads().count() as f64;
        let inner = half - wall;
        for (k, (_, level)) in deck.treads().enumerate() {
            let from = k as f64 * tread;
            let level = level + crate::terrain::lip(k);
            let [r, g, b, finish] = kit.tread_paint();
            let shade = |c: u8| c.saturating_add_signed(((k * 7) % 3) as i8 * 4 - 4);
            let slab = 0.05;
            solid(
                from,
                from + tread,
                foot,
                level - slab,
                [-inner, inner],
                kit.riser_paint(),
            );
            solid(
                from,
                from + tread + kit.nosing,
                level - slab,
                level,
                [-inner, inner],
                [shade(r), shade(g), shade(b), finish],
            );
            // The cheeks step down with the treads.
            for side in [[-half, -inner], [inner, half]] {
                solid(
                    from,
                    from + tread,
                    foot,
                    level + kit.cheek - slab,
                    side,
                    kit.cheek_paint(),
                );
                solid(
                    from,
                    from + tread + kit.nosing,
                    level + kit.cheek - slab,
                    level + kit.cheek,
                    side,
                    [shade(r), shade(g), shade(b), finish],
                );
            }
        }
        // Flags on the ground at both ends, clear of the flight.
        let [length, width] = kit.landing;
        for start in [-length, run] {
            let courses = (length / 0.55).round().max(1.);
            // Mortar under the flags, so neither grass nor road shows in the
            // joints. The ground at a landing is level.
            let half = (width * 0.5) as f32;
            let ground = field.height(brow + down * (start + length * 0.5));
            let bed = [ground - 0.1, ground + 0.026];
            let mortar = kit.riser_paint();
            solid(start, start + length, bed[0], bed[1], [-half, half], mortar);
            for i in 0..courses as usize {
                let flags = 3 + i % 2;
                let from = start + length * i as f64 / courses;
                let to = from + length / courses - 0.03;
                for j in 0..flags {
                    let [l, r] = [j, j + 1].map(|j| width * (j as f64 / flags as f64 - 0.5));
                    let level = field.height(brow + down * ((from + to) * 0.5));
                    let [r8, g, b, finish] = kit.paving_paint();
                    let tone = ((i * 5 + j * 3) % 4) as i8 * 4 - 6;
                    let [r8, g, b] = [r8, g, b].map(|c| c.saturating_add_signed(tone));
                    let side = [l as f32, r as f32 - 0.03];
                    solid(
                        from,
                        to,
                        level - 0.1,
                        level + 0.04,
                        side,
                        [r8, g, b, finish],
                    );
                }
            }
        }
    }

    // A deck from its kit: boards at the deck's own top over a stringer
    // under each edge, a kerb rail on posts, bents standing on the bed
    // under a long span, and a seat across each end where it meets the
    // bank. Every dimension comes from the kit. A page draws the parts whose
    // station it `owned`, so a deck over a seam is whole as soon as every
    // page under it is drawn, and none of it hangs over a missing one.
    pub(crate) fn deck(
        &mut self,
        deck: &crate::terrain::Deck,
        field: &crate::terrain::Field,
        legs: &[([glam::DVec2; 2], f64)],
        owned: impl Fn(DVec2) -> bool,
    ) {
        let kit = match &deck.kit().form {
            crate::terrain::Form::Steps(steps) => return self.flight(deck, steps, field, owned),
            crate::terrain::Form::Arch(arch) => return self.arches(deck, arch, field, legs, owned),
            crate::terrain::Form::Span(span) => span,
        };
        let thick = kit.deck_thickness as f32;
        let half = deck.half as f32;
        let length = deck.len();
        let flat = (deck.b - deck.a) / length;
        let along = Vec3::new(flat.x as f32, 0., flat.y as f32);
        let across = Vec3::new(-along.z, 0., along.x);
        let at = |s: f64| {
            let p = deck.a + flat * s;
            Vec3::new(p.x as f32, deck.top(s) as f32, p.y as f32)
        };
        let owns = |s: f64| owned(deck.a + flat * s);
        // Spread `spacing` evenly over the deck: the stations of n + 1
        // marks, both ends included.
        let marks = |spacing: f64| {
            let n = (length / spacing).ceil().max(1.) as usize;
            (0..=n).map(move |k| length * k as f64 / n as f64)
        };
        // Boards and stringers share the kit's deck thickness, the depth
        // the design keeps clear of the water.
        let [plank, stringer] = [thick * 0.3, thick * 0.7];
        let [plank_mid, stringer_mid] = [plank * 0.5, plank + stringer * 0.5].map(|d| Vec3::Y * d);
        let tops: Vec<Vec3> = deck.samples().map(|p| p.as_vec3()).collect();
        let spans = || {
            tops.windows(2).filter(|pair| {
                let mid = (pair[0] + pair[1]).as_dvec3() * 0.5;
                owned(DVec2::new(mid.x, mid.z))
            })
        };
        if kit.board > 0. {
            // Each board stops short of the next; weathering varies its tone.
            let stations: Vec<f64> = marks(kit.board).collect();
            for (k, pair) in stations.windows(2).enumerate() {
                if !owns((pair[0] + pair[1]) * 0.5) {
                    continue;
                }
                let [r, g, b, finish] = kit.deck_paint();
                let shade = |c: u8| c.saturating_add_signed(((k * 7) % 5) as i8 * 3 - 6);
                let gap = (pair[1] - pair[0]) * 0.1;
                self.beam(
                    Vec3::ZERO,
                    at(pair[0]) - plank_mid,
                    at(pair[1] - gap) - plank_mid,
                    [2. * half, plank],
                    [shade(r), shade(g), shade(b), finish],
                );
            }
        } else {
            for pair in spans() {
                let [p, q] = [pair[0], pair[1]].map(|t| t - plank_mid);
                self.beam(Vec3::ZERO, p, q, [2. * half, plank], kit.deck_paint());
            }
        }
        for pair in spans() {
            for side in [-1., 1.] {
                let edge = across * (side * (half - 0.15)) - stringer_mid;
                let [p, q] = [pair[0], pair[1]].map(|t| t + edge);
                self.beam(Vec3::ZERO, p, q, [0.2, stringer], kit.beam_paint());
            }
        }
        if kit.rail_height > 0. {
            // Posts stand flush with each edge, inside the kerb. Each side's
            // rail runs only between its openings, with a post at both ends
            // of every run.
            let rise = kit.rail_height as f32;
            let post = kit.post as f32;
            for (side, runs) in
                [-1_f32, 1.]
                    .into_iter()
                    .zip(deck.guarded(field, legs, kit.post * 0.5))
            {
                let edge = across * (side * (half - post * 0.5));
                for [lo, hi] in runs {
                    if hi - lo < kit.post {
                        continue;
                    }
                    // Keep each end post on the deck, beside its opening.
                    let (lo, hi) = (lo + kit.post * 0.5, hi - kit.post * 0.5);
                    let n = ((hi - lo) / kit.post_spacing).ceil().max(1.) as usize;
                    let posts: Vec<f64> = (0..=n)
                        .map(|k| lo + (hi - lo) * k as f64 / n as f64)
                        .collect();
                    for &s in posts.iter().filter(|s| owns(**s)) {
                        let up = Vec3::Y * (rise * 0.5);
                        let [x, z] = [along, across].map(|v| v * (post * 0.5));
                        self.oriented_block(at(s) + edge + up, x, up, z, kit.beam_paint());
                    }
                    let top = Vec3::Y * (rise - kit.rail as f32 * 0.5);
                    for pair in posts.windows(2) {
                        if !owns((pair[0] + pair[1]) * 0.5) {
                            continue;
                        }
                        let [p, q] = [pair[0], pair[1]].map(|s| at(s) + edge + top);
                        let rail = kit.rail as f32;
                        self.beam(Vec3::ZERO, p, q, [rail, rail], kit.beam_paint());
                    }
                }
            }
        }
        for bent in deck.bents(field).iter().filter(|b| owns(b.station)) {
            use crate::terrain::{BENT_CAP, BENT_FOOT};
            let cap = at(bent.station) - Vec3::Y * (thick + BENT_CAP as f32);
            let [x, y] = [along * 0.12, Vec3::Y * BENT_CAP as f32];
            self.oriented_block(cap, x, y, across * half, kit.beam_paint());
            for (footing, foot) in bent.posts {
                let top = Vec3::new(footing.x as f32, cap.y - BENT_CAP as f32, footing.y as f32);
                let mid = Vec3::Y * ((top.y - foot as f32) * 0.5);
                let [x, z] = [along, across].map(|v| v * BENT_FOOT as f32);
                self.oriented_block(top - mid, x, mid, z, kit.beam_paint());
            }
        }
        let seat = kit.seat as f32 * 0.5;
        for (s, end) in [(0., tops[0]), (length, tops[tops.len() - 1])] {
            if !owns(s) {
                continue;
            }
            let center = end - Vec3::Y * (thick + 0.45);
            self.oriented_block(
                center,
                along * seat,
                Vec3::Y * 0.45,
                across * (half + 0.1),
                kit.seat_paint(),
            );
        }
    }

    // A masonry crossing from its kit, in the blocks and coping of the
    // retaining kit it names: rings of voussoirs on the abutments and
    // piers, spandrels filled up to a paved road, and coped parapets.
    fn arches(
        &mut self,
        deck: &crate::terrain::Deck,
        kit: &crate::terrain::Arch,
        field: &crate::terrain::Field,
        legs: &[([DVec2; 2], f64)],
        owned: impl Fn(DVec2) -> bool,
    ) {
        let wall = kit.wall.kit();
        let length = deck.len();
        let flat = (deck.b - deck.a) / length;
        let side = flat.perp();
        let [along, across] = [flat, side].map(|v| Vec3::new(v.x as f32, 0., v.y as f32));
        let owns = |s: f64| owned(deck.a + flat * s);
        // Station, metres to the side, level.
        let at = |s: f64, l: f64, y: f64| {
            let p = deck.a + flat * s + side * l;
            Vec3::new(p.x as f32, y as f32, p.y as f32)
        };
        let half = deck.half;
        let foot = |s: f64| {
            let bed = [-half, 0., half].map(|l| field.height(deck.a + flat * s + side * l));
            bed.into_iter().fold(f64::MAX, f64::min) - 0.4
        };
        let tone = |[r, g, b, finish]: Paint, k: usize| {
            let k = (k * 7 % 5) as i8 * 4 - 8;
            let [r, g, b] = [r, g, b].map(|c| c.saturating_add_signed(k));
            [r, g, b, finish]
        };
        // Stations at most `pitch` apart from `lo` to `hi`, as pairs.
        let courses = |lo: f64, hi: f64, pitch: f64| {
            let n = ((hi - lo) / pitch).ceil().max(1.) as usize;
            (0..n).map(move |k| [k, k + 1].map(|k| lo + (hi - lo) * k as f64 / n as f64))
        };
        // A stone along the road, its top and underside following it.
        let stone = |mesh: &mut Self,
                     [s0, s1]: [f64; 2],
                     [l0, l1]: [f64; 2],
                     [low, high]: [f64; 2],
                     paint: Paint| {
            let (s, l) = ((s0 + s1) * 0.5, (l0 + l1) * 0.5);
            if s1 - s0 < 1e-6 || !owns(s) {
                return;
            }
            let [y0, y1] = [s0, s1].map(|s| deck.top(s));
            let run = along * ((s1 - s0) * 0.5) as f32 + Vec3::Y * ((y1 - y0) * 0.5) as f32;
            mesh.oriented_block(
                at(s, l, (y0 + y1 + low + high) * 0.5),
                run,
                Vec3::Y * ((high - low) * 0.5) as f32,
                across * ((l1 - l0) * 0.5) as f32,
                paint,
            );
        };
        // The faces: down to the bed beside the openings, down to the middle
        // of the ring over them, so no joint between two stones shows light.
        let mut solid = 0.;
        let mut faces = Vec::new();
        for arch in &deck.arches {
            faces.extend(courses(solid, arch.from, wall.block).map(|c| (c, None)));
            faces.extend(courses(arch.from, arch.to(), 0.25).map(|c| (c, Some(arch))));
            solid = arch.to();
        }
        faces.extend(courses(solid, length, wall.block).map(|c| (c, None)));
        for ([s0, s1], arch) in faces {
            if s1 - s0 < 1e-6 || !owns((s0 + s1) * 0.5) {
                continue;
            }
            let low = |s: f64| match arch {
                Some(arch) => arch.over(s, kit.ring * 0.5).expect("over the opening"),
                None => foot(s0).min(foot(s1)),
            };
            for l in [-half, half] {
                let high = |s: f64| deck.top(s);
                let mut face = [
                    at(s0, l, low(s0)),
                    at(s1, l, low(s1)),
                    at(s1, l, high(s1)),
                    at(s0, l, high(s0)),
                ];
                if l < 0. {
                    face.reverse();
                }
                self.quad(face, wall.face_paint());
            }
        }
        for (i, arch) in deck.arches.iter().enumerate() {
            // The abutment or pier faces that the opening looks onto.
            for (s, out) in [(arch.from, 1.), (arch.to(), -1.)] {
                if !owns(s) {
                    continue;
                }
                let (low, high) = (foot(s), arch.spring + kit.ring * 0.5);
                let l = half * out;
                let face = [
                    at(s, l, low),
                    at(s, -l, low),
                    at(s, -l, high),
                    at(s, l, high),
                ];
                self.quad(face, wall.face_paint());
            }
            let (centre, radius) = arch.circle();
            let sweep = (arch.width * 0.5 / radius).min(1.).asin();
            let stones = (2. * sweep * radius / wall.block * 0.5 - 0.5)
                .round()
                .max(1.) as usize;
            let stones = 2 * stones + 1;
            let wedge = 2. * sweep / stones as f64;
            for k in 0..stones {
                let turn = (k as f64 + 0.5) * wedge - sweep;
                let key = if k == stones / 2 { 0.07 } else { 0. };
                let (sin, cos) = turn.sin_cos();
                // The keystone hangs below the ring: the paving lies close over it.
                let mid = centre + DVec2::new(sin, cos) * (radius + (kit.ring - key) * 0.5);
                if !owns(mid.x) {
                    continue;
                }
                let tangent = along * cos as f32 - Vec3::Y * sin as f32;
                let up = along * sin as f32 + Vec3::Y * cos as f32;
                self.oriented_block(
                    at(mid.x, 0., mid.y),
                    tangent * (radius * (wedge * 0.5).tan()) as f32,
                    up * ((kit.ring + key) * 0.5) as f32,
                    across * (half + 0.05 + key * 0.6) as f32,
                    tone(wall.cope_paint(), k),
                );
            }
            // A cutwater splits the stream on each side of a pier.
            let next = deck.arches.get(i + 1).map(|n| n.from);
            let Some(next) = next.filter(|n| n - arch.to() < kit.pier + 1e-6) else {
                continue;
            };
            let s = (arch.to() + next) * 0.5;
            if !owns(s) {
                continue;
            }
            let (low, high) = (foot(s), arch.spring + arch.rise * 0.6);
            let quarter = (kit.pier * 0.25) as f32;
            for l in [-half, half] {
                let mut course = |low: f64, high: f64, scale: f32, paint: Paint| {
                    let [x, z] = [along + across, across - along].map(|v| v * quarter * scale);
                    let y = Vec3::Y * ((high - low) * 0.5) as f32;
                    self.oriented_block(at(s, l, (low + high) * 0.5), x, y, z, paint);
                };
                course(low, high, 1., wall.pier_paint());
                course(high, high + 0.1, 1.15, wall.cope_paint());
                course(high + 0.1, high + 0.24, 0.7, wall.cope_paint());
            }
        }
        // The road: flags on a bed of mortar, their tops where feet stand.
        let kerb = deck.kerb();
        let inner = half - kerb;
        for (i, [s0, s1]) in courses(0., length, 0.5).enumerate() {
            let bed = [-kit.cover - 0.05, -0.02];
            stone(self, [s0, s1], [-inner, inner], bed, wall.pier_paint());
            let flags = 2 + i % 2;
            for j in 0..flags {
                let [l0, l1] = [j, j + 1].map(|j| inner * (2. * j as f64 / flags as f64 - 1.));
                stone(
                    self,
                    [s0, s1 - 0.03],
                    [l0, l1 - 0.03],
                    [-kit.cover, 0.],
                    tone(wall.paving_paint(), i * 5 + j * 3),
                );
            }
        }
        // Parapets stand on the kerbs, with a string course under them on
        // the outer face, and break where a leg or another deck comes on.
        let [rise, _, proud] = wall.cope;
        let runs = deck.guarded(field, legs, wall.pier[0] * 0.5);
        for (out, runs) in [-1., 1.].into_iter().zip(runs) {
            let strip = |lo: f64, hi: f64| {
                let [a, b] = [out * lo, out * hi];
                [a.min(b), a.max(b)]
            };
            let kerbs = strip(inner, half);
            for (k, course) in courses(0., length, 2. * wall.block).enumerate() {
                let lip = strip(inner, half + proud);
                stone(self, course, lip, [-0.14, 0.02], tone(wall.cope_paint(), k));
            }
            for [lo, hi] in runs {
                if hi - lo < 2. * wall.pier[0] {
                    continue;
                }
                let body = [0.02, kit.parapet - rise];
                for (k, [s0, s1]) in courses(lo, hi, 2. * wall.block).enumerate() {
                    stone(self, [s0, s1], kerbs, body, wall.face_paint());
                    let cap = strip(inner, half + proud);
                    let over = [kit.parapet - rise, kit.parapet];
                    let paint = tone(wall.cope_paint(), k + 2);
                    stone(self, [s0, s1 - 0.02], cap, over, paint);
                }
                let [size, tall] = wall.pier;
                for s in [lo, hi - size] {
                    let post = strip(inner, inner + size);
                    let cap = strip(inner, inner + size + proud);
                    let top = kit.parapet + tall;
                    stone(self, [s, s + size], post, [-0.6, top], wall.pier_paint());
                    let slab = [top, top + crate::terrain::PIER_LID];
                    let lid = [s - proud, s + size + proud];
                    stone(self, lid, cap, slab, wall.cope_paint());
                }
            }
        }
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
        for face in BLOCK_FACES {
            self.quad(
                face.map(|[a, b, c]| center + axes[a] + axes[b] + axes[c]),
                paint,
            );
        }
    }

    // Round caps also close the outside of each bend, without changing the route.
    fn ribbon(&mut self, points: &[DVec2], radius: f32, height: f32, paint: Paint) {
        for edge in points.windows(2) {
            let a = ground(edge[0], height);
            let b = ground(edge[1], height);
            let offset = Vec3::Y.cross(b - a).normalize_or_zero() * radius;
            self.quad([a - offset, b - offset, b + offset, a + offset], paint);
        }
        for point in points {
            let c = ground(*point, height);
            self.disc(c, paint, |d| c + Vec3::new(d.x, 0., d.y) * radius);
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
mod tests {
    use super::*;
    use crate::{Camera, Landscape, Recipe};
    use std::sync::Arc;

    #[test]
    fn diagonal_heading_and_foot_match_the_shader_layout() {
        use wgpu::naga::{
            self, BinaryOperator, Expression as E, Literal, MathFunction, ScalarKind, Statement,
        };

        let center = DVec3::Y;
        let forward = (DVec3::X - DVec3::Z).normalize();
        let side = (DVec3::X + DVec3::Z).normalize();
        // Box bottom at zero. Each sign differs from the bit below it
        // and (where present) the next field's low bit: 0x2ff, 0x100, 0xbff.
        let counts = [-257, 256, -1025];
        let pose = crate::Pose {
            position: Some(center),
            left: crate::Foot {
                position: (forward * counts[0] as f64 + side * counts[1] as f64) / 1024.
                    + DVec3::Y * (counts[2] as f64 / 2560.),
                planted: true,
            },
            right: crate::Foot {
                position: DVec3::ZERO,
                planted: true,
            },
        };
        let walker = Walker::pose(
            Kind::default(),
            0,
            center,
            DVec3::new(0.6, 2., 0.6),
            forward,
            pose,
        );
        // 32767 / sqrt(2) = 23169.768 before rounding to signed normalised i16.
        assert_eq!(walker.forward, [23170, -23170]);

        // Read the offsets, widths and divisors from the shader, not a second
        // Rust copy of pack_foot. Naga does not constant-fold extractBits.
        let module = naga::front::wgsl::parse_str(include_str!("settlement.wgsl")).unwrap();
        let (_, foot) = module
            .functions
            .iter()
            .find(|(_, f)| f.name.as_deref() == Some("foot"))
            .unwrap();
        let e = &foot.expressions;
        let Some(Statement::Return { value: Some(value) }) = foot.body.last() else {
            panic!("foot return")
        };
        let E::Binary {
            op: BinaryOperator::Divide,
            left,
            right,
        } = e[*value]
        else {
            panic!("foot division")
        };
        let vector = |id| match &e[id] {
            E::Compose { components, .. } => components,
            other => panic!("foot vector: {other:?}"),
        };
        let integer = |id| match e[id] {
            E::Literal(Literal::U32(n)) => n,
            ref other => panic!("foot field: {other:?}"),
        };
        let decoded = [0, 1, 2].map(|i| {
            let E::As {
                expr,
                kind: ScalarKind::Float,
                ..
            } = e[vector(left)[i]]
            else {
                panic!("foot cast")
            };
            let E::Math {
                fun: MathFunction::ExtractBits,
                arg,
                arg1: Some(offset),
                arg2: Some(count),
                ..
            } = e[expr]
            else {
                panic!("foot extraction")
            };
            let E::As {
                kind: ScalarKind::Sint,
                convert: None,
                expr,
            } = e[arg]
            else {
                panic!("signed foot word")
            };
            assert!(matches!(e[expr], E::FunctionArgument(0)));
            let E::Literal(Literal::F32(scale)) = e[vector(right)[i]] else {
                panic!("foot divisor")
            };
            // Shift the sign bit to bit 31 before arithmetic right shift.
            let shift = 32 - integer(count);
            assert!(integer(offset) <= shift, "foot field {i} exceeds 32 bits");
            let signed = (walker.feet[0] << (shift - integer(offset))) as i32 >> shift;
            assert_eq!(signed, counts[i], "foot field {i}");
            signed as f32 / scale
        });
        assert_eq!(
            decoded,
            [counts[0] as f32 / 1024., 0.25, counts[2] as f32 / 2560.]
        );
    }

    #[test]
    fn socket_offsets_round_once_before_the_face_extents() {
        let (body, _) = Walker::templates();
        // Blocks 1 and 3: hand .39 + .15. Block 8: torso .51 + .33.
        // Subtract the half-body origin, then half the local block height.
        // Faces 5 and 4 start at vertices 30 (bottom) and 24 (top).
        for (block, y, half) in [(1, 0.54_f32, 0.15), (3, 0.54, 0.15), (8, 0.84, 0.065)] {
            let bits = [30, 24].map(|i| body[36 * block + i].vertex.position[1].to_bits());
            assert_eq!(
                bits,
                [y - 0.5 - half, y - 0.5 + half].map(f32::to_bits),
                "block {block}"
            );
        }
    }

    #[test]
    fn foot_words_round_then_saturate_each_axis() {
        assert_eq!(size_of::<Walker>(), 32);
        for (shift, bits, scale) in [(0, 10, 1024.), (10, 10, 1024.), (20, 12, 2560.)] {
            let limit = 1 << (bits - 1);
            for i in -limit - 1..=limit {
                for fraction in [-0.5, 0., 0.5] {
                    let v = (f64::from(i) + fraction) / scale;
                    let word = pack_foot(v, v, v);
                    let value = ((word << (32 - shift - bits)) as i32 >> (32 - bits)) as f64;
                    let clamped = v.clamp(f64::from(-limit) / scale, f64::from(limit - 1) / scale);
                    assert!((value / scale - clamped).abs() <= 0.5 / scale + 1e-15);
                }
            }
        }
        assert_eq!(pack_foot(-0.5, 511. / 1024., -0.8), 0x8007_fe00);
        assert_eq!(pack_foot(1., -1., 1.), 0x7ff8_01ff);
    }

    #[test]
    #[should_panic(expected = "invalid mesh finish byte 255")]
    fn invalid_finish_cannot_enter_vertex_buffer() {
        Mesh::default().vertex(Vec3::ZERO, [128, 128, 128, 255]);
    }

    #[test]
    fn only_deck_paint_over_the_opening_lifts_with_the_cap() {
        let mut session = crate::Session::default();
        for line in include_str!("../../scenes/ridge.jsonl")
            .lines()
            .take(1)
            .chain(include_str!("../../tests/terrain/layered-roads.jsonl").lines())
        {
            session
                .execute(serde_json::from_str(line).unwrap())
                .unwrap();
        }
        check_lifted_paint(&session.world, |p| p);
    }

    #[test]
    fn turned_paint_splits_along_z_and_both_mouths_fit_the_chunk() {
        let mut session = crate::Session::default();
        let map = include_str!("../../scenes/turned-ridge.jsonl")
            .lines()
            .next()
            .unwrap();
        session.execute(serde_json::from_str(map).unwrap()).unwrap();
        // Reverse the upper stroke and remove the vertex inside the gap.
        session
            .execute(crate::Command::Road {
                id: "deck".into(),
                level: Some("ridge".into()),
                points: vec![[0., 9.25], [0., -9.25]],
                earthwork: None,
                deck: None,
            })
            .unwrap();
        check_lifted_paint(&session.world, |[x, y, z]| [z, y, x]);
        let ground = Mesh::ground(&session.world);
        let base = Mesh::base_ground(&session.world);
        for v in &ground.vertices[base.vertices.len()..] {
            assert!(
                ground.chunks[0].contains(v.position.into()),
                "{:?}",
                v.position
            );
        }
    }

    fn check_lifted_paint(world: &World, local: impl Fn([f32; 3]) -> [f32; 3]) {
        let mesh = Mesh::default().with_ribbons(&world.snapshot());
        let [cap] = &mesh.sections[..] else {
            panic!("expected one lifted strip")
        };
        assert_eq!((cap.id, cap.part), ("ridge", Part::Roof));
        let mut visible = Vec::new();
        for (i, &v) in mesh.indices.iter().enumerate() {
            let [x, y, z] = local(mesh.vertices[v as usize].position);
            if cap.range.contains(&i) {
                assert_eq!(y, 5.02);
            } else {
                assert!(y < 1. || x.abs() >= 2.5);
                visible.push([x, y, z]);
            }
        }
        for point in [[0., 0.02, 0.], [-9.25, 5.02, 0.], [9.25, 5.02, 0.]] {
            assert!(visible.contains(&point), "missing {point:?}");
        }
    }

    #[test]
    fn disconnected_bases_keep_daylight_between_drawn_triangles() {
        // Project the actual f32 mesh, including the round road caps. Even
        // triangle bounding boxes from different bases must stay separated.
        fn boxes(mesh: &Mesh<'_>) -> Vec<(Vec2, Vec2)> {
            mesh.indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|tri| {
                    let [a, b, c] = tri.map(|i| {
                        let [x, _, z] = mesh.vertices[i as usize].position;
                        Vec2::new(x, z)
                    });
                    (a.min(b).min(c), a.max(b).max(c))
                })
                .collect()
        }
        let flat = crate::Span::new([0., 0.], [16., 8.], 3.5, 3.25, 3.);
        let stairs = crate::Span {
            stair_x: Some(-5.),
            ..flat
        };
        let terrace = crate::Terrace {
            edge_z: -10.,
            stair_x: 0.,
            steps: 10,
        };
        // A left face can round up by half the spacing below it;
        // the right face can round down by half the spacing above it.
        fn clears(end: f32, start: f32) -> bool {
            let gap = f64::from(start) - f64::from(end);
            let loss = (f64::from(end - end.next_down()) + f64::from(start.next_up() - start)) / 2.;
            0.5 - gap <= loss
        }
        let check = |first: Option<crate::Span>, center: [f64; 2], expected: bool| {
            let mut spans = std::collections::BTreeMap::new();
            let mut left = Mesh::default();
            if let Some(span) = first {
                spans.insert("a".into(), span);
                left.span("a", span, span.links());
            } else {
                left.terrace(terrace);
            }
            for stair_x in [None, Some(center[0] + 5.)] {
                let second = crate::Span {
                    center,
                    stair_x,
                    ..flat
                };
                spans.insert("b".into(), second);
                let valid =
                    crate::terrain::Spans::check(&spans, first.is_none().then_some(terrace))
                        .is_ok();
                assert_eq!(valid, expected, "{first:?} to {second:?}");
                if valid {
                    let mut right = Mesh::default();
                    right.span("b", second, second.links());
                    let right = boxes(&right);
                    for (lo, hi) in boxes(&left) {
                        for &(min, max) in &right {
                            assert!(
                                (0..2).any(|axis| clears(hi[axis], min[axis])
                                    || clears(max[axis], lo[axis])),
                                "{first:?} to {second:?}: {lo}..{hi} vs {min}..{max}"
                            );
                        }
                    }
                }
            }
        };
        for g in [0., 1e-9, 0.499999, 0.5, 0.500001] {
            for (first, center) in [
                // Rock faces and corners; facing mouth caps in X, Z and diagonally.
                (Some(flat), [16. + g, 0.]),
                (Some(flat), [10., 8. + g]),
                (Some(flat), [16. + g, 8. + g]),
                (Some(flat), [2. + g, 11.]),
                (Some(flat), [0., 12. + g]),
                (Some(flat), [2. + g, 12. + g]),
                (
                    Some(crate::Span {
                        center: [9970., 0.],
                        ..flat
                    }),
                    [9986. + g, 0.],
                ),
                // Span flight ends at (-5,14); landing extends to z=16.
                (Some(stairs), [4.25 + g, 11.]),
                (Some(stairs), [4.25 + g, 18. + g]),
                (Some(stairs), [-3. + g, 21.]),
                (Some(stairs), [-5., 22. + g]),
                (Some(stairs), [-3. + g, 22. + g]),
                // Terrace flight ends at (0,-5); landing extends to z=-3.
                (None, [9.25 + g, -3.]),
                (None, [9.25 + g, -1. + g]),
                (None, [2. + g, 2.]),
                (None, [0., 3. + g]),
                (None, [2. + g, 3. + g]),
                (None, [20., -4. + g]),
            ] {
                check(first, center, g > 0.5);
            }
        }
        // Opposite sides of 8192 round the gap down to 0.49951171875 m.
        // Fractional faces and caps near zero catch double rounding.
        for (center, other) in [
            ([8183.50025, 0.], [8200.000251, 0.]),
            ([-7.9, 0.], [8.6000000001, 0.]),
            ([0., -5.7], [0., 6.8000000001]),
        ] {
            check(Some(crate::Span { center, ..flat }), other, true);
        }
    }

    #[test]
    fn ridge_casts_match_drawn_rock_faces() {
        let mut shelf = crate::Span::new([7., -4.], [32., 10.], 5., 3.25, 5.);
        shelf.stair_x = Some(12.);
        let world = World {
            spans: crate::terrain::Spans::new([("shelf".into(), shelf)].into(), None).unwrap(),
            ..World::default()
        };
        let mesh = Mesh::ground(&world);
        assert_eq!(mesh.moving_vertices, 0);
        for paint in [
            [148, 135, 118, finish::ROCK],
            [148, 135, 118, finish::STONE],
            [211, 191, 151, finish::STONE],
        ] {
            assert!(mesh.vertices.iter().any(|v| v.paint == paint));
        }
        // Probe the mouth, side, ceiling and top away from road paint.
        for (at, delta) in [
            ([7., 1., 3.], -DVec3::Z),
            ([7., 1., -4.], DVec3::X),
            ([7., 1., -4.], DVec3::Y),
            ([9., 9., -2.], -DVec3::Y),
            ([15., 1., 3.], -DVec3::Z),
            ([12., 9., 4.8], -DVec3::Y), // eighth tread, y = 3.75
        ] {
            for half in [DVec3::ZERO, DVec3::splat(0.25)] {
                let cast = Cast {
                    start: at.into(),
                    delta,
                    half,
                    limit: 16.,
                    along: glam::DVec2::X,
                };
                let drawn = mesh
                    .indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .filter_map(|t| {
                        let points = t.map(|i| Vec3::from(mesh.vertices[i as usize].position));
                        cast.contact(Shape::Triangle(points))
                    })
                    .min_by(f64::total_cmp);
                // Triangle SAT expands by one nanometre; slab clipping is exact.
                let physical = world.land_hit(cast).map(|(t, _, _)| t);
                assert_eq!(physical.is_some(), drawn.is_some(), "{at:?}");
                if let Some((a, b)) = physical.zip(drawn) {
                    assert!((a - b).abs() < 2e-9, "{at:?}: {a} vs {b}");
                }
            }
        }
    }

    #[test]
    fn indexed_site_stream_preserves_every_corner_and_paint() {
        let generated = [(Landscape::Highlands, 20, 10), (Landscape::Street, 0, 0)].map(
            |(landscape, trees, rocks)| {
                let recipe = Recipe {
                    seed: 73,
                    landscape,
                    homes: 4,
                    trees,
                    rocks,
                    ..Recipe::default()
                };
                recipe.build().unwrap()
            },
        );
        // Every flue starts and stops with the light of its fire; at most
        // `share` of them draw from one.
        let burn_with_their_fires = |mesh: &Mesh, share: usize| {
            let flues = &mesh.blocks.flues;
            let fire = |f: &super::super::smoke::Flue| {
                let same = |l: &&Lit| l.lead == f.lit && l.light.hours == f.smoke.hours;
                mesh.blocks.lights.iter().find(same).map(|l| l.at)
            };
            assert!(flues.iter().all(|f| fire(f).is_some()));
            let shared = |f| flues.iter().filter(|g| fire(g) == fire(f)).count();
            assert_eq!(flues.iter().map(shared).max(), Some(share));
        };
        // A workshop's solids are instanced, so only its flues count here.
        let mut bakery = World::default();
        let kit = crate::kit::kit().unwrap();
        let kinds = kit.variants(crate::Archetype::Bakery, crate::Side::East);
        let (_, site) = kinds.unwrap().swap_remove(0);
        bakery.place("bakery".into(), site).unwrap();
        let mut sites: Vec<_> = (bakery.sites.iter())
            .map(|(id, s)| (id.as_str(), s))
            .collect();
        burn_with_their_fires(&Mesh::sites(&mut sites), 4);
        for world in generated {
            let mut sites: Vec<_> = world.sites.iter().map(|(id, s)| (id.as_str(), s)).collect();
            let mesh = Mesh::sites(&mut sites);
            // Mesh::sites sorts the input before emitting sections. Compare
            // in that order: a kit site has two distinct Door ranges.
            // Pieces of a part placement are instanced, not streamed.
            let mut sources = sites.iter().flat_map(|(id, site)| {
                let model = &site.model;
                model.parts().enumerate().map(move |(k, (part, pieces))| {
                    let base = model.sections.get(k).map(|s| s.range.start);
                    let streamed = pieces.enumerate().filter(move |(j, _)| {
                        base.is_none_or(|b| placement_at(model, b + j).is_none())
                    });
                    (*id, part, streamed.map(|(_, piece)| piece))
                })
            });
            let placements: usize = sites.iter().map(|(_, s)| s.model.placements.len()).sum();
            assert_eq!(mesh.blocks.placed.len(), placements);
            burn_with_their_fires(&mesh, 1);
            for section in &mesh.sections {
                let (id, part, source) = sources.next().unwrap();
                assert_eq!((id, part), (section.id, section.part));
                let mut corners = mesh.indices[section.range.clone()]
                    .iter()
                    .map(|&i| mesh.vertices[i as usize]);
                for (shape, paint) in source {
                    let mut check = |p: Vec3| {
                        let actual = corners.next().unwrap();
                        assert_eq!(actual.paint, paint);
                        assert_eq!(actual.position, p.to_array());
                    };
                    match shape {
                        Shape::Triangle(points) => points.into_iter().for_each(check),
                        Shape::Block {
                            center,
                            axes: [x, y, z],
                        } => {
                            // Expand the six faces independently, as before indexing.
                            for (u, v, axis) in [(x, y, z), (z, y, x), (x, z, y)] {
                                for o in [center + axis, center - axis] {
                                    for p in [
                                        o - u - v,
                                        o + u - v,
                                        o + u + v,
                                        o - u - v,
                                        o + u + v,
                                        o - u + v,
                                    ] {
                                        check(p);
                                    }
                                }
                            }
                        }
                    }
                }
                assert!(corners.next().is_none());
            }
            assert!(sources.next().is_none());
        }
    }

    #[test]
    fn terrain_shares_every_lattice_corner_across_tile_seams() {
        let world = Recipe {
            seed: 73,
            landscape: Landscape::Highlands,
            trees: 0,
            rocks: 0,
            homes: 0,
            ..Recipe::default()
        }
        .build()
        .unwrap();
        let mesh = Mesh::ground(&world);
        let field = world.relief.as_ref().unwrap();
        let mut seen = std::collections::BTreeMap::new();
        // The base plane occupies the first two triangles.
        let mut stream = mesh.indices[6..].iter();
        for p in field.grid.triangles(&[]).flatten() {
            let index = *stream.next().unwrap();
            let v = mesh.vertices[index as usize];
            assert_eq!(v.position, p.to_array());
            assert_eq!(v.paint[3], finish::SCREE);
            assert_eq!(
                *seen.entry((p.x as i32, p.z as i32)).or_insert(index),
                index
            );
        }
        assert!(seen.len() > 3000);
        // No other relief vertices precede the road.
        assert_eq!(
            mesh.vertices
                .iter()
                .filter(|v| v.paint[3] == finish::SCREE)
                .count(),
            seen.len()
        );
    }

    #[test]
    fn clipped_picker_matches_exhaustive_site_triangles() {
        let recipe = Recipe {
            seed: 73,
            landscape: Landscape::Hillside,
            ..Recipe::default()
        };
        let world = recipe.build().unwrap();
        let mut reference = recipe.build().unwrap();
        // Keep the triangle and cutaway tests identical, but force every
        // assembly through them on the reference path.
        for site in reference.sites.values_mut() {
            // Disable spatial pruning without changing the camera height range.
            let bounds = &mut Arc::get_mut(&mut site.model).unwrap().bounds;
            bounds[0] = DVec3::NEG_INFINITY;
            bounds[1].x = f64::INFINITY;
            bounds[1].z = f64::INFINITY;
        }
        let mut hits = 0;
        for (yaw, tilt, span) in [
            (0., 30., 32.),
            (64., 48., 48.),
            (90., 80., 18.),
            (247., 35., 34.),
        ] {
            let camera = Camera {
                yaw,
                tilt: Some(tilt),
                span,
                ..Camera::default()
            }
            .resolve()
            .unwrap();
            for y in 0..6 {
                for x in 0..10 {
                    let pixel = Vec2::new(48. + x as f32 * 96., 50. + y as f32 * 100.);
                    let cutaway = (x % 2 == 0).then_some("mill");
                    let (_, ray, _, _) = camera.terrain(&world, pixel, cutaway);
                    let pick = |w| Mesh::pick(w, ray, cutaway);
                    let expected = pick(&reference);
                    hits += usize::from(expected.is_some());
                    assert_eq!(pick(&world), expected, "{camera:?} at {pixel}");
                }
            }
        }
        assert!(hits > 30 && hits < 210);
    }

    #[test]
    fn turning_wheels_keep_their_phase_read_local_water_and_pick_as_drawn() {
        let world = super::super::tests::load("river");
        let mill = &world.sites["plot2"];
        let rotor = &mill.model.rotors[0];
        // A wet region lattice that ends short of the wheel: the paddles
        // read no water there instead of sampling past its edge.
        let wet = crate::terrain::Sample {
            depth: 0.5,
            current: glam::Vec2::X,
            wetness: 1.,
            discharge_lps: 900.,
        };
        let grid = crate::terrain::Lattice::with_water(
            DVec2::splat(-16.),
            16,
            0,
            vec![0.; 17 * 17],
            Some(vec![wet; 17 * 17]),
        );
        assert!(grid.water_within(rotor.bottom()).is_none());
        let sites = [("plot2".to_owned(), mill.clone())].into();
        super::super::buffers::RegionMeshes::prepare(&grid, &sites);

        // A new rate continues from the angle shown at the change, a
        // stopped wheel holds its pose, and the clock wraps seamlessly.
        let mut at_rest = Mesh::sites(&mut [("plot2", mill)]).blocks.placed;
        at_rest.retain(|(_, t)| t.turns());
        assert_eq!(at_rest.len(), rotor.pieces.len());
        let with_rate = |rate: f32| {
            let mut pieces = at_rest.clone();
            for (_, t) in &mut pieces {
                t.spin[3] = wrapped_rate(rate);
            }
            pieces
        };
        let poses = |p: &[(crate::kit::parts::PartId, Placed)]| {
            p.iter().map(|(_, t)| *t).collect::<Vec<_>>()
        };
        let slow = with_rate(0.4);
        let mut fast = with_rate(0.6);
        carry(&mut fast, &poses(&slow), 5.);
        let mut stopped = with_rate(0.);
        carry(&mut stopped, &poses(&fast), 9.);
        let [slow, fast, stopped] = [slow, fast, stopped].map(|p| poses(&p));
        let period = super::super::MOTION_PERIOD as f32;
        let same = |a: f32, b: f32| (a - b).abs().min(TAU - (a - b).abs()) < 1e-3;
        for ((s, f), x) in slow.iter().zip(&fast).zip(&stopped) {
            assert!(
                same(s.angle(5.), f.angle(5.)),
                "{} {}",
                s.angle(5.),
                f.angle(5.)
            );
            assert!(same(f.angle(9.), x.angle(9.)) && same(x.angle(9.), x.angle(300.)));
            assert!(same(f.angle(5.), f.angle(5. + period)));
        }

        // Cast along the axle onto a paddle turned to any angle: the pick
        // lands on the mill wherever the wheel is drawn.
        let hub = rotor.hub.as_dvec3();
        let axle = rotor.axle.as_dvec3();
        let outer = mill.model.pieces[rotor.pieces.clone()]
            .iter()
            .filter_map(|(s, _)| match s {
                Shape::Block { center, .. } => Some(center.as_dvec3()),
                Shape::Triangle(_) => None,
            })
            .max_by(|a, b| (*a - hub).length().total_cmp(&(*b - hub).length()))
            .unwrap();
        for step in 1..12 {
            let turned = glam::DQuat::from_axis_angle(axle, f64::from(step) * 0.29) * (outer - hub);
            let at = hub + turned;
            let cast = Cast::segment(at + axle * 3., at, DVec3::ZERO);
            let id = "plot2".to_owned();
            assert_eq!(
                Mesh::pick_sites([(&id, mill)].into_iter(), cast, None),
                Some((id.clone(), Part::Wall)),
                "step {step}"
            );
        }

        // Look just beyond the wheel at the far bank. Its location
        // follows the axle, not the orientation of the generated street.
        let outward = rotor.axle;
        let bank = rotor.hub + outward * 2.;
        let camera = Camera {
            target: [bank.x, bank.z],
            target_y: 0.,
            yaw: outward.x.atan2(outward.z).to_degrees(),
            tilt: Some(30.),
            span: 6.,
            size: [916, 740],
        }
        .resolve()
        .unwrap();
        let (_, cast, _, _) = camera.terrain(&world, glam::Vec2::new(458., 370.), None);
        let id = "plot2".to_owned();
        assert_eq!(
            Mesh::pick_sites([(&id, mill)].into_iter(), cast, None),
            None
        );
    }
}
