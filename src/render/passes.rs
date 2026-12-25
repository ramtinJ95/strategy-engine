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
#[derive(PartialEq)]
pub(super) struct SkyKey {
    square: [u32; 16],
    origin: [u32; 2],
    limb_scale: u32,
    pages: Vec<u64>,
}

impl SkyKey {
    fn new(square: Mat4, origin: [f32; 2], limb_scale: f32, scene: &impl Scene) -> Self {
        Self {
            square: square.to_cols_array().map(f32::to_bits),
            origin: origin.map(f32::to_bits),
            limb_scale: limb_scale.to_bits(),
            pages: scene.pages().map(|p| p.serial).collect(),
        }
    }
}

/// Every kit part's mesh, uploaded once and drawn by each placement.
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
        cull: Option<Mat4>,
        hidden: &[u32],
        content: Content,
        mut emit: impl FnMut(Range<u32>, Range<u32>, u32),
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
                Some(matrix) => visibility::runs(chunks, span, matrix, mesh.len() as u32, draw),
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
    stride: usize,
    runs: &[Range<u32>],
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
            wind: [wind.velocity.x, wind.velocity.y, wind.gusts, 0.],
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
    colors: &'a [Option<gpu::RenderPassColorAttachment<'a>>],
    /// What the pass culls by.
    matrix: Mat4,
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
        let lit = if plan.drawn.on(Effect::Lamps) {
            let lights = geometry.pages().flat_map(|p| &p.lights);
            lamps::burning(lights, frame.lamps, grid, plan.sky, plan.origin)
        } else {
            Vec::new()
        };
        if lit.is_empty() {
            plan.drawn.set(Effect::Lamps, false);
        }
        (stats.lamps, stats.lamp_upload_bytes) =
            (self.lamplight).write(&self.queue, &lit, grid, plan.origin, plan.mapped);
        let data = plan.uniform(camera, geometry, frame, target);
        let [view, light] = plan.world();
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
            let flues = geometry.pages().flat_map(|p| &p.flues);
            let puffs;
            (puffs, stats.smoke_upload_bytes) =
                (self.flues).write(&self.queue, flues, cutaway, frame.lamps, view, plan.origin);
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
            uploaded: self.uploaded_triangles(geometry),
            ..Default::default()
        };
        let room_sun = frame.light.direction;
        #[cfg(test)]
        let room_sun = if frame.stale_room_sun {
            super::camera::SUN
        } else {
            room_sun
        };
        // Unlike shadows the sky runs at night, when it is the only light.
        // Lamplight is shadowed by the same heights, and rain stopped by them.
        let sky_on = plan.drawn.on(Effect::Sky) || plan.mapped && (plan.damp() || !lit.is_empty());
        let key = sky_on.then(|| SkyKey::new(plan.sky, plan.origin, data.limb_scale, geometry));
        #[cfg(test)]
        if self.uncached_sky {
            self.sky_key = None;
        }
        let still = key.is_some() && key != self.sky_key;
        if still {
            self.sky_key = key;
        }
        let rain_key = (plan.mapped && plan.damp())
            .then(|| SkyKey::new(leaning, plan.origin, data.limb_scale, geometry));
        let rains = rain_key.is_some() && rain_key != self.rain_key;
        if rains {
            self.rain_key = rain_key;
            let data = above(&data, leaning, frame);
            self.queue
                .write_buffer(&self.rain_frame, 0, bytemuck::bytes_of(&data));
            stats.dynamic_upload_bytes += self.rain_frame.size();
        }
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
                &[][..],
                frame
                    .shadow_direction()
                    .filter(|_| plan.drawn.on(Effect::Shadows))
                    .map(|_| light),
                visibility::View::Sun(room_sun),
                // Same physical pages as the eye: a missing roof is already
                // absent.
                None,
            ),
            (
                ScenePass::SkyStill,
                &self.sky,
                &self.sky_still,
                &[][..],
                still.then_some(plan.sky * shift),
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
                &[][..],
                rains.then_some(leaning * shift),
                visibility::View::Sun(Vec3::new(-x, 1., -z).normalize()),
                None,
            ),
            (
                ScenePass::SkyMovers,
                &self.sky,
                &self.sky_map,
                &[][..],
                sky_on.then_some(plan.sky * shift),
                visibility::View::Sun(Vec3::Y),
                None,
            ),
            (
                ScenePass::Camera,
                &self.color,
                &target.depth,
                &attachments[..],
                Some(view),
                visibility::View::Eye(camera.direction()),
                cutaway,
            ),
        ];
        #[cfg(test)]
        let [mut eye_trees, mut sun_trees] = std::mem::take(&mut self.tree_draws);
        for (role, batches, depth, colors, matrix, sight, skip) in passes {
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
            // A pass that is off is never encoded.
            let Some(matrix) = matrix else {
                continue;
            };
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
            let spec = ScenePlan {
                role,
                batches,
                depth,
                load,
                colors,
                matrix,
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
                submitted.camera +=
                    draw_water(&mut pass, &mut stats, &self.water, target, geometry, view);
            }
            for (batch, count) in [(&self.smoke, puffs), (&self.rain, drops)] {
                if count > 0 {
                    batch.bind(&mut pass, &mut stats);
                    stats.record(6, count);
                    pass.draw(0..6, 0..count);
                }
            }
        }
        stats.last_static = submitted;
        self.queue.submit([encoder.finish()]);
        stats
    }

    /// Static triangles resident on the GPU.
    fn uploaded_triangles(&self, geometry: &impl Scene) -> u32 {
        geometry
            .pages()
            .map(|p| match p.kind {
                buffers::Kind::Indexed { .. } => {
                    p.count / 3
                        + p.blocks.as_ref().map_or(0, |b| {
                            12 * b.count + b.parts.as_ref().map_or(0, |p| self.parts.uploaded(p))
                        })
                }
                buffers::Kind::Trees { fir, .. } => p.count * self.trees[usize::from(fir)].near / 3,
            })
            .sum()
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
                    store: gpu::StoreOp::Store,
                }),
            }),
            timestamp_writes,
            ..Default::default()
        });
        stats.passes += 1;
        let pass = &mut pass;
        let content = spec.role.content();
        let mut total = 0;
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
            let chunks = blocks.chunks.as_slice();
            #[cfg(test)]
            let chunks = if geometry.disable_culling() {
                &[][..]
            } else {
                chunks
            };
            visibility::ranges(chunks, blocks.count, spec.matrix, hidden, 36, |range| {
                if !bound {
                    spec.batches.blocks.bind(pass, stats);
                    pass.set_index_buffer(self.cube.slice(..), gpu::IndexFormat::Uint32);
                    bound = true;
                }
                pass.set_vertex_buffer(0, blocks.poses.slice(..));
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
            if !bound {
                spec.batches.parts.bind(pass, stats);
                pass.set_vertex_buffer(1, self.parts.vertices.slice(..));
                pass.set_index_buffer(self.parts.indices.slice(..), gpu::IndexFormat::Uint32);
                bound = true;
            }
            pass.set_vertex_buffer(0, parts.instances.slice(..));
            let hidden = (spec.skip)
                .and_then(|id| parts.roofs.get(id))
                .map_or(&[][..], Vec::as_slice);
            #[cfg(test)]
            let cull = (!geometry.disable_culling()).then_some(spec.matrix);
            #[cfg(not(test))]
            let cull = Some(spec.matrix);
            let draw = |mesh: Range<u32>, instances: Range<u32>, triangles| {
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
        for page in geometry.pages() {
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
            let detail = trees::Detail::for_page(fir, max_radius, spec.limb_scale);
            let range = template.range(detail);
            let matrix = visibility::widened(spec.matrix, spec.bend);
            visibility::ranges(
                chunks,
                page.count,
                matrix,
                None,
                template.near,
                |instances| {
                    if active.is_none() {
                        spec.batches.trees.bind(pass, stats);
                    }
                    if active != Some(fir) {
                        active = Some(fir);
                        pass.set_vertex_buffer(0, template.vertices.slice(..));
                        pass.set_index_buffer(template.indices.slice(..), gpu::IndexFormat::Uint16);
                    }
                    pass.set_vertex_buffer(1, page.vertices.slice(..));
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
            let stride = size_of::<Walker>();
            let drawn = draw_runs(
                pass,
                stats,
                self.instances,
                stride,
                self.bodies,
                &frame.counts,
            );
            debug_assert_eq!(drawn, frame.len());
        }
        if !frame.carts.is_empty() {
            batches.rigid.bind(pass, stats);
            pass.set_vertex_buffer(0, self.template.slice(..));
            let stride = size_of::<Rigid>();
            draw_runs(
                pass,
                stats,
                self.cart_poses,
                stride,
                self.carts,
                &frame.cart_counts,
            );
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
        let chunks = page.chunks.as_slice();
        #[cfg(test)]
        let (chunks, buildings) = if geometry.disable_culling() {
            (&[][..], &visibility::Buildings::default())
        } else {
            (chunks, buildings)
        };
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
            spec.matrix,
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
    view: Mat4,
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
            total += range.len() as u32 / 3;
            stats.record(range.len(), 1);
            let first = *first_moving;
            pass.draw_indexed(range, 0, first..first + 1);
        });
    }
    total
}
