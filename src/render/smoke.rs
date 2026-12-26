//! Smoke from the flues that shared kit parts carry (assets/parts.json):
//! soft puffs drawn last in the water pass. A puff is only its age and its
//! flue, so the clock and the one wind place it and nothing is kept.

use crate::environment::Lamps;
use glam::{DVec2, Mat4, Vec2, Vec3};
use wgpu as gpu;

/// Puffs in the air over each flue.
pub(super) const PUFFS: u32 = 20;
/// Flues that smoke at once: the nearest to the middle of the view.
const MOST: usize = 128;
/// How far from its flue a puff can be seen, in metres.
const REACH: f32 = 28.;

/// A smoking flue of a placed part, in the world.
#[derive(Clone)]
pub(super) struct Flue {
    /// The site it stands on, and its rooms.
    pub site: std::sync::Arc<str>,
    pub room: Room,
    pub at: Vec3,
    /// When its fire is lit among fires of the same hours, in 0..1.
    pub lit: f32,
    /// What sets its puffs apart from other flues', in 0..1.
    pub lead: f32,
    pub smoke: &'static crate::kit::parts::Smoke,
}

impl Flue {
    /// How thickly it smokes while its fire burns, if any of it can be seen.
    #[cfg(any(test, feature = "viewer"))]
    pub fn level(&self, lamps: Lamps, view: Mat4) -> f32 {
        let at = view.project_point3(self.at);
        let reach = REACH * view.row(0).truncate().length();
        let tall = REACH * view.row(1).truncate().length();
        if at.x.abs() > 1. + reach || at.y.abs() > 1. + tall {
            return 0.;
        }
        lamps.burns(self.smoke.hours, self.lit)
    }
}

/// The upright box round the rooms of a building. Smoke is not drawn where
/// the eye looks through it into the one whose roof is off. Mirrored by Room
/// in smoke.wgsl; without any width there is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct Room {
    middle: [f32; 3],
    width: f32,
    along: [f32; 2],
    height: f32,
    depth: f32,
}

impl Room {
    pub fn of(site: &crate::PlacedSite) -> Self {
        let walls = site.room_walls();
        let along = site.frame().turn(DVec2::X).as_vec2();
        let ends = || walls.iter().flat_map(|w| w.ends);
        let Some(first) = ends().next() else {
            return Self::default();
        };
        let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
        for p in ends() {
            let p = p - first;
            let p = Vec2::new(p.dot(along), p.dot(along.perp()));
            (lo, hi) = (lo.min(p), hi.max(p));
        }
        let [middle, half] = [(lo + hi) * 0.5, (hi - lo) * 0.5];
        let middle = first + along * middle.x + along.perp() * middle.y;
        let floor = site.support.as_ref().map_or(0., |s| s.elevation) as f32;
        let height = 0.5 * walls.iter().fold(0f32, |top, w| top.max(w.top));
        Self {
            middle: [middle.x, floor + height, middle.y],
            width: half.x,
            along: along.to_array(),
            height,
            depth: half.y,
        }
    }
}

/// Mirrors Flue in smoke.wgsl.
#[derive(Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Record {
    at: [f32; 3],
    level: f32,
    lead: f32,
    width: f32,
    pad: [f32; 2],
}

#[derive(Default)]
struct SmokeKey {
    valid: bool,
    pages: Vec<u64>,
    cutaway: Option<String>,
    lamps: Option<Lamps>,
    view: [u32; 16],
    origin: [u32; 2],
    puffs: u32,
}

impl SmokeKey {
    fn matches(
        &self,
        scene: &impl super::Scene,
        cutaway: Option<&str>,
        lamps: Lamps,
        view: [u32; 16],
        origin: [u32; 2],
    ) -> bool {
        self.valid
            && self.lamps == Some(lamps)
            && self.view == view
            && self.origin == origin
            && self.cutaway.as_deref() == cutaway
            && self
                .pages
                .iter()
                .copied()
                .eq(scene.pages().map(|p| p.serial))
    }

    fn set(
        &mut self,
        scene: &impl super::Scene,
        cutaway: Option<&str>,
        lamps: Lamps,
        view: [u32; 16],
        origin: [u32; 2],
        puffs: u32,
    ) {
        self.valid = true;
        self.pages.clear();
        self.pages.extend(scene.pages().map(|p| p.serial));
        self.cutaway = cutaway.map(str::to_owned);
        self.lamps = Some(lamps);
        self.view = view;
        self.origin = origin;
        self.puffs = puffs;
    }
}

/// The flues that smoke in view, as the smoke pipeline reads them.
pub(super) struct Flues {
    pub buffer: gpu::Buffer,
    /// What that holds.
    held_valid: bool,
    held: (Room, Vec<Record>),
    /// Reusable scratch storage to avoid per-frame allocations.
    scratch_records: Vec<Record>,
    upload_bytes: Vec<u8>,
    key: SmokeKey,
}

impl Flues {
    pub fn new(device: &gpu::Device) -> Self {
        let buffer = device.create_buffer(&gpu::BufferDescriptor {
            label: Some("flues"),
            size: (size_of::<Room>() + MOST * size_of::<Record>()) as u64,
            usage: gpu::BufferUsages::STORAGE | gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            held_valid: false,
            held: Default::default(),
            scratch_records: Vec::with_capacity(MOST),
            upload_bytes: Vec::with_capacity(size_of::<Room>() + MOST * size_of::<Record>()),
            key: SmokeKey::default(),
        }
    }

    /// Upload the next flues whatever the last ones were.
    pub fn forget(&mut self) {
        self.held_valid = false;
        self.key.valid = false;
    }

    /// Upload what smokes in view, and the rooms of the site with its roof
    /// off, if they changed; returns the puffs to draw and the bytes.
    pub fn write(
        &mut self,
        queue: &gpu::Queue,
        scene: &impl super::Scene,
        cutaway: Option<&str>,
        lamps: Lamps,
        view: Mat4,
        origin: [f32; 2],
    ) -> (u32, u64) {
        let view_bits = view.to_cols_array().map(f32::to_bits);
        let origin_bits = origin.map(f32::to_bits);
        if self
            .key
            .matches(scene, cutaway, lamps, view_bits, origin_bits)
        {
            return (self.key.puffs, 0);
        }
        let reach = REACH * view.row(0).truncate().length();
        let tall = REACH * view.row(1).truncate().length();
        let mut room = Room::default();
        let mut found: Vec<(f32, f32, &Flue, f32)> = Vec::new();
        for f in scene.pages().flat_map(|p| &p.flues) {
            if cutaway == Some(&*f.site) {
                room = f.room;
            }
            let projected = view.project_point3(f.at);
            if projected.x.abs() > 1. + reach || projected.y.abs() > 1. + tall {
                continue;
            }
            let level = lamps.burns(f.smoke.hours, f.lit);
            if level > 0. {
                found.push((projected.truncate().length_squared(), projected.z, f, level));
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found.truncate(MOST);
        // Drawn from the back, as puffs lie over each other.
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        self.scratch_records.clear();
        let shift = Vec3::new(origin[0], 0., origin[1]);
        self.scratch_records
            .extend(found.iter().map(|&(_, _, f, level)| Record {
                at: (f.at - shift).to_array(),
                level,
                lead: f.lead,
                width: f.smoke.width,
                pad: [0.; 2],
            }));
        room.middle[0] -= origin[0];
        room.middle[2] -= origin[1];
        let puffs = self.scratch_records.len() as u32 * PUFFS;
        self.key
            .set(scene, cutaway, lamps, view_bits, origin_bits, puffs);
        if puffs == 0
            || (self.held_valid && self.held.0 == room && self.held.1 == self.scratch_records)
        {
            return (puffs, 0);
        }
        self.held.0 = room;
        std::mem::swap(&mut self.held.1, &mut self.scratch_records);
        self.held_valid = true;
        self.upload_bytes.clear();
        self.upload_bytes
            .extend_from_slice(bytemuck::bytes_of(&self.held.0));
        self.upload_bytes
            .extend_from_slice(bytemuck::cast_slice(&self.held.1));
        queue.write_buffer(&self.buffer, 0, &self.upload_bytes);
        #[cfg(test)]
        super::submitted_bytes(self.upload_bytes.len());
        (puffs, self.upload_bytes.len() as u64)
    }
}
