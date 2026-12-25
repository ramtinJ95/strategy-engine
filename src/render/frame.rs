//! One frame's inputs: the light, air and weather of the moment, and who
//! moves in it. The renderer packs them into the frame uniform and the pose
//! buffers each time it draws.

#[cfg(any(test, feature = "viewer"))]
use super::effects::Effect;
use super::{
    Camera, Renderer,
    effects::Effects,
    mesh::{Load, Rigid, Walker},
};
#[cfg(feature = "viewer")]
use super::{MOTION_PERIOD, Scene};
use crate::{
    environment::{self, Air, Light},
    kit::villagers::Kind,
};

// Mirrored by Projection, clip() and lighting() in common.wgsl.
// Orthographic W is always one. Its redundant row carries RGB and one
// direction component; the 240-byte frame upload adds the clock, the
// exposure, the effects that are off, the air and the weather.
// Revisit before using perspective or cascades. CPU culling stays unpacked.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct Projection {
    columns: [[f32; 4]; 4],
}

impl Projection {
    pub(super) fn pack(matrix: glam::Mat4, rgb: glam::Vec3, component: f32) -> Self {
        debug_assert_eq!(matrix.row(3), glam::Vec4::W);
        let mut columns = matrix.to_cols_array_2d();
        for (column, value) in columns.iter_mut().zip(rgb.extend(component).to_array()) {
            column[3] = value;
        }
        Self { columns }
    }
}

/// Mirrors Scene in common.wgsl.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct SceneUniform {
    pub(super) view: Projection,
    pub(super) light: Projection,
    pub(super) limb_scale: f32,
    pub(super) sun_y: f32,
    pub(super) origin: [f32; 2],
    pub(super) seconds: f32,
    pub(super) exposure: f32,
    pub(super) effects_off: u32,
    /// Metres from the world origin to the land's edge, or zero.
    pub(super) land: f32,
    /// Lowest ground, mist height, mist and haze extinction per metre.
    pub(super) air: [f32; 4],
    /// Linear light the air scatters toward the eye, then the clip depth
    /// of the camera target, behind which haze starts.
    pub(super) scatter: [f32; 4],
    /// How hard it rains, how wet the ground is, and how far the still sky
    /// map can be trusted to say what stands over a spot. Then nothing.
    pub(super) rain: [f32; 4],
    /// Where the wind goes, east and south in metres a second, and the share
    /// by which gusts change it. Then nothing.
    pub(super) wind: [f32; 4],
    /// How the rain leans, east and south per metre of fall, and the height
    /// at which the rain map lies straight under the sky pass's square.
    pub(super) lean: [f32; 4],
}

impl SceneUniform {
    /// Haze and mist for this view. The camera is orthographic, so every
    /// pixel looks the same way and shares one scattered colour. The
    /// background stays black: terrain fills the view at every zoom.
    pub(super) fn breathe(
        &mut self,
        sun: Light,
        air: Air,
        camera: Camera,
        floor: f32,
        view: glam::Mat4,
    ) {
        let scatter = sun.scatter(-camera.direction());
        let target = view.project_point3(camera.center()).z;
        self.air = [floor, air.mist_height, air.mist, air.haze];
        self.scatter = scatter.extend(target).to_array();
    }

    pub(super) fn pack(
        [view, light]: [glam::Mat4; 2],
        sun: Light,
        limb_scale: f32,
        origin: [f32; 2],
    ) -> Self {
        Self {
            view: Projection::pack(view, sun.ambient, sun.direction.x),
            light: Projection::pack(light, sun.direct, sun.direction.z),
            limb_scale,
            sun_y: sun.direction.y,
            origin,
            exposure: 1.,
            ..bytemuck::Zeroable::zeroed()
        }
    }
}

// Adjacent runs in template order. Never reorder the underlying simulation.
#[derive(PartialEq)]
pub(crate) struct Frame {
    pub light: Light,
    /// Linear scale of the whole picture.
    pub exposure: f32,
    /// Haze, and the mist that stands now.
    pub air: Air,
    pub lamps: environment::Lamps,
    /// Rain, and the ground it wets.
    pub sky: environment::Sky,
    pub wind: environment::Wind,
    /// Presentation clock for moving surfaces, never simulation time.
    /// Stays zero unless flowing water can be in view, so any other
    /// view keeps its cached image.
    pub seconds: f32,
    /// Effects the scene has switched off. Part of the frame, so a
    /// change redraws a cached image.
    pub effects: Effects,
    /// Whether the surface clock runs for this view.
    #[cfg(feature = "viewer")]
    pub(crate) surface_moves: bool,
    #[cfg(test)]
    pub(super) stale_room_sun: bool,
    /// Leave the water out: the image is the bed it covers.
    #[cfg(test)]
    pub(super) dry: bool,
    pub(super) walkers: Vec<Walker>,
    pub(super) counts: Vec<usize>,
    pub(super) carts: Vec<Rigid>,
    pub(super) cart_counts: Vec<usize>,
}

impl Default for Frame {
    fn default() -> Self {
        let noon = crate::Environment::default().sample();
        Self {
            light: noon.light,
            exposure: noon.exposure,
            air: noon.air,
            lamps: noon.lamps,
            sky: noon.sky,
            wind: noon.wind,
            seconds: 0.,
            effects: Effects::default(),
            #[cfg(feature = "viewer")]
            surface_moves: false,
            #[cfg(test)]
            stale_room_sun: false,
            #[cfg(test)]
            dry: false,
            walkers: Vec::new(),
            counts: vec![0; Kind::all().count() * Load::worn()],
            carts: Vec::new(),
            cart_counts: vec![0; Rigid::runs()],
        }
    }
}

impl Frame {
    // Shadow visibility only multiplies the direct key, never the sky.
    pub(crate) fn shadow_direction(&self) -> Option<glam::Vec3> {
        (self.light.direct != glam::Vec3::ZERO).then_some(self.light.direction)
    }

    /// The same frame under the open sky: the sky pass is off.
    #[cfg(test)]
    pub(crate) fn open_sky(mut self) -> Self {
        self.effects.set(Effect::Sky, false);
        self
    }

    #[cfg(feature = "viewer")]
    /// Run the surface clock only while something it animates can be in the
    /// camera's view (wind, smoke, rain, a turning rotor, or a current whose
    /// surface is drawn), so every other view keeps comparing equal and
    /// reusing its last image. Set effects first.
    pub(crate) fn set_clock(&mut self, scene: &impl Scene, camera: Camera, seconds: f64) {
        let surface = self.effects.on(Effect::Water);
        let raining = self.sky.rain > 0. && self.effects.on(Effect::Rain);
        let airy = self.effects.on(Effect::Wind);
        let blowing = airy && self.wind.velocity != glam::Vec2::ZERO;
        let view = camera.view(scene.height_bounds());
        let mut flues = scene.pages().flat_map(|p| &p.flues);
        self.surface_moves = blowing
            || raining
            || scene.animated_in(view, surface)
            || airy && flues.any(|f| f.level(self.lamps, view) > 0.);
        self.seconds = if self.surface_moves {
            (seconds % MOTION_PERIOD) as f32
        } else {
            0.
        };
    }

    pub fn prepare(&mut self, snapshot: environment::Snapshot) {
        self.stand_in(snapshot);
        self.walkers.clear();
        self.counts.fill(0);
        self.carts.clear();
        self.cart_counts.fill(0);
    }

    /// Take on a moment's light and air, and keep who stands in it.
    pub(crate) fn stand_in(&mut self, snapshot: environment::Snapshot) {
        self.light = snapshot.light;
        self.exposure = snapshot.exposure;
        self.air = snapshot.air;
        self.lamps = snapshot.lamps;
        self.sky = snapshot.sky;
        self.wind = snapshot.wind;
    }

    pub fn push(&mut self, pose: Walker, kind: Kind, load: Load) {
        insert_run(&mut self.walkers, &mut self.counts, pose, load.on(kind));
    }

    /// A towed vehicle, by its kit index, carrying a load.
    pub fn push_towed(&mut self, pose: Rigid, vehicle: usize, load: Load) {
        let run = Load(vehicle * Load::count() + load.0);
        insert_run(&mut self.carts, &mut self.cart_counts, pose, run);
    }

    /// A load by itself, on the ground here.
    pub fn push_dropped(&mut self, at: glam::DVec3, facing: glam::DVec3, load: Load) {
        let pose = Rigid::pose(at, facing, 0., 0);
        let run = Rigid::dropped(load);
        insert_run(&mut self.carts, &mut self.cart_counts, pose, run);
    }

    /// A fresh break in the face of something, which looks this way.
    pub fn push_gash(&mut self, at: glam::DVec3, out: glam::DVec3) {
        let pose = Rigid::pose(at, out, 0., 0);
        insert_run(&mut self.carts, &mut self.cart_counts, pose, Rigid::gash());
    }

    /// Somebody who fell, with their feet the way they faced.
    pub fn push_fallen(&mut self, kind: Kind, look: usize, at: glam::DVec3, facing: glam::DVec3) {
        let pose = Rigid::pose(at, facing, 0., kind.roll_outfit(look));
        let run = Rigid::lying(kind);
        insert_run(&mut self.carts, &mut self.cart_counts, pose, run);
    }

    pub fn len(&self) -> usize {
        self.walkers.len()
    }
}

fn insert_run<T>(items: &mut Vec<T>, counts: &mut [usize], item: T, load: Load) {
    let end = items.len();
    items.push(item);
    // Move only the first pose of each subsequent run to make room.
    let mut start = end;
    for &count in counts[load.0 + 1..].iter().rev() {
        items.swap(start - count, start);
        start -= count;
    }
    counts[load.0] += 1;
}

impl Renderer {
    /// Grow the pose buffers to fit the frame's walkers and carts, and
    /// upload their poses. Returns the bytes uploaded.
    pub(super) fn upload_movers(&mut self, frame: &Frame) -> u64 {
        if (frame.len() * size_of::<Walker>()) as u64 > self.instances.size() {
            let bytes = frame.len().next_power_of_two() * size_of::<Walker>();
            self.instances = Self::pose_buffer(&self.device, bytes);
        }
        let cart_bytes = size_of_val(frame.carts.as_slice());
        if cart_bytes as u64 > self.cart_poses.size() {
            self.cart_poses = Self::pose_buffer(&self.device, cart_bytes.next_power_of_two());
        }
        let mut uploaded = 0;
        if !frame.walkers.is_empty() {
            let bytes = bytemuck::cast_slice(&frame.walkers);
            self.queue.write_buffer(&self.instances, 0, bytes);
            uploaded += bytes.len() as u64;
            #[cfg(test)]
            super::submitted_bytes(bytes.len());
        }
        if !frame.carts.is_empty() {
            let bytes = bytemuck::cast_slice(&frame.carts);
            self.queue.write_buffer(&self.cart_poses, 0, bytes);
            uploaded += bytes.len() as u64;
        }
        uploaded
    }
}
