//! Shared drawing path for native viewports and offscreen captures.
mod atlas;
mod buffers;
mod camera;
// The headless build draws captures with every effect on.
#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
mod effects;
mod lamps;
mod mesh;
#[cfg(feature = "viewer")]
pub(crate) use mesh::BLOCK_FACES;
mod multisample;
mod rain;
mod smoke;
#[cfg(test)]
mod tests;
// The renderer times its passes in every build; only the viewer reads them.
#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
pub(crate) mod timestamps;
mod trees;
mod visibility;
mod water;

use crate::{
    Part, World,
    environment::{Air, Light},
    kit::villagers::Kind,
};
pub use atlas::{AtlasStats, finish_code};
use base64::{Engine, engine::general_purpose::STANDARD};
#[cfg(any(feature = "viewer", test))]
pub(crate) use buffers::Geometry;
pub use buffers::StaticUpload;
pub(crate) use buffers::{Page, RegionMeshes, Scene};
pub use camera::{Camera, PickCamera};
pub use effects::Effects;
#[cfg(feature = "viewer")]
pub use effects::{EFFECTS, Effect, Skips};
pub use lamps::LampStats;
use mesh::{BodyVertex, Mesh, Vertex};
pub(crate) use mesh::{Load, Rigid, Walker, measure_vehicle};
pub use multisample::Multisample;
use serde::Serialize;
use std::{sync::mpsc, time::Duration};
pub use timestamps::ScenePass;
use wgpu::{self as gpu, util::DeviceExt};

const COLOR: gpu::TextureFormat = gpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH: gpu::TextureFormat = gpu::TextureFormat::Depth32Float;
/// Device features a renderer asks for where the adapter has them: the
/// adapter's own sample counts beyond WebGPU's guaranteed 4.
pub const MULTISAMPLE_FEATURES: gpu::Features =
    gpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
const SHADOW_SIDE: u32 = 2048;
/// Texels on a side of the sky pass's top-down map.
const SKY_SIDE: u32 = 1024;
/// Sky-map texel, in metres, at which settlement.wgsl's `sky_visibility`
/// has faded to nothing: the pass is skipped from here out.
const SKY_FADED_TEXEL: f32 = 0.6;
const WAIT: Duration = Duration::from_secs(10);

#[cfg(test)]
thread_local! {
    pub(crate) static SUBMITTED_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn submitted_bytes(n: usize) {
    SUBMITTED_BYTES.set(SUBMITTED_BYTES.get() + n as u64);
}

// Mirrored by Projection, clip() and lighting() in settlement.wgsl.
// Orthographic W is always one. Its redundant row carries RGB and one
// direction component; the 240-byte frame upload adds the clock, the
// exposure, the effects that are off, the air and the weather.
// Revisit before using perspective or cascades. CPU culling stays unpacked.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Projection {
    columns: [[f32; 4]; 4],
}

impl Projection {
    fn pack(matrix: glam::Mat4, rgb: glam::Vec3, component: f32) -> Self {
        debug_assert_eq!(matrix.row(3), glam::Vec4::W);
        let mut columns = matrix.to_cols_array_2d();
        for (column, value) in columns.iter_mut().zip(rgb.extend(component).to_array()) {
            column[3] = value;
        }
        Self { columns }
    }
}

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct SceneUniform {
    view: Projection,
    light: Projection,
    limb_scale: f32,
    sun_y: f32,
    origin: [f32; 2],
    seconds: f32,
    exposure: f32,
    effects_off: u32,
    /// Metres from the world origin to the land's edge, or zero.
    land: f32,
    /// Lowest ground, mist height, mist and haze extinction per metre.
    air: [f32; 4],
    /// Linear light the air scatters toward the eye, then the clip depth
    /// of the camera target, behind which haze starts.
    scatter: [f32; 4],
    /// How hard it rains, how wet the ground is, and how far the still sky
    /// map can be trusted to say what stands over a spot. Then nothing.
    rain: [f32; 4],
    /// Where the wind goes, east and south in metres a second, and the share
    /// by which gusts change it. Then nothing.
    wind: [f32; 4],
    /// How the rain leans, east and south per metre of fall, and the height
    /// at which the rain map lies straight under the sky pass's square.
    lean: [f32; 4],
}

impl SceneUniform {
    /// Haze and mist for this view. The camera is orthographic, so every
    /// pixel looks the same way and shares one scattered colour. The
    /// background stays black: terrain fills the view at every zoom.
    fn breathe(&mut self, sun: Light, air: Air, camera: Camera, floor: f32, view: glam::Mat4) {
        let scatter = sun.scatter(-camera.direction());
        let target = view.project_point3(camera.center()).z;
        self.air = [floor, air.mist_height, air.mist, air.haze];
        self.scatter = scatter.extend(target).to_array();
    }

    fn pack([view, light]: [glam::Mat4; 2], sun: Light, limb_scale: f32, origin: [f32; 2]) -> Self {
        Self {
            view: Projection::pack(view, sun.ambient, sun.direction.x),
            light: Projection::pack(light, sun.direct, sun.direction.z),
            limb_scale,
            sun_y: sun.direction.y,
            origin,
            seconds: 0.,
            exposure: 1.,
            effects_off: 0,
            land: 0.,
            air: [0.; 4],
            scatter: [0.; 4],
            rain: [0.; 4],
            wind: [0.; 4],
            lean: [0.; 4],
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Capture {
    pub camera: Camera,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cutaway: Option<String>,
    pub backend: String,
    pub stats: DrawStats,
    pub png_base64: String,
}

/// Static triangles for the last image, excluding moving instances.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct StaticTriangles {
    pub uploaded: u32,
    pub camera: u32,
    pub shadow: u32,
}

/// One settlement draw, including the sun pass. Not the UI or PNG readback.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct DrawStats {
    pub draw_calls: u32,
    /// Render passes this draw encoded, whichever they are.
    pub passes: u32,
    pub bind_group_sets: u32,
    pub triangles: u64,
    pub last_static: StaticTriangles,
    pub last_upload: StaticUpload,
    pub dynamic_upload_bytes: u64,
    /// The list of lamps, which goes up again only when it changes.
    pub lamp_upload_bytes: u64,
    /// The list of smoking flues, likewise.
    pub smoke_upload_bytes: u64,
    pub scene_vertex_bytes: u64,
    pub scene_index_bytes: u64,
    pub atlas: AtlasStats,
    pub estimated_renderer_bytes: u64,
    /// The sky pass's draws, kept apart so the scene's own counts stay
    /// comparable. Its pass counts in `passes` like any other.
    pub sky: SkyDraws,
    pub lamps: LampStats,
}

/// Draws and triangles of the top-down sky pass in one image.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct SkyDraws {
    pub draw_calls: u32,
    pub bind_group_sets: u32,
    pub triangles: u64,
}

impl DrawStats {
    fn record(&mut self, elements: usize, count: u32) {
        self.draw_calls += 1;
        self.triangles += (elements / 3) as u64 * u64::from(count);
    }

    /// Add one pass's draws, the sky passes' to their own counts.
    fn add(&mut self, pass: Self, sky: bool) {
        self.passes += pass.passes;
        if sky {
            self.sky.draw_calls += pass.draw_calls;
            self.sky.bind_group_sets += pass.bind_group_sets;
            self.sky.triangles += pass.triangles;
        } else {
            self.draw_calls += pass.draw_calls;
            self.bind_group_sets += pass.bind_group_sets;
            self.triangles += pass.triangles;
        }
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn cached(self) -> Self {
        Self {
            last_static: self.last_static,
            last_upload: self.last_upload,
            scene_vertex_bytes: self.scene_vertex_bytes,
            scene_index_bytes: self.scene_index_bytes,
            atlas: self.atlas,
            estimated_renderer_bytes: self.estimated_renderer_bytes,
            ..Self::default()
        }
    }
}

const INITIAL_WALKERS: usize = 128;

/// Presentation seconds wrap here. Every surface motion cycle in
/// settlement.wgsl and every rotor's turn divides it, so the wrap is
/// seamless.
pub(crate) const MOTION_PERIOD: f64 = 1024.;

// Adjacent runs in template order. Never reorder the underlying simulation.
#[derive(PartialEq)]
pub(crate) struct Frame {
    pub light: Light,
    /// Linear scale of the whole picture.
    pub exposure: f32,
    /// Haze, and the mist that stands now.
    pub air: Air,
    /// How the lamps burn now.
    pub lamps: crate::environment::Lamps,
    /// Rain, and the ground it wets.
    pub sky: crate::environment::Sky,
    pub wind: crate::environment::Wind,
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
    stale_room_sun: bool,
    /// Leave the water out: the image is the bed it covers.
    #[cfg(test)]
    dry: bool,
    walkers: Vec<Walker>,
    counts: Vec<usize>,
    carts: Vec<Rigid>,
    cart_counts: Vec<usize>,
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
        self.effects.set(effects::Effect::Sky, false);
        self
    }

    #[cfg(feature = "viewer")]
    /// Run the surface clock only while something it animates can be in the
    /// camera's view (wind, smoke, rain, a turning rotor, or a current whose surface is drawn),
    /// so every other view keeps comparing equal and reusing its last
    /// image. Set effects first.
    pub(crate) fn set_clock(&mut self, scene: &impl Scene, camera: Camera, seconds: f64) {
        let surface = self.effects.on(effects::Effect::Water);
        let raining = self.sky.rain > 0. && self.effects.on(effects::Effect::Rain);
        let airy = self.effects.on(effects::Effect::Wind);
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

    pub fn prepare(&mut self, snapshot: crate::environment::Snapshot) {
        self.stand_in(snapshot);
        self.walkers.clear();
        self.counts.fill(0);
        self.carts.clear();
        self.cart_counts.fill(0);
    }

    /// Take on a moment's light and air, and keep who stands in it.
    pub(crate) fn stand_in(&mut self, snapshot: crate::environment::Snapshot) {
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

// Instances of each run sit together, so each run is one draw.
fn draw_runs(
    pass: &mut gpu::RenderPass<'_>,
    stats: &mut DrawStats,
    instances: &gpu::Buffer,
    stride: usize,
    runs: &[std::ops::Range<u32>],
    counts: &[usize],
) -> usize {
    let mut first = 0;
    for (vertices, &count) in runs.iter().zip(counts) {
        if count > 0 {
            let offset = (first * stride) as u64;
            pass.set_vertex_buffer(1, instances.slice(offset..));
            stats.record(vertices.len(), count as u32);
            pass.draw(vertices.clone(), 0..count as u32);
            first += count;
        }
    }
    first
}

struct Batch {
    pipeline: gpu::RenderPipeline,
    group: gpu::BindGroup,
}

impl Batch {
    fn bind(&self, pass: &mut gpu::RenderPass<'_>, stats: &mut DrawStats) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        stats.bind_group_sets += 1;
    }
}

#[derive(Clone, Copy)]
enum Input {
    Static,
    Blocks,
    Parts,
    Trees,
    Walkers,
    Rigid,
    /// Static geometry blended over the solid pass's colour and depth.
    Water,
    /// Streaks blended the same way, placed by the shader alone.
    Rain,
    /// Puffs of smoke, blended and placed likewise.
    Smoke,
}

/// What each scene pass draws. The passes themselves are `ScenePass`.
impl ScenePass {
    fn content(self) -> Content {
        match self {
            ScenePass::SkyStill | ScenePass::RainStill => Content::Still,
            ScenePass::SkyMovers => Content::Moving,
            ScenePass::Shadow | ScenePass::Camera | ScenePass::Water => Content::All,
        }
    }
}

/// Which geometry a pass draws: whatever its pose at this frame's clock
/// changes (walkers, carts, turning rotors) or everything else.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Content {
    All,
    Still,
    Moving,
}

impl Content {
    fn still(self) -> bool {
        self != Content::Moving
    }

    fn moving(self) -> bool {
        self != Content::Still
    }
}

/// Everything the still part of the sky map, or the rain map, depends on; it is redrawn
/// exactly when one of these changes. The depth pass reads only positions:
/// the square (its matrix, which also follows the height bounds), the
/// origin positions are relative to, the tree detail, and the resident
/// pages, which never change after upload, so streaming, building edits,
/// physical roof loss, walls and gates, valley previews and scene switches
/// all arrive as different pages. Cutaways never reach the sky map, and
/// light, effects and the clock move only shading and movers.
#[derive(PartialEq)]
struct SkyKey {
    square: [u32; 16],
    origin: [u32; 2],
    limb_scale: u32,
    pages: Vec<u64>,
}

impl SkyKey {
    fn new(square: glam::Mat4, origin: [f32; 2], limb_scale: f32, scene: &impl Scene) -> Self {
        Self {
            square: square.to_cols_array().map(f32::to_bits),
            origin: origin.map(f32::to_bits),
            limb_scale: limb_scale.to_bits(),
            pages: scene.pages().map(|p| p.serial).collect(),
        }
    }
}

struct Pass {
    scene: Batch,
    blocks: Batch,
    parts: Batch,
    trees: Batch,
    walkers: Batch,
    rigid: Batch,
}

pub(crate) struct Renderer {
    pub(crate) device: gpu::Device,
    pub(crate) queue: gpu::Queue,
    pub(crate) backend: String,
    atlas: AtlasStats,
    #[cfg(test)]
    paint: gpu::TextureView,
    sun: Pass,
    sky: Pass,
    /// The still scene again, as the leaning rain sees it.
    leaning: Pass,
    color: Pass,
    water: Batch,
    rain: Batch,
    smoke: smoke::Smoke,
    shadow: gpu::TextureView,
    sky_map: gpu::TextureView,
    sky_still: gpu::TextureView,
    rain_map: gpu::TextureView,
    /// What `sky_still` and `rain_map` hold; None until drawn.
    sky_key: Option<SkyKey>,
    rain_key: Option<SkyKey>,
    /// Redraw the still sky map every frame, the reference the cache must
    /// match byte for byte.
    #[cfg(test)]
    pub(crate) uncached_sky: bool,
    uniform: gpu::Buffer,
    sky_frame: gpu::Buffer,
    rain_frame: gpu::Buffer,
    lamplight: lamps::Lamplight,
    template: gpu::Buffer,
    bodies: Vec<std::ops::Range<u32>>,
    carts: Vec<std::ops::Range<u32>>,
    cube: gpu::Buffer,
    parts: SharedParts,
    trees: [trees::Template; 2],
    #[cfg(test)]
    tree_draws: [Vec<trees::Submission>; 2],
    instances: gpu::Buffer,
    cart_poses: gpu::Buffer,
    /// GPU time of each scene pass, where the device offers timestamps.
    passes: timestamps::Passes,
    /// Samples per pixel of every camera and water target and pipeline.
    pub(crate) msaa: Multisample,
}

/// Every kit part's mesh, uploaded once and drawn by each placement.
struct SharedParts {
    vertices: gpu::Buffer,
    indices: gpu::Buffer,
    ranges: Vec<std::ops::Range<u32>>,
}

impl SharedParts {
    fn new(device: &gpu::Device) -> Self {
        let meshes = mesh::PartMeshes::build();
        let buffer = |label, contents, usage| {
            device.create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        Self {
            vertices: buffer(
                "shared part vertices",
                bytemuck::cast_slice(&meshes.vertices),
                gpu::BufferUsages::VERTEX,
            ),
            indices: buffer(
                "shared part indices",
                bytemuck::cast_slice(&meshes.indices),
                gpu::BufferUsages::INDEX,
            ),
            ranges: meshes.ranges,
        }
    }

    fn triangles(&self, part: crate::kit::parts::PartId) -> u32 {
        self.ranges[usize::from(part.0)].len() as u32 / 3
    }

    fn uploaded(&self, parts: &buffers::PartBatch) -> u32 {
        parts
            .parts
            .iter()
            .map(|(part, run)| {
                let chunks = &parts.chunks[run.clone()];
                let span = chunks[0].range().start..chunks[chunks.len() - 1].range().end;
                self.triangles(*part) * span.len() as u32
            })
            .sum()
    }

    /// Each draw of a page's parts: the part's mesh, the instances and
    /// their triangles. A part's visible cells merge into one draw
    /// unless a substantial culled gap separates them, as for blocks.
    fn draws(
        &self,
        parts: &buffers::PartBatch,
        cull: Option<glam::Mat4>,
        hidden: &[u32],
        content: Content,
        mut emit: impl FnMut(std::ops::Range<u32>, std::ops::Range<u32>, u32),
    ) {
        // Only the sky passes split still from moving, and they hide no roof.
        debug_assert!(content == Content::All || hidden.is_empty());
        let hidden = match content {
            Content::Still => parts.moving.as_slice(),
            Content::All | Content::Moving => hidden,
        };
        for (part, run) in &parts.parts {
            let chunks = &parts.chunks[run.clone()];
            let span = chunks[0].range().start..chunks[chunks.len() - 1].range().end;
            let mesh = self.ranges[usize::from(part.0)].clone();
            let triangles = self.triangles(*part);
            if content == Content::Moving {
                // Few and swept by their rotors: drawn whole, never culled.
                for instances in runs_within(&parts.moving, span) {
                    emit(
                        mesh.clone(),
                        instances.clone(),
                        triangles * instances.len() as u32,
                    );
                }
                continue;
            }
            let mut draw = |range| {
                for instances in shown(range, hidden) {
                    emit(
                        mesh.clone(),
                        instances.clone(),
                        triangles * instances.len() as u32,
                    );
                }
            };
            match cull {
                Some(matrix) => visibility::runs(chunks, span, matrix, mesh.len() as u32, draw),
                None => draw(span),
            }
        }
    }
}

/// The contiguous runs of sorted instance indices inside a range.
fn runs_within(
    indices: &[u32],
    range: std::ops::Range<u32>,
) -> impl Iterator<Item = std::ops::Range<u32>> {
    let start = indices.partition_point(|&i| i < range.start);
    let end = indices.partition_point(|&i| i < range.end);
    indices[start..end]
        .chunk_by(|a, b| *b == a + 1)
        .map(|run| run[0]..run[run.len() - 1] + 1)
}

/// Split an instance range around sorted hidden instances.
fn shown(
    range: std::ops::Range<u32>,
    hidden: &[u32],
) -> impl Iterator<Item = std::ops::Range<u32>> {
    let start = hidden.partition_point(|&i| i < range.start);
    let end = hidden.partition_point(|&i| i < range.end);
    let cuts = &hidden[start..end];
    let mut from = range.start;
    cuts.iter().map(Some).chain([None]).filter_map(move |cut| {
        let to = cut.map_or(range.end, |&c| c);
        let shown = from..to;
        from = to + 1;
        (!shown.is_empty()).then_some(shown)
    })
}

pub(crate) struct Target {
    color: gpu::TextureView,
    depth: gpu::TextureView,
    bed: gpu::BindGroup,
    resolved: gpu::TextureView,
    pub output: gpu::Texture,
}

#[cfg(feature = "viewer")]
pub(crate) fn pick_sites<'a>(
    sites: impl Iterator<Item = (&'a String, &'a crate::PlacedSite)>,
    ray: crate::geometry::Cast,
    cutaway: Option<&str>,
) -> Option<(String, Part)> {
    Mesh::pick_sites(sites, ray, cutaway)
}

pub(crate) fn pick(
    world: &crate::World,
    ray: crate::geometry::Cast,
    cutaway: Option<&str>,
) -> Option<(String, Part)> {
    Mesh::pick(world, ray, cutaway)
}

pub(crate) fn texture(
    device: &gpu::Device,
    label: &str,
    size: [u32; 2],
    format: gpu::TextureFormat,
    sample_count: u32,
    extra: gpu::TextureUsages,
) -> gpu::Texture {
    device.create_texture(&gpu::TextureDescriptor {
        label: Some(label),
        size: gpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: gpu::TextureDimension::D2,
        format,
        usage: gpu::TextureUsages::RENDER_ATTACHMENT | extra,
        // egui samples the encoded sRGB bytes without a second transfer function.
        view_formats: if extra.contains(gpu::TextureUsages::TEXTURE_BINDING) && format == COLOR {
            &[gpu::TextureFormat::Rgba8Unorm]
        } else {
            &[]
        },
    })
}

fn pipeline(
    device: &gpu::Device,
    shader: &gpu::ShaderModule,
    shadow: bool,
    input: Input,
    samples: u32,
) -> gpu::RenderPipeline {
    let entry = match (shadow, input) {
        (true, Input::Static) => "shadow",
        (false, Input::Static | Input::Water) => "project",
        (true, Input::Blocks) => "block_shadow",
        (false, Input::Blocks) => "block_project",
        (true, Input::Parts) => "part_shadow",
        (false, Input::Parts) => "part_project",
        (true, Input::Walkers) => "body_shadow",
        (false, Input::Walkers) => "body_project",
        (true, Input::Rigid) => "rigid_shadow",
        (false, Input::Rigid) => "rigid_project",
        (true, Input::Trees) => "tree_shadow",
        (false, Input::Trees) => "tree_project",
        (false, Input::Rain) => "streak",
        (false, Input::Smoke) => "puff",
        (true, Input::Water | Input::Rain | Input::Smoke) => {
            unreachable!("they cast no sun shadow")
        }
    };
    let blended = matches!(input, Input::Water | Input::Rain | Input::Smoke);
    let targets = [Some(gpu::ColorTargetState {
        format: COLOR,
        blend: blended.then_some(water::BLEND),
        write_mask: gpu::ColorWrites::ALL,
    })];
    let tree_layout = trees::layouts();
    let block_layout = [Some(gpu::VertexBufferLayout {
        array_stride: size_of::<mesh::Block>() as u64,
        step_mode: gpu::VertexStepMode::Instance,
        attributes: &gpu::vertex_attr_array![0=>Float32x3,1=>Unorm8x4,2=>Float32x3,3=>Float32x3,4=>Float32x3],
    })];
    let part_layout = [
        Some(gpu::VertexBufferLayout {
            array_stride: size_of::<mesh::Placed>() as u64,
            step_mode: gpu::VertexStepMode::Instance,
            attributes: &gpu::vertex_attr_array![0=>Float32x3,1=>Unorm8x4,2=>Float32x3,3=>Float32x3,4=>Float32x3,5=>Float32x4,6=>Float32x4,7=>Unorm8x4],
        }),
        Some(gpu::VertexBufferLayout {
            array_stride: size_of::<mesh::PartVertex>() as u64,
            step_mode: gpu::VertexStepMode::Vertex,
            attributes: &gpu::vertex_attr_array![8=>Float32x3,9=>Float32x3,10=>Unorm8x4,11=>Float32x2],
        }),
    ];
    let scene_layout = [Some(gpu::VertexBufferLayout {
        array_stride: size_of::<Vertex>() as u64,
        step_mode: gpu::VertexStepMode::Vertex,
        attributes: &gpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4],
    })];
    let body_layout = [
        Some(gpu::VertexBufferLayout {
            array_stride: size_of::<BodyVertex>() as u64,
            step_mode: gpu::VertexStepMode::Vertex,
            attributes: &gpu::vertex_attr_array![0=>Float32x3,1=>Unorm8x4,2=>Float32x2,8=>Float32x2],
        }),
        Some(gpu::VertexBufferLayout {
            array_stride: size_of::<Walker>() as u64,
            step_mode: gpu::VertexStepMode::Instance,
            attributes: &gpu::vertex_attr_array![3=>Float32x3,4=>Uint16x2,5=>Snorm16x2,6=>Uint32,7=>Uint32x2],
        }),
    ];
    let rigid_layout = [
        Some(gpu::VertexBufferLayout {
            array_stride: size_of::<BodyVertex>() as u64,
            step_mode: gpu::VertexStepMode::Vertex,
            attributes: &gpu::vertex_attr_array![0=>Float32x3,1=>Unorm8x4,2=>Float32x2,8=>Float32x2],
        }),
        Some(gpu::VertexBufferLayout {
            array_stride: size_of::<Rigid>() as u64,
            step_mode: gpu::VertexStepMode::Instance,
            attributes: &gpu::vertex_attr_array![3=>Float32x3,4=>Snorm16x4,5=>Float32,6=>Uint32],
        }),
    ];
    let descriptor = gpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: None,
        vertex: gpu::VertexState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: gpu::PipelineCompilationOptions {
                constants: if matches!(input, Input::Trees) {
                    trees::CONSTANTS
                } else {
                    &[]
                },
                ..Default::default()
            },
            buffers: match input {
                Input::Static | Input::Water => &scene_layout,
                Input::Blocks => &block_layout,
                Input::Parts => &part_layout,
                Input::Trees => &tree_layout,
                Input::Walkers => &body_layout,
                Input::Rigid => &rigid_layout,
                Input::Rain | Input::Smoke => &[],
            },
        },
        primitive: Default::default(),
        depth_stencil: Some(gpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(!blended),
            depth_compare: Some(gpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: if shadow {
                gpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.,
                    clamp: 0.,
                }
            } else {
                Default::default()
            },
        }),
        multisample: gpu::MultisampleState {
            count: if shadow { 1 } else { samples },
            ..Default::default()
        },
        fragment: (!shadow).then_some(gpu::FragmentState {
            module: shader,
            entry_point: Some(match input {
                Input::Water => "shade_water",
                Input::Rain => "shade_rain",
                Input::Smoke => "shade_smoke",
                _ => "shade",
            }),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    };
    #[cfg(test)]
    if matches!(input, Input::Trees) {
        assert_eq!(
            descriptor.vertex.compilation_options.constants,
            trees::CONSTANTS,
            "{entry}"
        );
    }
    device.create_render_pipeline(&descriptor)
}

impl Renderer {
    pub fn new() -> Result<Self, String> {
        Self::offscreen(gpu::Features::empty())
    }

    fn offscreen(optional: gpu::Features) -> Result<Self, String> {
        let instance = gpu::Instance::new(gpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .map_err(|e| format!("no offscreen adapter: {e}"))?;
        let desc = gpu::DeviceDescriptor {
            required_features: adapter.features() & (optional | MULTISAMPLE_FEATURES),
            ..Default::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&desc))
            .map_err(|e| format!("cannot open GPU device: {e}"))?;
        let backend = format!("{:?}", adapter.get_info().backend);
        let msaa = Multisample::choose(&adapter, &device);
        Self::with_device(device, queue, backend, msaa)
    }

    pub fn with_device(
        device: gpu::Device,
        queue: gpu::Queue,
        backend: String,
        msaa: Multisample,
    ) -> Result<Self, String> {
        Self::with_shader(
            device,
            queue,
            backend,
            msaa,
            gpu::include_wgsl!("settlement.wgsl"),
            SHADOW_SIDE,
        )
    }

    fn with_shader(
        device: gpu::Device,
        queue: gpu::Queue,
        backend: String,
        msaa: Multisample,
        source: gpu::ShaderModuleDescriptor<'_>,
        shadow_side: u32,
    ) -> Result<Self, String> {
        let (paint, atlas) = atlas::upload(&device, &queue)?;
        let scope = device.push_error_scope(gpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(source);
        let shadow = texture(
            &device,
            "sun depth",
            [shadow_side; 2],
            DEPTH,
            1,
            if cfg!(test) {
                gpu::TextureUsages::TEXTURE_BINDING | gpu::TextureUsages::COPY_SRC
            } else {
                gpu::TextureUsages::TEXTURE_BINDING
            },
        )
        .create_view(&Default::default());
        let sampler = device.create_sampler(&gpu::SamplerDescriptor {
            compare: Some(gpu::CompareFunction::LessEqual),
            mag_filter: gpu::FilterMode::Linear,
            min_filter: gpu::FilterMode::Linear,
            ..Default::default()
        });
        let brush = device.create_sampler(&gpu::SamplerDescriptor {
            label: Some("painted finishes"),
            address_mode_u: gpu::AddressMode::Repeat,
            address_mode_v: gpu::AddressMode::Repeat,
            mag_filter: gpu::FilterMode::Linear,
            min_filter: gpu::FilterMode::Linear,
            mipmap_filter: gpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let frame = |label| {
            device.create_buffer(&gpu::BufferDescriptor {
                label: Some(label),
                size: size_of::<SceneUniform>() as u64,
                usage: gpu::BufferUsages::UNIFORM | gpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let uniform = frame("camera and sun");
        let sky_frame = frame("sky view");
        let rain_frame = frame("rain view");
        let sky_map = texture(
            &device,
            "sky depth",
            [SKY_SIDE; 2],
            DEPTH,
            1,
            gpu::TextureUsages::TEXTURE_BINDING | gpu::TextureUsages::COPY_DST,
        )
        .create_view(&Default::default());
        let still = |label| {
            texture(
                &device,
                label,
                [SKY_SIDE; 2],
                DEPTH,
                1,
                gpu::TextureUsages::TEXTURE_BINDING | gpu::TextureUsages::COPY_SRC,
            )
            .create_view(&Default::default())
        };
        let sky_still = still("still sky depth");
        let rain_map = still("rain depth");
        let lamplight = lamps::Lamplight::new(&device);
        // The camera pass's bindings after its frame at binding 0.
        let entries = [
            gpu::BindGroupEntry {
                binding: 1,
                resource: gpu::BindingResource::TextureView(&shadow),
            },
            gpu::BindGroupEntry {
                binding: 2,
                resource: gpu::BindingResource::Sampler(&sampler),
            },
            gpu::BindGroupEntry {
                binding: 3,
                resource: gpu::BindingResource::TextureView(&paint),
            },
            gpu::BindGroupEntry {
                binding: 4,
                resource: gpu::BindingResource::Sampler(&brush),
            },
            gpu::BindGroupEntry {
                binding: 7,
                resource: gpu::BindingResource::TextureView(&sky_map),
            },
            gpu::BindGroupEntry {
                binding: 8,
                resource: sky_frame.as_entire_binding(),
            },
            gpu::BindGroupEntry {
                binding: 9,
                resource: lamplight.buffer.as_entire_binding(),
            },
            gpu::BindGroupEntry {
                binding: 10,
                resource: gpu::BindingResource::TextureView(&sky_still),
            },
            gpu::BindGroupEntry {
                binding: 11,
                resource: gpu::BindingResource::TextureView(&rain_map),
            },
        ];
        let directions = device.create_buffer_init(&gpu::util::BufferInitDescriptor {
            label: Some("crown rotations"),
            contents: bytemuck::cast_slice(crate::geometry::nature::DIRECTIONS.as_slice()),
            usage: gpu::BufferUsages::UNIFORM,
        });
        // A depth-only pass draws through the shadow entries from its own
        // frame; the sky pass shares the sun's pipelines.
        let make_pass = |light: bool, scene: &gpu::Buffer, shared: Option<&Pass>| {
            let batch = |input, shared: Option<&Batch>| {
                let pipeline = shared.map_or_else(
                    || pipeline(&device, &shader, light, input, msaa.samples),
                    |b| b.pipeline.clone(),
                );
                let mut bindings = vec![gpu::BindGroupEntry {
                    binding: 0,
                    resource: scene.as_entire_binding(),
                }];
                if !light {
                    bindings.extend(entries.iter().cloned());
                }
                if matches!(input, Input::Trees) {
                    bindings.push(gpu::BindGroupEntry {
                        binding: 5,
                        resource: directions.as_entire_binding(),
                    });
                }
                let group = device.create_bind_group(&gpu::BindGroupDescriptor {
                    label: Some(if light { "light view" } else { "camera view" }),
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &bindings,
                });
                Batch { pipeline, group }
            };
            Pass {
                scene: batch(Input::Static, shared.map(|p| &p.scene)),
                blocks: batch(Input::Blocks, shared.map(|p| &p.blocks)),
                parts: batch(Input::Parts, shared.map(|p| &p.parts)),
                trees: batch(Input::Trees, shared.map(|p| &p.trees)),
                walkers: batch(Input::Walkers, shared.map(|p| &p.walkers)),
                rigid: batch(Input::Rigid, shared.map(|p| &p.rigid)),
            }
        };
        let sun = make_pass(true, &uniform, None);
        let sky = make_pass(true, &sky_frame, Some(&sun));
        let leaning = make_pass(true, &rain_frame, Some(&sun));
        let color = make_pass(false, &uniform, None);
        let water = water::batch(&device, &uniform, &entries, msaa.samples);
        let rain = rain::batch(&device, &uniform, &entries, msaa.samples);
        let smoke = smoke::Smoke::new(&device, &uniform, msaa.samples);
        let cube = device.create_buffer_init(&gpu::util::BufferInitDescriptor {
            label: Some("shared building cube"),
            contents: bytemuck::cast_slice(&*mesh::CUBE),
            usage: gpu::BufferUsages::INDEX,
        });
        let parts = SharedParts::new(&device);
        let (mut vertices, bodies) = Walker::templates();
        let carts = Rigid::templates(&mut vertices);
        let template = device.create_buffer_init(&gpu::util::BufferInitDescriptor {
            label: Some("shared walker"),
            contents: bytemuck::cast_slice(&vertices),
            usage: gpu::BufferUsages::VERTEX,
        });
        let trees = [false, true].map(|fir| trees::Template::new(&device, fir));
        let instances = Self::pose_buffer(&device, INITIAL_WALKERS * size_of::<Walker>());
        let cart_poses = Self::pose_buffer(&device, 8 * size_of::<Rigid>());
        if let Some(err) = pollster::block_on(scope.pop()) {
            return Err(err.to_string());
        }
        Ok(Self {
            passes: timestamps::Passes::new(&device, &queue),
            msaa,
            device,
            queue,
            backend,
            atlas,
            #[cfg(test)]
            paint,
            template,
            bodies,
            carts,
            cart_poses,
            cube,
            parts,
            trees,
            #[cfg(test)]
            tree_draws: Default::default(),
            instances,
            sun,
            sky,
            leaning,
            color,
            water,
            rain,
            smoke,
            shadow,
            sky_map,
            sky_still,
            rain_map,
            sky_key: None,
            rain_key: None,
            #[cfg(test)]
            uncached_sky: false,
            uniform,
            lamplight,
            sky_frame,
            rain_frame,
        })
    }

    /// GPU time of each scene pass over the last frames drawn.
    #[cfg(feature = "viewer")]
    pub(crate) fn gpu_passes(&self) -> timestamps::GpuPasses {
        self.passes.report()
    }

    /// Time scene passes while F4 shows them.
    #[cfg(feature = "viewer")]
    pub(crate) fn show_passes(&mut self, shown: bool) {
        self.passes.show(shown);
    }

    /// Drop pass figures from a scene no longer shown.
    #[cfg(feature = "viewer")]
    pub(crate) fn restart_passes(&mut self) {
        self.passes.restart();
    }

    /// Read finished pass timings even when no scene is drawn, so a
    /// reused picture never leaves F4 on stale figures.
    #[cfg(feature = "viewer")]
    pub(crate) fn settle_passes(&mut self) {
        if !self.passes.pending() {
            return;
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        if self.passes.collect(&self.device, &mut encoder) {
            self.queue.submit([encoder.finish()]);
        }
    }

    pub fn target(&self, size: [u32; 2]) -> Target {
        let msaa = |format, extra| {
            texture(
                &self.device,
                "multisample",
                size,
                format,
                self.msaa.samples,
                extra,
            )
            .create_view(&Default::default())
        };
        // The water pass reads the solid depth under each water fragment.
        let depth = msaa(DEPTH, gpu::TextureUsages::TEXTURE_BINDING);
        let bed = water::bed(&self.device, &self.water.pipeline, &depth);
        let color = msaa(COLOR, gpu::TextureUsages::empty());
        let output = texture(
            &self.device,
            "capture",
            size,
            COLOR,
            1,
            gpu::TextureUsages::COPY_SRC | gpu::TextureUsages::TEXTURE_BINDING,
        );
        let resolved = output.create_view(&Default::default());
        Target {
            color,
            depth,
            bed,
            resolved,
            output,
        }
    }

    fn pose_buffer(device: &gpu::Device, bytes: usize) -> gpu::Buffer {
        device.create_buffer(&gpu::BufferDescriptor {
            label: Some("instance poses"),
            size: bytes as u64,
            usage: gpu::BufferUsages::VERTEX | gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    // Static allocations can change while a streamed camera is still
    // presenting its last complete texture. No draw or upload is implied.
    pub(crate) fn resident_stats(
        &self,
        geometry: &impl Scene,
        target: Option<&Target>,
    ) -> DrawStats {
        // RGBA8 and Depth32 each cost four logical bytes per sample.
        // Count MSAA colour + depth, resolved colour, the sun map and the
        // sky map with its still copy once.
        let pixels = target.map_or(0, |t| {
            u64::from(t.output.width()) * u64::from(t.output.height())
        });
        let attachments = 4
            * (pixels * u64::from(2 * self.msaa.samples + 1)
                + u64::from(self.shadow.texture().width()).pow(2)
                + u64::from(self.sky_map.texture().width()).pow(2)
                + u64::from(self.sky_still.texture().width()).pow(2)
                + u64::from(self.rain_map.texture().width()).pow(2));
        let (scene_vertex_bytes, scene_index_bytes) = geometry.sizes();
        DrawStats {
            last_upload: geometry.last_upload(),
            scene_vertex_bytes,
            scene_index_bytes,
            atlas: self.atlas,
            estimated_renderer_bytes: attachments
                + self.atlas.estimated_resident_bytes
                + scene_vertex_bytes
                + scene_index_bytes
                + self.uniform.size()
                + self.sky_frame.size()
                + self.rain_frame.size()
                + self.lamplight.buffer.size()
                + self.smoke.flues.size()
                + self.template.size()
                + self.cube.size()
                + size_of_val(&*crate::geometry::nature::DIRECTIONS) as u64
                + self
                    .trees
                    .iter()
                    .map(|t| t.vertices.size() + t.indices.size())
                    .sum::<u64>()
                + self.instances.size()
                + self.cart_poses.size(),
            ..DrawStats::default()
        }
    }

    pub fn draw(
        &mut self,
        geometry: &impl Scene,
        camera: Camera,
        target: &Target,
        cutaway: Option<&str>,
        frame: &Frame,
    ) -> DrawStats {
        if (frame.len() * size_of::<Walker>()) as u64 > self.instances.size() {
            let bytes = frame.len().next_power_of_two() * size_of::<Walker>();
            self.instances = Self::pose_buffer(&self.device, bytes);
        }
        let cart_bytes = size_of_val(frame.carts.as_slice());
        if cart_bytes as u64 > self.cart_poses.size() {
            self.cart_poses = Self::pose_buffer(&self.device, cart_bytes.next_power_of_two());
        }
        let mut stats = self.resident_stats(geometry, Some(target));
        if !frame.walkers.is_empty() {
            let bytes = bytemuck::cast_slice(&frame.walkers);
            self.queue.write_buffer(&self.instances, 0, bytes);
            stats.dynamic_upload_bytes += bytes.len() as u64;
            #[cfg(test)]
            submitted_bytes(bytes.len());
        }
        if !frame.carts.is_empty() {
            let bytes = bytemuck::cast_slice(&frame.carts);
            self.queue.write_buffer(&self.cart_poses, 0, bytes);
            stats.dynamic_upload_bytes += bytes.len() as u64;
        }
        // Centre both passes on the same whole atlas repeat. This retains
        // low bits for interpolation and derivatives at the 10 km limit.
        let origin = camera.target.map(|c| (c / 4.).round() * 4.);
        let local = Camera {
            target: std::array::from_fn(|i| camera.target[i] - origin[i]),
            ..camera
        };
        let [view, light] = local.matrices(geometry.height_bounds(), frame.light.direction);
        let pixel = camera.span / target.output.width() as f32;
        // The sky pass draws the same frame from straight above. Off, or
        // too coarse to resolve a pace at wide zooms, it is not encoded and
        // the shader skips its stale map.
        let sky = camera.sky(geometry.height_bounds(), origin, SKY_SIDE);
        let mut drawn = frame.effects;
        let texel = 2. / (sky.x_axis.x * SKY_SIDE as f32);
        let mapped = texel < SKY_FADED_TEXEL;
        let weather = if drawn.on(effects::Effect::Rain) {
            frame.sky
        } else {
            Default::default()
        };
        let damp = weather.rain > 0. || weather.wet > 0.;
        let wind = if drawn.on(effects::Effect::Wind) {
            frame.wind
        } else {
            Default::default()
        };
        if !mapped {
            drawn.set(effects::Effect::Sky, false);
        }
        let grid = lamps::Grid::new(sky, origin);
        let lit = if drawn.on(effects::Effect::Lamps) {
            let lights = geometry.pages().flat_map(|p| &p.lights);
            lamps::burning(lights, frame.lamps, grid, sky, origin)
        } else {
            Vec::new()
        };
        if lit.is_empty() {
            drawn.set(effects::Effect::Lamps, false);
        }
        (stats.lamps, stats.lamp_upload_bytes) =
            (self.lamplight).write(&self.queue, &lit, grid, origin, mapped);
        let mut data = SceneUniform {
            seconds: frame.seconds,
            exposure: frame.exposure,
            effects_off: drawn.off_bits(),
            land: geometry.land(),
            rain: [
                weather.rain,
                weather.wet,
                ((SKY_FADED_TEXEL - texel) / 0.2).clamp(0., 1.),
                0.,
            ],
            wind: [wind.velocity.x, wind.velocity.y, wind.gusts, 0.],
            lean: [
                weather.lean.x,
                weather.lean.y,
                (camera.center().y / 4.).round() * 4.,
                0.,
            ],
            ..SceneUniform::pack([view, light], frame.light, trees::limb_scale(pixel), origin)
        };
        let floor = geometry.height_bounds()[0];
        data.breathe(frame.light, frame.air, local, floor, view);
        // Visibility bounds are still in absolute world space.
        let shift = glam::Mat4::from_translation(glam::Vec3::new(-origin[0], 0., -origin[1]));
        let [view, light] = [view * shift, light * shift];
        // What stands still is mapped still: neither map follows a gust.
        let above = |sky| SceneUniform {
            light: Projection::pack(sky, frame.light.direct, frame.light.direction.z),
            wind: [0.; 4],
            ..data
        };
        let sky_data = above(sky);
        // Everything one drop would pass lies on one line down this map.
        let [x, z, level, _] = data.lean;
        let shear = glam::Mat4::from_cols(
            glam::Vec4::X,
            glam::Vec4::new(x, 1., z, 0.),
            glam::Vec4::Z,
            glam::Vec4::new(-x * level, 0., -z * level, 1.),
        );
        let leaning = sky * shear;
        for (buffer, data) in [(&self.uniform, &data), (&self.sky_frame, &sky_data)] {
            self.queue.write_buffer(buffer, 0, bytemuck::bytes_of(data));
            stats.dynamic_upload_bytes += buffer.size();
            #[cfg(test)]
            submitted_bytes(bytemuck::bytes_of(data).len());
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.passes.collect(&self.device, &mut encoder);
        self.passes.arm(&self.device, &mut encoder);
        // Water is drawn in its own pass after every solid surface, so the
        // solid pass keeps its samples for it and the water pass resolves.
        // Only when some water can be in view; otherwise it is culled anyway.
        // Smoke and rain are drawn in the same pass, in front of all of it.
        let drops = if mapped {
            rain::drops(weather.rain, camera.span)
        } else {
            0
        };
        let puffs = if drawn.on(effects::Effect::Wind) {
            let flues = geometry.pages().flat_map(|p| &p.flues);
            let puffs;
            (puffs, stats.smoke_upload_bytes) =
                (self.smoke).write(&self.queue, flues, cutaway, frame.lamps, view, origin);
            puffs
        } else {
            0
        };
        let water = geometry.pages().any(|p| {
            #[cfg(test)]
            if frame.dry {
                return false;
            }
            #[cfg(test)]
            if geometry.disable_culling() {
                return !p.water_run.is_empty();
            }
            visibility::any_in_view(&p.chunks, &p.water_run, view)
        });
        let wet = water || puffs > 0 || drops > 0;
        let attachments = [Some(gpu::RenderPassColorAttachment {
            view: &target.color,
            depth_slice: None,
            resolve_target: (!wet).then_some(&target.resolved),
            ops: gpu::Operations {
                load: gpu::LoadOp::Clear(gpu::Color::BLACK),
                store: if wet {
                    gpu::StoreOp::Store
                } else {
                    gpu::StoreOp::Discard
                },
            },
        })];
        // Off-camera objects can still cast shadows. Clip against the
        // light's matrix independently, and hide roofs only for the eye.
        let mut submitted = StaticTriangles {
            uploaded: geometry
                .pages()
                .map(|p| match p.kind {
                    buffers::Kind::Indexed { .. } => {
                        p.count / 3
                            + p.blocks.as_ref().map_or(0, |b| {
                                12 * b.count
                                    + b.parts.as_ref().map_or(0, |p| self.parts.uploaded(p))
                            })
                    }
                    buffers::Kind::Trees { fir, .. } => {
                        p.count * self.trees[usize::from(fir)].near / 3
                    }
                })
                .sum(),
            ..Default::default()
        };
        let room_sun = frame.light.direction;
        #[cfg(test)]
        let room_sun = if frame.stale_room_sun {
            camera::SUN
        } else {
            room_sun
        };
        // Unlike shadows the sky runs at night, when it is the only light.
        // Lamplight is shadowed by the same heights, and rain stopped by them.
        let sky_on = drawn.on(effects::Effect::Sky) || mapped && (damp || !lit.is_empty());
        let key = sky_on.then(|| SkyKey::new(sky, origin, data.limb_scale, geometry));
        #[cfg(test)]
        if self.uncached_sky {
            self.sky_key = None;
        }
        let still = key.is_some() && key != self.sky_key;
        if still {
            self.sky_key = key;
        }
        let mut totals = stats;
        let rain_key =
            (mapped && damp).then(|| SkyKey::new(leaning, origin, data.limb_scale, geometry));
        let rains = rain_key.is_some() && rain_key != self.rain_key;
        if rains {
            self.rain_key = rain_key;
            let data = above(leaning);
            self.queue
                .write_buffer(&self.rain_frame, 0, bytemuck::bytes_of(&data));
            totals.dynamic_upload_bytes += self.rain_frame.size();
        }
        let [
            mut still_triangles,
            mut rain_triangles,
            mut moving_triangles,
        ] = [0; 3];
        for (role, batches, depth_view, colors, matrix, sight, skip, total) in [
            (
                ScenePass::Shadow,
                &self.sun,
                &self.shadow,
                &[][..],
                frame
                    .shadow_direction()
                    .filter(|_| drawn.on(effects::Effect::Shadows))
                    .map(|_| light),
                visibility::View::Sun(room_sun),
                // Same physical pages as the eye: a missing roof is already
                // absent. A cutaway must never remove a caster.
                None,
                &mut submitted.shadow,
            ),
            (
                ScenePass::SkyStill,
                &self.sky,
                &self.sky_still,
                &[][..],
                still.then_some(sky * shift),
                // Rooms open to the zenith. As for the sun, a cutaway is a
                // view of the room under its roof: it never changes the
                // light, inside or next door.
                visibility::View::Sun(glam::Vec3::Y),
                None,
                &mut still_triangles,
            ),
            (
                ScenePass::RainStill,
                &self.leaning,
                &self.rain_map,
                &[][..],
                rains.then_some(leaning * shift),
                visibility::View::Sun(glam::Vec3::new(-x, 1., -z).normalize()),
                None,
                &mut rain_triangles,
            ),
            (
                ScenePass::SkyMovers,
                &self.sky,
                &self.sky_map,
                &[][..],
                sky_on.then_some(sky * shift),
                visibility::View::Sun(glam::Vec3::Y),
                None,
                &mut moving_triangles,
            ),
            (
                ScenePass::Camera,
                &self.color,
                &target.depth,
                &attachments[..],
                Some(view),
                visibility::View::Eye(camera.direction()),
                cutaway,
                &mut submitted.camera,
            ),
        ] {
            #[cfg(test)]
            let mut scratch = Vec::new();
            #[cfg(test)]
            let draws = match role {
                ScenePass::SkyStill | ScenePass::RainStill | ScenePass::SkyMovers => &mut scratch,
                _ => &mut self.tree_draws[usize::from(colors.is_empty())],
            };
            #[cfg(test)]
            draws.clear();
            // A pass that is off is never encoded.
            let Some(matrix) = matrix else {
                continue;
            };
            let content = role.content();
            // Movers go over a copy of the still map, so it stays reusable.
            let load = if let ScenePass::SkyMovers = role {
                let size = self.sky_map.texture().size();
                encoder.copy_texture_to_texture(
                    self.sky_still.texture().as_image_copy(),
                    self.sky_map.texture().as_image_copy(),
                    size,
                );
                gpu::LoadOp::Load
            } else {
                gpu::LoadOp::Clear(1.)
            };
            let mut stats = DrawStats::default();
            let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
                label: Some(role.name()),
                color_attachments: colors,
                depth_stencil_attachment: Some(gpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    stencil_ops: None,
                    depth_ops: Some(gpu::Operations {
                        load,
                        store: gpu::StoreOp::Store,
                    }),
                }),
                timestamp_writes: self.passes.writes(role),
                ..Default::default()
            });
            stats.passes += 1;
            if content.still() {
                batches.scene.bind(&mut pass, &mut stats);
            }
            for page in geometry.pages().filter(|_| content.still()) {
                let buffers::Kind::Indexed {
                    buildings,
                    first_moving,
                    indices,
                    roofs,
                } = &page.kind
                else {
                    continue;
                };
                let hidden = skip.and_then(|id| roofs.get(id));
                let chunks = page.chunks.as_slice();
                #[cfg(test)]
                let (chunks, buildings) = if geometry.disable_culling() {
                    (&[][..], &visibility::Buildings::default())
                } else {
                    (chunks, buildings)
                };
                let mut bound = false;
                let mut draw = |range: std::ops::Range<u32>| {
                    if !bound {
                        pass.set_vertex_buffer(0, page.vertices.slice(..));
                        pass.set_index_buffer(indices.slice(..), gpu::IndexFormat::Uint32);
                        bound = true;
                    }
                    *total += range.len() as u32 / 3;
                    stats.record(range.len(), 1);
                    // Single-instance pages use first_instance to tell the
                    // vertex shader where locally mapped quad corners begin.
                    let first = *first_moving;
                    pass.draw_indexed(range, 0, first..first + 1);
                };
                // Water is each page's last run, drawn over the solid scene in
                // its own pass. It hides neither sun nor sky from its bed:
                // only the eye sees it absorb.
                let water = &page.water_run;
                let [solid, _, _] = visibility::around(chunks, water);
                buildings.ranges(solid, water.start, matrix, hidden, &sight, &mut draw);
            }
            let mut cube_bound = false;
            let still_pages = geometry.pages().filter(|_| content.still());
            for blocks in still_pages.filter_map(|p| p.blocks.as_deref()) {
                let hidden = skip.and_then(|id| blocks.roofs.get(id));
                let chunks = blocks.chunks.as_slice();
                #[cfg(test)]
                let chunks = if geometry.disable_culling() {
                    &[][..]
                } else {
                    chunks
                };
                visibility::ranges(chunks, blocks.count, matrix, hidden, 36, |range| {
                    if !cube_bound {
                        batches.blocks.bind(&mut pass, &mut stats);
                        pass.set_index_buffer(self.cube.slice(..), gpu::IndexFormat::Uint32);
                        cube_bound = true;
                    }
                    pass.set_vertex_buffer(0, blocks.poses.slice(..));
                    *total += 12 * range.len() as u32;
                    stats.record(36, range.len() as u32);
                    pass.draw_indexed(0..36, 0, range);
                });
            }
            let mut parts_bound = false;
            for blocks in geometry.pages().filter_map(|p| p.blocks.as_deref()) {
                let Some(parts) = &blocks.parts else {
                    continue;
                };
                if content == Content::Moving && parts.moving.is_empty() {
                    continue;
                }
                if !parts_bound {
                    batches.parts.bind(&mut pass, &mut stats);
                    pass.set_vertex_buffer(1, self.parts.vertices.slice(..));
                    pass.set_index_buffer(self.parts.indices.slice(..), gpu::IndexFormat::Uint32);
                    parts_bound = true;
                }
                pass.set_vertex_buffer(0, parts.instances.slice(..));
                let hidden = skip
                    .and_then(|id| parts.roofs.get(id))
                    .map_or(&[][..], Vec::as_slice);
                #[cfg(test)]
                let cull = (!geometry.disable_culling()).then_some(matrix);
                #[cfg(not(test))]
                let cull = Some(matrix);
                self.parts.draws(
                    parts,
                    cull,
                    hidden,
                    content,
                    |mesh, instances, triangles| {
                        *total += triangles;
                        stats.record(mesh.len(), instances.len() as u32);
                        pass.draw_indexed(mesh, 0, instances);
                    },
                );
            }
            let mut active = None;
            // As far as the strongest gust bends a crown (`sway` in
            // settlement.wgsl).
            let bend = 0.15 * wind.velocity.length() * (1. + wind.gusts);
            for page in geometry.pages().filter(|_| content.still()) {
                let buffers::Kind::Trees { fir, max_radius } = page.kind else {
                    continue;
                };
                let template = &self.trees[usize::from(fir)];
                let chunks = page.chunks.as_slice();
                #[cfg(test)]
                let chunks = if geometry.disable_culling() {
                    &[]
                } else {
                    chunks
                };
                let detail = trees::Detail::for_page(fir, max_radius, data.limb_scale);
                let range = template.range(detail);
                visibility::ranges(
                    chunks,
                    page.count,
                    visibility::widened(matrix, bend),
                    None,
                    template.near,
                    |instances| {
                        if active.is_none() {
                            batches.trees.bind(&mut pass, &mut stats);
                        }
                        if active != Some(fir) {
                            active = Some(fir);
                            pass.set_vertex_buffer(0, template.vertices.slice(..));
                            pass.set_index_buffer(
                                template.indices.slice(..),
                                gpu::IndexFormat::Uint16,
                            );
                        }
                        pass.set_vertex_buffer(1, page.vertices.slice(..));
                        let count = instances.len() as u32;
                        *total += range.len() as u32 / 3 * count;
                        stats.record(range.len(), count);
                        #[cfg(test)]
                        draws.push(trees::Submission {
                            page: page.vertices.clone(),
                            fir,
                            indices: range.clone(),
                            instances: instances.clone(),
                        });
                        pass.draw_indexed(range.clone(), 0, instances);
                    },
                );
            }
            if content.moving() && !frame.walkers.is_empty() {
                batches.walkers.bind(&mut pass, &mut stats);
                pass.set_vertex_buffer(0, self.template.slice(..));
                let (stride, runs) = (size_of::<Walker>(), &self.bodies);
                let drawn = draw_runs(
                    &mut pass,
                    &mut stats,
                    &self.instances,
                    stride,
                    runs,
                    &frame.counts,
                );
                debug_assert_eq!(drawn, frame.len());
            }
            if content.moving() && !frame.carts.is_empty() {
                batches.rigid.bind(&mut pass, &mut stats);
                pass.set_vertex_buffer(0, self.template.slice(..));
                let (stride, runs) = (size_of::<Rigid>(), &self.carts);
                let poses = &self.cart_poses;
                draw_runs(
                    &mut pass,
                    &mut stats,
                    poses,
                    stride,
                    runs,
                    &frame.cart_counts,
                );
            }
            drop(pass);
            totals.add(
                stats,
                !matches!(role, ScenePass::Shadow | ScenePass::Camera),
            );
        }
        let mut stats = totals;
        if wet {
            let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
                label: Some(ScenePass::Water.name()),
                color_attachments: &[Some(gpu::RenderPassColorAttachment {
                    view: &target.color,
                    depth_slice: None,
                    resolve_target: Some(&target.resolved),
                    ops: gpu::Operations {
                        load: gpu::LoadOp::Load,
                        store: gpu::StoreOp::Discard,
                    },
                })],
                // Read-only: the water pass also samples it.
                depth_stencil_attachment: Some(gpu::RenderPassDepthStencilAttachment {
                    view: &target.depth,
                    stencil_ops: None,
                    depth_ops: None,
                }),
                timestamp_writes: self.passes.writes(ScenePass::Water),
                ..Default::default()
            });
            stats.passes += 1;
            if water {
                // Water is lit by the same code as every solid surface, then
                // blended over the bed by how much water each view ray crosses.
                self.water.bind(&mut pass, &mut stats);
                pass.set_bind_group(1, &target.bed, &[]);
                stats.bind_group_sets += 1;
                for page in geometry.pages() {
                    let buffers::Kind::Indexed {
                        first_moving,
                        indices,
                        ..
                    } = &page.kind
                    else {
                        continue;
                    };
                    let water = page.water_run.clone();
                    let [_, chunks, _] = visibility::around(&page.chunks, &water);
                    #[cfg(test)]
                    let chunks = if geometry.disable_culling() {
                        &[][..]
                    } else {
                        chunks
                    };
                    let mut bound = false;
                    visibility::runs(chunks, water, view, 1, |range| {
                        if !bound {
                            pass.set_vertex_buffer(0, page.vertices.slice(..));
                            pass.set_index_buffer(indices.slice(..), gpu::IndexFormat::Uint32);
                            bound = true;
                        }
                        submitted.camera += range.len() as u32 / 3;
                        stats.record(range.len(), 1);
                        let first = *first_moving;
                        pass.draw_indexed(range, 0, first..first + 1);
                    });
                }
            }
            if puffs > 0 {
                self.smoke.bind(&mut pass, &mut stats);
                stats.record(6, puffs);
                pass.draw(0..6, 0..puffs);
            }
            if drops > 0 {
                self.rain.bind(&mut pass, &mut stats);
                stats.record(6, drops);
                pass.draw(0..6, 0..drops);
            }
        }
        stats.last_static = submitted;
        self.queue.submit([encoder.finish()]);
        stats
    }

    pub fn capture(
        &mut self,
        world: &World,
        camera: Camera,
        cutaway: Option<String>,
        frame: &Frame,
    ) -> Result<Capture, String> {
        let geometry = self.upload(world, None)?;
        self.capture_scene(&geometry, camera, cutaway, frame)
    }

    pub(crate) fn capture_scene(
        &mut self,
        geometry: &impl Scene,
        camera: Camera,
        cutaway: Option<String>,
        frame: &Frame,
    ) -> Result<Capture, String> {
        let target = self.target(camera.size);
        // A capture reports what it takes to draw it, whatever came before.
        self.lamplight.forget();
        self.smoke.forget();
        let stats = self.draw(geometry, camera, &target, cutaway.as_deref(), frame);
        Ok(Capture {
            camera,
            cutaway,
            backend: self.backend.clone(),
            stats,
            png_base64: self.png_base64(&target.output)?,
        })
    }

    pub(crate) fn png_base64(&self, output: &gpu::Texture) -> Result<String, String> {
        let rgba = self.readback(output)?;
        Ok(STANDARD.encode(Self::encode_png([output.width(), output.height()], &rgba)?))
    }

    fn encode_png([width, height]: [u32; 2], rgba: &[u8]) -> Result<Vec<u8>, String> {
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
            let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
            writer.write_image_data(rgba).map_err(|e| e.to_string())?;
            writer.finish().map_err(|e| e.to_string())?;
        }
        Ok(png)
    }

    pub(crate) fn readback(&self, output: &gpu::Texture) -> Result<Vec<u8>, String> {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let width_bytes = output.width() * 4;
        let stride = width_bytes.next_multiple_of(gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&gpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(stride) * u64::from(output.height()),
            usage: gpu::BufferUsages::COPY_DST | gpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            output.as_image_copy(),
            gpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: gpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            output.size(),
        );
        let index = self.queue.submit([encoder.finish()]);
        let (tx, rx) = mpsc::channel();
        buffer
            .slice(..)
            .map_async(gpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        self.device
            .poll(gpu::PollType::Wait {
                submission_index: Some(index),
                timeout: Some(WAIT),
            })
            .map_err(|e| format!("capture poll failed: {e}"))?;
        rx.recv_timeout(WAIT)
            .map_err(|e| format!("capture callback failed: {e}"))?
            .map_err(|e| format!("capture mapping failed: {e}"))?;
        let mapped = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| e.to_string())?;
        let mut rgba = Vec::with_capacity((width_bytes * output.height()) as usize);
        for row in mapped.chunks_exact(stride as usize) {
            rgba.extend_from_slice(&row[..width_bytes as usize]);
        }
        Ok(rgba)
    }
}

#[test]
fn validate_shader_without_an_adapter() {
    use gpu::naga::{
        front::wgsl,
        valid::{Capabilities, ValidationFlags, Validator},
    };
    for source in [
        include_str!("settlement.wgsl"),
        &rain::shader(),
        &smoke::shader(),
        &water::shader(4),
        &water::shader(multisample::PREFERRED),
    ] {
        let module =
            wgsl::parse_str(source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
        Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap();
    }
}
