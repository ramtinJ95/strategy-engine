//! Encoding one image: the depth-only passes (sun, sky, rain), the camera
//! pass, then water, smoke and rain over it, and what each of them drew.

use super::{
    AtlasStats, Camera, Frame, LampStats, Renderer, SKY_FADED_TEXEL, SKY_SIDE, ScenePass,
    StaticUpload, Target, buffers,
    context::{Batch, Pass},
    effects::{Effect, Effects},
    frame::{Projection, SceneUniform},
    lamps,
    mesh::{self, Rigid, Walker},
    rain, trees, visibility,
};
use crate::environment::{Sky, Wind};
use buffers::Scene;
use glam::{Mat4, Vec3};
use serde::Serialize;
use std::ops::Range;
use wgpu as gpu;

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
    pub(super) fn record(&mut self, elements: usize, count: u32) {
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
pub(super) enum Content {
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
#[derive(Default)]
pub(super) struct SkyKey {
    valid: bool,
    generation: u64,
    square: [u32; 16],
    origin: [u32; 2],
    limb_scale: u32,
    pages: Vec<u64>,
}

impl SkyKey {
    #[cfg(test)]
    pub(super) fn clear(&mut self) {
        self.valid = false;
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    /// Update the key in-place without allocating on cache hits. Returns true if changed.
    fn update(
        &mut self,
        square: Mat4,
        origin: [f32; 2],
        limb_scale: f32,
        scene: &impl Scene,
    ) -> bool {
        let square = square.to_cols_array().map(f32::to_bits);
        let origin = origin.map(f32::to_bits);
        let limb_scale = limb_scale.to_bits();
        if self.valid
            && self.square == square
            && self.origin == origin
            && self.limb_scale == limb_scale
            && self
                .pages
                .iter()
                .copied()
                .eq(scene.pages().map(|p| p.serial))
        {
            return false;
        }
        self.valid = true;
        self.generation = self.generation.wrapping_add(1);
        self.square = square;
        self.origin = origin;
        self.limb_scale = limb_scale;
        self.pages.clear();
        self.pages.extend(scene.pages().map(|p| p.serial));
        true
    }
}

/// Everything the moving-objects layer of `sky_map` depends on; when unchanged
/// after `sky_still` stayed cached, skip both the texture copy and the pass.
#[derive(Default)]
pub(super) struct SkyMoversKey {
    valid: bool,
    sky_gen: u64,
    walkers: Vec<Walker>,
    counts: Vec<usize>,
    carts: Vec<Rigid>,
    cart_counts: Vec<usize>,
    has_rotors: bool,
    seconds: u32,
    #[cfg(test)]
    template: Option<gpu::Buffer>,
}

impl SkyMoversKey {
    pub(super) fn clear(&mut self) {
        self.valid = false;
    }

    fn update(
        &mut self,
        sky_gen: u64,
        frame: &Frame,
        has_rotors: bool,
        seconds: f32,
        #[cfg(test)] template: &gpu::Buffer,
    ) -> bool {
        let seconds = seconds.to_bits();
        let same = self.valid
            && self.sky_gen == sky_gen
            && self.has_rotors == has_rotors
            && (!has_rotors || self.seconds == seconds)
            && self.walkers == frame.walkers
            && self.counts == frame.counts
            && self.carts == frame.carts
            && self.cart_counts == frame.cart_counts;
        #[cfg(test)]
        let same = same && self.template.as_ref() == Some(template);
        if same {
            return false;
        }
        self.valid = true;
        self.sky_gen = sky_gen;
        self.has_rotors = has_rotors;
        self.seconds = seconds;
        self.walkers.clear();
        self.walkers.extend_from_slice(&frame.walkers);
        self.counts.clear();
        self.counts.extend_from_slice(&frame.counts);
        self.carts.clear();
        self.carts.extend_from_slice(&frame.carts);
        self.cart_counts.clear();
        self.cart_counts.extend_from_slice(&frame.cart_counts);
        #[cfg(test)]
        {
            self.template = Some(template.clone());
        }
        true
    }
}

/// Cached count of uploaded static triangles, keyed by resident page serials.
#[derive(Default)]
pub(super) struct UploadedTrianglesCache {
    valid: bool,
    pages: Vec<u64>,
    #[cfg(test)]
    tree_near: [u32; 2],
    total: u32,
}

impl UploadedTrianglesCache {
    fn get(
        &mut self,
        geometry: &impl Scene,
        parts: &SharedParts,
        trees: &[trees::Template; 2],
    ) -> u32 {
        #[cfg(test)]
        let tree_near = [trees[0].near, trees[1].near];
        let hit = self.valid
            && self
                .pages
                .iter()
                .copied()
                .eq(geometry.pages().map(|p| p.serial));
        #[cfg(test)]
        let hit = hit && self.tree_near == tree_near;
        if hit {
            return self.total;
        }
        self.valid = true;
        self.pages.clear();
        let mut total = 0u32;
        for p in geometry.pages() {
            self.pages.push(p.serial);
            total += match p.kind {
                buffers::Kind::Indexed { .. } => {
                    p.count / 3
                        + p.blocks.as_ref().map_or(0, |b| {
                            12 * b.count + b.parts.as_ref().map_or(0, |p| parts.uploaded(p))
                        })
                }
                buffers::Kind::Trees { fir, .. } => p.count * trees[usize::from(fir)].near / 3,
            };
        }
        #[cfg(test)]
        {
            self.tree_near = tree_near;
        }
        self.total = total;
        total
    }
}

/// Everything the sun shadow map depends on; when unchanged (e.g. flowing water
/// or cutaway toggles with no wind/rotors moving), skip re-rendering the shadow pass.
#[derive(Default)]
pub(super) struct ShadowKey {
    valid: bool,
    light: [u32; 16],
    origin: [u32; 2],
    limb_scale: u32,
    pages: Vec<u64>,
    walkers: Vec<Walker>,
    counts: Vec<usize>,
    carts: Vec<Rigid>,
    cart_counts: Vec<usize>,
    animated: bool,
    seconds: u32,
    wind: [u32; 4],
    static_triangles: u32,
    #[cfg(test)]
    disable_culling: bool,
    #[cfg(test)]
    tree_state: Option<[(u32, u32, gpu::Buffer); 2]>,
    #[cfg(test)]
    template: Option<gpu::Buffer>,
}

impl ShadowKey {
    pub(super) fn clear(&mut self) {
        self.valid = false;
    }

    #[allow(clippy::too_many_arguments)]
    fn update(
        &mut self,
        light: Mat4,
        origin: [f32; 2],
        limb_scale: f32,
        scene: &impl Scene,
        frame: &Frame,
        animated: bool,
        seconds: f32,
        wind: [f32; 4],
        #[cfg(test)] trees: &[trees::Template; 2],
        #[cfg(test)] template: &gpu::Buffer,
    ) -> bool {
        let light = light.to_cols_array().map(f32::to_bits);
        let origin = origin.map(f32::to_bits);
        let limb_scale = limb_scale.to_bits();
        let seconds = seconds.to_bits();
        let wind = wind.map(f32::to_bits);
        #[cfg(test)]
        let disable_culling = scene.disable_culling();
        let same = self.valid
            && self.light == light
            && self.origin == origin
            && self.limb_scale == limb_scale
            && self.animated == animated
            && (!animated || (self.seconds == seconds && self.wind == wind))
            && self.walkers == frame.walkers
            && self.counts == frame.counts
            && self.carts == frame.carts
            && self.cart_counts == frame.cart_counts
            && self
                .pages
                .iter()
                .copied()
                .eq(scene.pages().map(|p| p.serial));
        #[cfg(test)]
        let same = same
            && self.disable_culling == disable_culling
            && self.template.as_ref() == Some(template)
            && self.tree_state.as_ref().is_some_and(|prev| {
                prev.iter()
                    .zip(trees)
                    .all(|((n, c, buf), t)| *n == t.near && *c == t.coarse && *buf == t.indices)
            });
        if same {
            return false;
        }
        self.valid = true;
        self.light = light;
        self.origin = origin;
        self.limb_scale = limb_scale;
        self.animated = animated;
        self.seconds = seconds;
        self.wind = wind;
        self.pages.clear();
        self.pages.extend(scene.pages().map(|p| p.serial));
        self.walkers.clear();
        self.walkers.extend_from_slice(&frame.walkers);
        self.counts.clear();
        self.counts.extend_from_slice(&frame.counts);
        self.carts.clear();
        self.carts.extend_from_slice(&frame.carts);
        self.cart_counts.clear();
        self.cart_counts.extend_from_slice(&frame.cart_counts);
        #[cfg(test)]
        {
            self.disable_culling = disable_culling;
            self.tree_state = Some(
                trees
                    .each_ref()
                    .map(|t| (t.near, t.coarse, t.indices.clone())),
            );
            self.template = Some(template.clone());
        }
        true
    }
}

/// Every kit part's mesh, uploaded once and drawn by each placement.
#[derive(Clone)]
pub(super) struct SharedParts {
    pub(super) vertices: gpu::Buffer,
    pub(super) indices: gpu::Buffer,
    ranges: Vec<Range<u32>>,
}

impl SharedParts {
    pub(super) fn new(device: &gpu::Device) -> Self {
        use gpu::util::DeviceExt;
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

    pub(super) fn uploaded(&self, parts: &buffers::PartBatch) -> u32 {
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
    pub(super) fn draws(
        &self,
        parts: &buffers::PartBatch,
        cull: Option<visibility::Frustum>,
        hidden: &[u32],
        content: Content,
        mut emit: impl FnMut(Range<u32>, Range<u32>, u32),
    ) {
        // Only the sky passes split still from moving, and they hide no roof.
        debug_assert!(content == Content::All || hidden.is_empty());
        let cull = if let (Some(frustum), Some(bounds)) = (cull, parts.bounds)
            && content != Content::Moving
        {
            if frustum.outside_bounds(bounds) {
                return;
            }
            if frustum.inside_bounds(bounds) {
                None
            } else {
                Some(frustum)
            }
        } else {
            cull
        };
        let hidden = match content {
            Content::Still => parts.moving.as_slice(),
            Content::All | Content::Moving => hidden,
        };
        for (part, run) in &parts.parts {
            let chunks = &parts.chunks[run.clone()];
            let span = chunks[0].range().start..chunks[chunks.len() - 1].range().end;
            let mesh = self.ranges[usize::from(part.0)].clone();
            let triangles = self.triangles(*part);
            let mut emit = |instances: Range<u32>| {
                let count = triangles * instances.len() as u32;
                emit(mesh.clone(), instances, count);
            };
            if content == Content::Moving {
                // Few and swept by their rotors: drawn whole, never culled.
                runs_within(&parts.moving, span).for_each(&mut emit);
                continue;
            }
            let mut draw = |range| shown(range, hidden).for_each(&mut emit);
            match cull {
                Some(frustum) => visibility::runs(chunks, span, frustum, mesh.len() as u32, draw),
                None => draw(span),
            }
        }
    }
}

/// The contiguous runs of sorted instance indices inside a range.
fn runs_within(indices: &[u32], range: Range<u32>) -> impl Iterator<Item = Range<u32>> {
    let start = indices.partition_point(|&i| i < range.start);
    let end = indices.partition_point(|&i| i < range.end);
    indices[start..end]
        .chunk_by(|a, b| *b == a + 1)
        .map(|run| run[0]..run[run.len() - 1] + 1)
}

/// Split an instance range around sorted hidden instances.
pub(super) fn shown(range: Range<u32>, hidden: &[u32]) -> impl Iterator<Item = Range<u32>> {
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

// Instances of each run sit together, so each run is one draw.
fn draw_runs(
    pass: &mut gpu::RenderPass<'_>,
    stats: &mut DrawStats,
    instances: &gpu::Buffer,
    runs: &[Range<u32>],
    counts: &[usize],
) -> usize {
    pass.set_vertex_buffer(1, instances.slice(..));
    let mut first = 0;
    for (vertices, &count) in runs.iter().zip(counts) {
        if count > 0 {
            stats.record(vertices.len(), count as u32);
            pass.draw(vertices.clone(), first as u32..(first + count) as u32);
            first += count;
        }
    }
    first
}

/// What one image shows, worked out before any pass is encoded.
struct Plan {
    /// The whole atlas repeat that every pass is centred on. This retains
    /// low bits for interpolation and derivatives at the 10 km limit.
    origin: [f32; 2],
    /// The camera about `origin`.
    local: Camera,
    /// Eye and sun about `origin`, which the frame uploads.
    matrices: [Mat4; 2],
    /// From `origin` back to the world, where visibility bounds are.
    shift: Mat4,
    /// The sky pass's square, straight down over the camera target.
    sky: Mat4,
    /// Its texel in metres, and whether that resolves a pace at all.
    texel: f32,
    mapped: bool,
    /// The effects drawn: the frame's, less those with nothing to show.
    drawn: Effects,
    weather: Sky,
    wind: Wind,
}

impl Plan {
    fn new(camera: Camera, geometry: &impl Scene, frame: &Frame) -> Self {
        let origin = camera.target.map(|c| (c / 4.).round() * 4.);
        let local = Camera {
            target: std::array::from_fn(|i| camera.target[i] - origin[i]),
            ..camera
        };
        let matrices = local.matrices(geometry.height_bounds(), frame.light.direction);
        let shift = Mat4::from_translation(Vec3::new(-origin[0], 0., -origin[1]));
        // Off, or too coarse to resolve a pace at wide zooms, the sky pass
        // is not encoded and the shader skips its stale map.
        let sky = camera.sky(geometry.height_bounds(), origin, SKY_SIDE);
        let texel = 2. / (sky.x_axis.x * SKY_SIDE as f32);
        let mapped = texel < SKY_FADED_TEXEL;
        let mut drawn = frame.effects;
        let weather = if drawn.on(Effect::Rain) {
            frame.sky
        } else {
            Default::default()
        };
        let wind = if drawn.on(Effect::Wind) {
            frame.wind
        } else {
            Default::default()
        };
        if !mapped {
            drawn.set(Effect::Sky, false);
        }
        Self {
            origin,
            local,
            matrices,
            shift,
            sky,
            texel,
            mapped,
            drawn,
            weather,
            wind,
        }
    }

    /// Eye and sun in the world, for culling.
    fn world(&self) -> [Mat4; 2] {
        self.matrices.map(|m| m * self.shift)
    }

    fn damp(&self) -> bool {
        self.weather.rain > 0. || self.weather.wet > 0.
    }

    /// The frame uniform of the eye and the sun.
    fn uniform(
        &self,
        camera: Camera,
        geometry: &impl Scene,
        frame: &Frame,
        target: &Target,
    ) -> SceneUniform {
        let pixel = camera.span / target.output.width() as f32;
        let (weather, wind) = (self.weather, self.wind);
        let mut data = SceneUniform {
            seconds: frame.seconds,
            exposure: frame.exposure,
            effects_off: self.drawn.off_bits(),
            land: geometry.land(),
            rain: [
                weather.rain,
                weather.wet,
                ((SKY_FADED_TEXEL - self.texel) / 0.2).clamp(0., 1.),
                0.,
            ],
            wind: [
                wind.velocity.x,
                wind.velocity.y,
                wind.gusts,
                wind.velocity.y.atan2(wind.velocity.x) / std::f32::consts::FRAC_PI_4,
            ],
            lean: [
                weather.lean.x,
                weather.lean.y,
                (camera.center().y / 4.).round() * 4.,
                0.,
            ],
            ..SceneUniform::pack(
                self.matrices,
                frame.light,
                trees::limb_scale(pixel),
                self.origin,
            )
        };
        let floor = geometry.height_bounds()[0];
        data.breathe(frame.light, frame.air, self.local, floor, self.matrices[0]);
        data
    }

    /// The sky pass's square sheared down the leaning rain: everything one
    /// drop would pass lies on one line down this map.
    fn leaning(&self, data: &SceneUniform) -> Mat4 {
        let [x, z, level, _] = data.lean;
        let shear = Mat4::from_cols(
            glam::Vec4::X,
            glam::Vec4::new(x, 1., z, 0.),
            glam::Vec4::Z,
            glam::Vec4::new(-x * level, 0., -z * level, 1.),
        );
        self.sky * shear
    }
}

/// The frame of a depth map seen from straight above. What stands still is
/// mapped still: neither map follows a gust.
fn above(data: &SceneUniform, square: Mat4, frame: &Frame) -> SceneUniform {
    SceneUniform {
        light: Projection::pack(square, frame.light.direct, frame.light.direction.z),
        wind: [0.; 4],
        ..*data
    }
}

/// The renderer's meshes and pose buffers that every pass draws from.
struct Stock<'r> {
    parts: &'r SharedParts,
    trees: &'r [trees::Template; 2],
    cube: &'r gpu::Buffer,
    template: &'r gpu::Buffer,
    bodies: &'r [Range<u32>],
    carts: &'r [Range<u32>],
    instances: &'r gpu::Buffer,
    cart_poses: &'r gpu::Buffer,
}

/// One depth or camera pass of a draw.
struct ScenePlan<'a> {
    role: ScenePass,
    batches: &'a Pass,
    depth: &'a gpu::TextureView,
    load: gpu::LoadOp<f32>,
    store: gpu::StoreOp,
    colors: &'a [Option<gpu::RenderPassColorAttachment<'a>>],
    /// What the pass culls by.
    matrix: Mat4,
    frustum: visibility::Frustum,
    sight: visibility::View,
    /// The site whose roof is off, for the eye alone. A cutaway must never
    /// remove a caster.
    skip: Option<&'a str>,
    /// As far as the strongest gust bends a crown (`sway` in settlement.wgsl).
    bend: f32,
    limb_scale: f32,
    #[cfg(test)]
    draws: &'a mut Vec<trees::Submission>,
}

impl Renderer {
    pub fn draw(
        &mut self,
        geometry: &impl Scene,
        camera: Camera,
        target: &Target,
        cutaway: Option<&str>,
        frame: &Frame,
    ) -> DrawStats {
        let movers = self.upload_movers(frame);
        let mut stats = self.resident_stats(geometry, Some(target));
        stats.dynamic_upload_bytes += movers;
        let mut plan = Plan::new(camera, geometry, frame);
        let grid = lamps::Grid::new(plan.sky, plan.origin);
        (stats.lamps, stats.lamp_upload_bytes) = self.lamplight.update(
            &self.queue,
            geometry,
            plan.drawn.on(Effect::Lamps),
            frame.lamps,
            grid,
            plan.sky,
            plan.origin,
            plan.mapped,
        );
        if stats.lamps.burning == 0 {
            plan.drawn.set(Effect::Lamps, false);
        }
        let data = plan.uniform(camera, geometry, frame, target);
        let [view, light] = plan.world();
        let view_frustum = visibility::Frustum::new(view);
        let leaning = plan.leaning(&data);
        let sky_data = above(&data, plan.sky, frame);
        for (buffer, data) in [(&self.uniform, &data), (&self.sky_frame, &sky_data)] {
            self.queue.write_buffer(buffer, 0, bytemuck::bytes_of(data));
            stats.dynamic_upload_bytes += buffer.size();
            #[cfg(test)]
            super::submitted_bytes(bytemuck::bytes_of(data).len());
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.passes.collect(&self.device, &mut encoder);
        self.passes.arm(&self.device, &mut encoder);
        // Water is drawn in its own pass after every solid surface, so the
        // solid pass keeps its samples for it and the water pass resolves.
        // Only when some water can be in view; otherwise it is culled anyway.
        // Smoke and rain are drawn in the same pass, in front of all of it.
        let drops = if plan.mapped {
            rain::drops(plan.weather.rain, camera.span)
        } else {
            0
        };
        let puffs = if plan.drawn.on(Effect::Wind) {
            let puffs;
            (puffs, stats.smoke_upload_bytes) = (self.flues).write(
                &self.queue,
                geometry,
                cutaway,
                frame.lamps,
                view,
                plan.origin,
            );
            puffs
        } else {
            0
        };
        let water = geometry.pages().any(|p| {
            #[cfg(test)]
            if geometry.disable_culling() {
                return !p.water_run.is_empty();
            }
            visibility::any_in_view(&p.chunks, &p.water_run, p.water_bounds, view_frustum)
        });
        let over = water || puffs > 0 || drops > 0;
        let attachments = [Some(gpu::RenderPassColorAttachment {
            view: &target.color,
            depth_slice: None,
            resolve_target: (!over).then_some(&target.resolved),
            ops: gpu::Operations {
                load: gpu::LoadOp::Clear(gpu::Color::BLACK),
                store: if over {
                    gpu::StoreOp::Store
                } else {
                    gpu::StoreOp::Discard
                },
            },
        })];
        let mut submitted = StaticTriangles {
            uploaded: self
                .uploaded_triangles
                .get(geometry, &self.parts, &self.trees),
            ..Default::default()
        };
        let room_sun = frame.light.direction;
        // Unlike shadows the sky runs at night, when it is the only light.
        // Lamplight is shadowed by the same heights, and rain stopped by them.
        let sky_on =
            plan.drawn.on(Effect::Sky) || plan.mapped && (plan.damp() || stats.lamps.burning > 0);
        #[cfg(test)]
        if self.uncached_sky {
            self.sky_key.clear();
        }
        #[cfg(test)]
        let no_cull = geometry.disable_culling();
        #[cfg(not(test))]
        let no_cull = false;
        let still = sky_on
            && self
                .sky_key
                .update(plan.sky, plan.origin, data.limb_scale, geometry);
        let sky_world = plan.sky * plan.shift;
        let sky_frustum = sky_on.then(|| visibility::Frustum::new(sky_world));
        let sky_movers_redraw = if let Some(frustum) = sky_frustum {
            let has_rotors = geometry.pages().any(|p| {
                p.blocks
                    .as_ref()
                    .and_then(|b| b.parts.as_ref())
                    .is_some_and(|parts| {
                        !parts.moving.is_empty()
                            && (no_cull || parts.bounds.is_none_or(|b| !frustum.outside_bounds(b)))
                    })
            });
            self.sky_movers_key.update(
                self.sky_key.generation(),
                frame,
                has_rotors,
                data.seconds,
                #[cfg(test)]
                &self.template,
            )
        } else {
            self.sky_movers_key.clear();
            false
        };
        let rains = plan.mapped
            && plan.damp()
            && self
                .rain_key
                .update(leaning, plan.origin, data.limb_scale, geometry);
        if rains {
            let data = above(&data, leaning, frame);
            self.queue
                .write_buffer(&self.rain_frame, 0, bytemuck::bytes_of(&data));
            stats.dynamic_upload_bytes += self.rain_frame.size();
        }
        let shadow_on = frame.shadow_direction().is_some() && plan.drawn.on(Effect::Shadows);
        let light_frustum = shadow_on.then(|| visibility::Frustum::new(light));
        let shadow_redraw = if let Some(frustum) = light_frustum {
            let shadow_animated = plan.wind.velocity != glam::Vec2::ZERO
                || geometry.pages().any(|p| {
                    p.blocks
                        .as_ref()
                        .and_then(|b| b.parts.as_ref())
                        .is_some_and(|parts| {
                            !parts.moving.is_empty()
                                && (no_cull
                                    || parts.bounds.is_none_or(|b| !frustum.outside_bounds(b)))
                        })
                });
            self.shadow_key.update(
                light,
                plan.origin,
                data.limb_scale,
                geometry,
                frame,
                shadow_animated,
                data.seconds,
                data.wind,
                #[cfg(test)]
                &self.trees,
                #[cfg(test)]
                &self.template,
            )
        } else {
            self.shadow_key.clear();
            false
        };
        let stock = Stock {
            parts: &self.parts,
            trees: &self.trees,
            cube: &self.cube,
            template: &self.template,
            bodies: &self.bodies,
            carts: &self.carts,
            instances: &self.instances,
            cart_poses: &self.cart_poses,
        };
        let [x, z, ..] = data.lean;
        let shift = plan.shift;
        // Off-camera objects can still cast shadows. Clip against the
        // light's matrix independently, and hide roofs only for the eye.
        let passes = [
            (
                ScenePass::Shadow,
                &self.sun,
                &self.shadow,
                gpu::StoreOp::Store,
                &[][..],
                shadow_redraw.then_some(light),
                visibility::View::Sun(room_sun),
                // Same physical pages as the eye: a missing roof is already
                // absent.
                None,
            ),
            (
                ScenePass::SkyStill,
                &self.sky,
                &self.sky_still,
                gpu::StoreOp::Store,
                &[][..],
                still.then_some(sky_world),
                // Rooms open to the zenith. As for the sun, a cutaway is a
                // view of the room under its roof: it never changes the
                // light, inside or next door.
                visibility::View::Sun(Vec3::Y),
                None,
            ),
            (
                ScenePass::RainStill,
                &self.leaning,
                &self.rain_map,
                gpu::StoreOp::Store,
                &[][..],
                rains.then_some(leaning * shift),
                visibility::View::Sun(Vec3::new(-x, 1., -z).normalize()),
                None,
            ),
            (
                ScenePass::SkyMovers,
                &self.sky,
                &self.sky_map,
                gpu::StoreOp::Store,
                &[][..],
                sky_movers_redraw.then_some(sky_world),
                visibility::View::Sun(Vec3::Y),
                None,
            ),
            (
                ScenePass::Camera,
                &self.color,
                &target.depth,
                if over {
                    gpu::StoreOp::Store
                } else {
                    gpu::StoreOp::Discard
                },
                &attachments[..],
                Some(view),
                visibility::View::Eye(camera.direction()),
                cutaway,
            ),
        ];
        #[cfg(test)]
        let [mut eye_trees, mut sun_trees] = std::mem::take(&mut self.tree_draws);
        for (role, batches, depth, store, colors, matrix, sight, skip) in passes {
            // A pass that is off or cached is never encoded.
            let Some(matrix) = matrix else {
                continue;
            };
            #[cfg(test)]
            let mut scratch = Vec::new();
            #[cfg(test)]
            let draws = match role {
                ScenePass::Shadow => &mut sun_trees,
                ScenePass::Camera => &mut eye_trees,
                _ => &mut scratch,
            };
            #[cfg(test)]
            draws.clear();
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
            let frustum = match role {
                ScenePass::Camera => view_frustum,
                ScenePass::Shadow => light_frustum.expect("shadow frustum"),
                ScenePass::SkyStill | ScenePass::SkyMovers => sky_frustum.expect("sky frustum"),
                _ => visibility::Frustum::new(matrix),
            };
            let spec = ScenePlan {
                role,
                batches,
                depth,
                load,
                store,
                colors,
                matrix,
                frustum,
                sight,
                skip,
                bend: 0.15 * plan.wind.velocity.length() * (1. + plan.wind.gusts),
                limb_scale: data.limb_scale,
                #[cfg(test)]
                draws,
            };
            let writes = self.passes.writes(role);
            let (pass, triangles) = stock.encode(&mut encoder, writes, spec, geometry, frame);
            match role {
                ScenePass::Shadow => submitted.shadow += triangles,
                ScenePass::Camera => submitted.camera += triangles,
                _ => {}
            }
            stats.add(pass, !matches!(role, ScenePass::Shadow | ScenePass::Camera));
        }
        if shadow_redraw {
            self.shadow_key.static_triangles = submitted.shadow;
        } else if shadow_on {
            submitted.shadow = self.shadow_key.static_triangles;
        }
        #[cfg(test)]
        {
            self.tree_draws = [eye_trees, sun_trees];
        }
        if over {
            let writes = self.passes.writes(ScenePass::Water);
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
                timestamp_writes: writes,
                ..Default::default()
            });
            stats.passes += 1;
            if water {
                submitted.camera += draw_water(
                    &mut pass,
                    &mut stats,
                    &self.water,
                    target,
                    geometry,
                    view_frustum,
                );
            }
            if puffs > 0 || drops > 0 {
                pass.set_index_buffer(self.quad.slice(..), gpu::IndexFormat::Uint16);
                for (batch, count) in [(&self.smoke, puffs), (&self.rain, drops)] {
                    if count > 0 {
                        batch.bind(&mut pass, &mut stats);
                        stats.record(6, count);
                        pass.draw_indexed(0..6, 0, 0..count);
                    }
                }
            }
        }
        stats.last_static = submitted;
        self.queue.submit([encoder.finish()]);
        stats
    }
}

impl Stock<'_> {
    /// Encode one depth or camera pass; returns its draws and the static
    /// triangles it submitted.
    fn encode(
        &self,
        encoder: &mut gpu::CommandEncoder,
        timestamp_writes: Option<gpu::RenderPassTimestampWrites<'_>>,
        mut spec: ScenePlan<'_>,
        geometry: &impl Scene,
        frame: &Frame,
    ) -> (DrawStats, u32) {
        let mut stats = DrawStats::default();
        let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
            label: Some(spec.role.name()),
            color_attachments: spec.colors,
            depth_stencil_attachment: Some(gpu::RenderPassDepthStencilAttachment {
                view: spec.depth,
                stencil_ops: None,
                depth_ops: Some(gpu::Operations {
                    load: spec.load,
                    store: spec.store,
                }),
            }),
            timestamp_writes,
            ..Default::default()
        });
        stats.passes += 1;
        let pass = &mut pass;
        let content = spec.role.content();
        let mut total = 0;
        if matches!(spec.role, ScenePass::Camera) {
            // Front-to-back Early-Z order: opaque actors, trees, buildings and
            // parts populate depth before terrain/road pages shade beneath them.
            self.draw_movers(pass, &mut stats, spec.batches, frame);
            total += self.draw_trees(pass, &mut stats, &mut spec, geometry);
            total += self.draw_blocks(pass, &mut stats, &spec, geometry);
            total += self.draw_parts(pass, &mut stats, &spec, geometry);
            total += draw_pages(pass, &mut stats, &spec, geometry);
        } else {
            if content.still() {
                total += draw_pages(pass, &mut stats, &spec, geometry);
                total += self.draw_blocks(pass, &mut stats, &spec, geometry);
            }
            total += self.draw_parts(pass, &mut stats, &spec, geometry);
            if content.still() {
                total += self.draw_trees(pass, &mut stats, &mut spec, geometry);
            }
            if content.moving() {
                self.draw_movers(pass, &mut stats, spec.batches, frame);
            }
        }
        (stats, total)
    }

    fn draw_blocks(
        &self,
        pass: &mut gpu::RenderPass<'_>,
        stats: &mut DrawStats,
        spec: &ScenePlan<'_>,
        geometry: &impl Scene,
    ) -> u32 {
        let mut total = 0;
        let mut bound = false;
        for blocks in geometry.pages().filter_map(|p| p.blocks.as_deref()) {
            let hidden = spec.skip.and_then(|id| blocks.roofs.get(id));
            #[cfg(test)]
            let (mut chunks, bounds) = if geometry.disable_culling() {
                (&[][..], None)
            } else {
                (blocks.chunks.as_slice(), blocks.bounds)
            };
            #[cfg(not(test))]
            let (mut chunks, bounds) = (blocks.chunks.as_slice(), blocks.bounds);
            if let Some(b) = bounds {
                if spec.frustum.outside_bounds(b) {
                    continue;
                }
                if spec.frustum.inside_bounds(b) {
                    chunks = &[];
                }
            }
            let mut page_bound = false;
            visibility::ranges(chunks, blocks.count, spec.frustum, hidden, 36, |range| {
                if !bound {
                    spec.batches.blocks.bind(pass, stats);
                    pass.set_index_buffer(self.cube.slice(..), gpu::IndexFormat::Uint32);
                    bound = true;
                }
                if !page_bound {
                    pass.set_vertex_buffer(0, blocks.poses.slice(..));
                    page_bound = true;
                }
                total += 12 * range.len() as u32;
                stats.record(36, range.len() as u32);
                pass.draw_indexed(0..36, 0, range);
            });
        }
        total
    }

    fn draw_parts(
        &self,
        pass: &mut gpu::RenderPass<'_>,
        stats: &mut DrawStats,
        spec: &ScenePlan<'_>,
        geometry: &impl Scene,
    ) -> u32 {
        let content = spec.role.content();
        let mut total = 0;
        let mut bound = false;
        for blocks in geometry.pages().filter_map(|p| p.blocks.as_deref()) {
            let Some(parts) = &blocks.parts else {
                continue;
            };
            if content == Content::Moving && parts.moving.is_empty() {
                continue;
            }
            let hidden = (spec.skip)
                .and_then(|id| parts.roofs.get(id))
                .map_or(&[][..], Vec::as_slice);
            #[cfg(test)]
            let cull = (!geometry.disable_culling()).then_some(spec.frustum);
            #[cfg(not(test))]
            let cull = Some(spec.frustum);
            let mut page_bound = false;
            let draw = |mesh: Range<u32>, instances: Range<u32>, triangles| {
                if !bound {
                    spec.batches.parts.bind(pass, stats);
                    pass.set_vertex_buffer(1, self.parts.vertices.slice(..));
                    pass.set_index_buffer(self.parts.indices.slice(..), gpu::IndexFormat::Uint32);
                    bound = true;
                }
                if !page_bound {
                    pass.set_vertex_buffer(0, parts.instances.slice(..));
                    page_bound = true;
                }
                total += triangles;
                stats.record(mesh.len(), instances.len() as u32);
                pass.draw_indexed(mesh, 0, instances);
            };
            self.parts.draws(parts, cull, hidden, content, draw);
        }
        total
    }

    fn draw_trees(
        &self,
        pass: &mut gpu::RenderPass<'_>,
        stats: &mut DrawStats,
        spec: &mut ScenePlan<'_>,
        geometry: &impl Scene,
    ) -> u32 {
        let mut total = 0;
        let mut active = None;
        let frustum = if spec.bend > 0. {
            visibility::Frustum::new(visibility::widened(spec.matrix, spec.bend))
        } else {
            spec.frustum
        };
        for target_fir in [false, true] {
            let template = &self.trees[usize::from(target_fir)];
            for page in geometry.pages() {
                let buffers::Kind::Trees { fir, max_radius } = page.kind else {
                    continue;
                };
                if fir != target_fir {
                    continue;
                }
                #[cfg(test)]
                let (mut chunks, bounds) = if geometry.disable_culling() {
                    (&[][..], None)
                } else {
                    (page.chunks.as_slice(), page.bounds)
                };
                #[cfg(not(test))]
                let (mut chunks, bounds) = (page.chunks.as_slice(), page.bounds);
                if let Some(b) = bounds {
                    if frustum.outside_bounds(b) {
                        continue;
                    }
                    if frustum.inside_bounds(b) {
                        chunks = &[];
                    }
                }
                let detail = trees::Detail::for_page(fir, max_radius, spec.limb_scale);
                let range = template.range(detail);
                let mut page_bound = false;
                visibility::ranges(
                    chunks,
                    page.count,
                    frustum,
                    None,
                    template.near,
                    |instances| {
                        if active.is_none() {
                            spec.batches.trees.bind(pass, stats);
                        }
                        if active != Some(fir) {
                            active = Some(fir);
                            pass.set_vertex_buffer(0, template.vertices.slice(..));
                            pass.set_index_buffer(
                                template.indices.slice(..),
                                gpu::IndexFormat::Uint16,
                            );
                        }
                        if !page_bound {
                            pass.set_vertex_buffer(1, page.vertices.slice(..));
                            page_bound = true;
                        }
                        let count = instances.len() as u32;
                        total += range.len() as u32 / 3 * count;
                        stats.record(range.len(), count);
                        #[cfg(test)]
                        spec.draws.push(trees::Submission {
                            page: page.vertices.clone(),
                            fir,
                            indices: range.clone(),
                            instances: instances.clone(),
                        });
                        pass.draw_indexed(range.clone(), 0, instances);
                    },
                );
            }
        }
        total
    }

    fn draw_movers(
        &self,
        pass: &mut gpu::RenderPass<'_>,
        stats: &mut DrawStats,
        batches: &Pass,
        frame: &Frame,
    ) {
        if !frame.walkers.is_empty() {
            batches.walkers.bind(pass, stats);
            pass.set_vertex_buffer(0, self.template.slice(..));
            let drawn = draw_runs(pass, stats, self.instances, self.bodies, &frame.counts);
            debug_assert_eq!(drawn, frame.len());
        }
        if !frame.carts.is_empty() {
            batches.rigid.bind(pass, stats);
            pass.set_vertex_buffer(0, self.template.slice(..));
            draw_runs(pass, stats, self.cart_poses, self.carts, &frame.cart_counts);
        }
    }
}

/// The still pages' triangles, but the water each ends with: that is drawn
/// over the solid scene in its own pass. It hides neither sun nor sky from
/// its bed: only the eye sees it absorb.
fn draw_pages(
    pass: &mut gpu::RenderPass<'_>,
    stats: &mut DrawStats,
    spec: &ScenePlan<'_>,
    geometry: &impl Scene,
) -> u32 {
    let mut total = 0;
    spec.batches.scene.bind(pass, stats);
    for page in geometry.pages() {
        let buffers::Kind::Indexed {
            buildings,
            first_moving,
            indices,
            roofs,
        } = &page.kind
        else {
            continue;
        };
        let hidden = spec.skip.and_then(|id| roofs.get(id));
        #[cfg(test)]
        let (chunks, bounds, buildings) = if geometry.disable_culling() {
            (&[][..], None, &visibility::Buildings::default())
        } else {
            (page.chunks.as_slice(), page.bounds, buildings)
        };
        #[cfg(not(test))]
        let (chunks, bounds) = (page.chunks.as_slice(), page.bounds);
        let mut bound = false;
        let mut draw = |range: Range<u32>| {
            if !bound {
                pass.set_vertex_buffer(0, page.vertices.slice(..));
                pass.set_index_buffer(indices.slice(..), gpu::IndexFormat::Uint32);
                bound = true;
            }
            total += range.len() as u32 / 3;
            stats.record(range.len(), 1);
            // Single-instance pages use first_instance to tell the
            // vertex shader where locally mapped quad corners begin.
            let first = *first_moving;
            pass.draw_indexed(range, 0, first..first + 1);
        };
        let water = &page.water_run;
        let [solid, _, _] = visibility::around(chunks, water);
        buildings.ranges(
            solid,
            water.start,
            bounds,
            spec.frustum,
            hidden,
            &spec.sight,
            &mut draw,
        );
    }
    total
}

/// Water is lit by the same code as every solid surface, then blended over
/// the bed by how much water each view ray crosses.
fn draw_water(
    pass: &mut gpu::RenderPass<'_>,
    stats: &mut DrawStats,
    batch: &Batch,
    target: &Target,
    geometry: &impl Scene,
    frustum: visibility::Frustum,
) -> u32 {
    let mut total = 0;
    batch.bind(pass, stats);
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
        if water.is_empty() {
            continue;
        }
        let [_, chunks, _] = visibility::around(&page.chunks, &water);
        #[cfg(test)]
        let (mut chunks, bounds) = if geometry.disable_culling() {
            (&[][..], None)
        } else {
            (chunks, page.water_bounds)
        };
        #[cfg(not(test))]
        let (mut chunks, bounds) = (chunks, page.water_bounds);
        if let Some(b) = bounds {
            if frustum.outside_bounds(b) {
                continue;
            }
            if frustum.inside_bounds(b) {
                chunks = &[];
            }
        }
        let mut bound = false;
        visibility::runs(chunks, water, frustum, 1, |range| {
            if !bound {
                pass.set_vertex_buffer(0, page.vertices.slice(..));
                pass.set_index_buffer(indices.slice(..), gpu::IndexFormat::Uint32);
                bound = true;
            }
            total += range.len() as u32 / 3;
            stats.record(range.len(), 1);
            let first = *first_moving;
            pass.draw_indexed(range, 0, first..first + 1);
        });
    }
    total
}
