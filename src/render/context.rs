//! The device and everything made once on it: pipelines, their bind groups,
//! the depth maps and the shared meshes. A `Target` is what one view draws to.

use super::{
    AtlasStats, COLOR, DEPTH, DrawStats, MULTISAMPLE_FEATURES, Multisample, SHADOW_SIDE, SKY_SIDE,
    Scene, Walker, atlas,
    frame::SceneUniform,
    lamps,
    mesh::{self, BodyVertex, Rigid, Vertex},
    passes::{ShadowKey, SharedParts, SkyKey},
    shaders::{self, binding},
    smoke, timestamps, trees, water,
};
use wgpu::{self as gpu, util::DeviceExt};

const INITIAL_WALKERS: usize = 128;

/// A pipeline and the group 0 it draws with.
pub(super) struct Batch {
    pub(super) pipeline: gpu::RenderPipeline,
    group: gpu::BindGroup,
}

impl Batch {
    /// Bind each of `reads` from `resources` to the pipeline's group 0.
    fn new(
        device: &gpu::Device,
        label: &str,
        pipeline: gpu::RenderPipeline,
        resources: &[gpu::BindGroupEntry<'_>],
        reads: &[u32],
    ) -> Self {
        let entries: Vec<_> = reads
            .iter()
            .map(|&b| {
                let found = resources.iter().find(|e| e.binding == b);
                found.expect("every binding has a resource").clone()
            })
            .collect();
        let group = device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some(label),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        Self { pipeline, group }
    }

    pub(super) fn bind(&self, pass: &mut gpu::RenderPass<'_>, stats: &mut DrawStats) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        stats.bind_group_sets += 1;
    }
}

#[derive(Clone, Copy)]
pub(super) enum Input {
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

impl Input {
    fn blended(self) -> bool {
        matches!(self, Input::Water | Input::Rain | Input::Smoke)
    }

    /// The group 0 bindings its entry points read, from the depth-only
    /// passes' vertex stage alone or with the camera's fragment stage.
    fn reads(self, light: bool) -> Vec<u32> {
        use binding::*;
        let mut reads = vec![SCENE];
        reads.extend_from_slice(match self {
            Input::Rain => &[SKY, LAMPS, RAIN_MAP],
            Input::Smoke => &[SMOKING],
            _ if light => &[],
            _ => &[
                SHADOW_MAP,
                SHADOW_SAMPLER,
                ATLAS,
                BRUSH,
                SKY_MAP,
                SKY,
                LAMPS,
                SKY_STILL,
                RAIN_MAP,
            ],
        });
        if let Input::Trees = self {
            reads.push(DIRECTIONS);
        }
        reads
    }
}

/// One scene pass's batches, all reading the same frame.
pub(super) struct Pass {
    pub(super) scene: Batch,
    pub(super) blocks: Batch,
    pub(super) parts: Batch,
    pub(super) trees: Batch,
    pub(super) walkers: Batch,
    pub(super) rigid: Batch,
}

pub(crate) struct Renderer {
    pub(crate) device: gpu::Device,
    pub(crate) queue: gpu::Queue,
    pub(crate) backend: String,
    pub(super) atlas: AtlasStats,
    #[cfg(test)]
    pub(super) paint: gpu::TextureView,
    pub(super) sun: Pass,
    pub(super) sky: Pass,
    /// The still scene again, as the leaning rain sees it.
    pub(super) leaning: Pass,
    pub(super) color: Pass,
    pub(super) water: Batch,
    pub(super) rain: Batch,
    pub(super) smoke: Batch,
    pub(super) flues: smoke::Flues,
    pub(super) shadow: gpu::TextureView,
    pub(super) sky_map: gpu::TextureView,
    pub(super) sky_still: gpu::TextureView,
    pub(super) rain_map: gpu::TextureView,
    /// What `sky_still`, `rain_map`, and `shadow` hold.
    pub(super) sky_key: SkyKey,
    pub(super) rain_key: SkyKey,
    pub(super) shadow_key: ShadowKey,
    /// Redraw the still sky map every frame, the reference the cache must
    /// match byte for byte.
    #[cfg(test)]
    pub(crate) uncached_sky: bool,
    pub(super) uniform: gpu::Buffer,
    pub(super) sky_frame: gpu::Buffer,
    pub(super) rain_frame: gpu::Buffer,
    pub(super) lamplight: lamps::Lamplight,
    pub(super) template: gpu::Buffer,
    pub(super) bodies: Vec<std::ops::Range<u32>>,
    pub(super) carts: Vec<std::ops::Range<u32>>,
    pub(super) cube: gpu::Buffer,
    pub(super) quad: gpu::Buffer,
    pub(super) parts: SharedParts,
    pub(super) trees: [trees::Template; 2],
    #[cfg(test)]
    pub(super) tree_draws: [Vec<trees::Submission>; 2],
    pub(super) instances: gpu::Buffer,
    pub(super) cart_poses: gpu::Buffer,
    /// GPU time of each scene pass, where the device offers timestamps.
    pub(super) passes: timestamps::Passes,
    /// Samples per pixel of every camera and water target and pipeline.
    pub(crate) msaa: Multisample,
}

pub(crate) struct Target {
    pub(super) color: gpu::TextureView,
    pub(super) depth: gpu::TextureView,
    pub(super) bed: gpu::BindGroup,
    pub(super) resolved: gpu::TextureView,
    pub output: gpu::Texture,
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

pub(super) fn pipeline(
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
    let blended = input.blended();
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
    // Walkers and carts share one template of body vertices.
    let body = gpu::VertexBufferLayout {
        array_stride: size_of::<BodyVertex>() as u64,
        step_mode: gpu::VertexStepMode::Vertex,
        attributes: &gpu::vertex_attr_array![0=>Float32x3,1=>Unorm8x4,2=>Float32x2,8=>Float32x2],
    };
    let body_layout = [
        Some(body.clone()),
        Some(gpu::VertexBufferLayout {
            array_stride: size_of::<Walker>() as u64,
            step_mode: gpu::VertexStepMode::Instance,
            attributes: &gpu::vertex_attr_array![3=>Float32x3,4=>Uint16x2,5=>Snorm16x2,6=>Uint32,7=>Uint32x2],
        }),
    ];
    let rigid_layout = [
        Some(body),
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
        primitive: gpu::PrimitiveState {
            // Camera pass uses standard right-handed CCW; instanced blocks
            // carry verified outward CCW faces (`BLOCK_CUBE`). Depth-only
            // passes include `Camera::sky` whose top-down projection flips Y.
            cull_mode: (!shadow && matches!(input, Input::Blocks)).then_some(gpu::Face::Back),
            ..Default::default()
        },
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
    device.create_render_pipeline(&descriptor)
}

impl Renderer {
    pub fn new() -> Result<Self, String> {
        Self::offscreen(gpu::Features::empty())
    }

    pub(super) fn offscreen(optional: gpu::Features) -> Result<Self, String> {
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
            shaders::settlement_module(),
            SHADOW_SIDE,
        )
    }

    /// A renderer whose solid scene is drawn by `source`, a settlement
    /// module, and whose sun map has `shadow_side` texels a side.
    pub(super) fn with_shader(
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
        let flues = smoke::Flues::new(&device);
        let directions = device.create_buffer_init(&gpu::util::BufferInitDescriptor {
            label: Some("crown rotations"),
            contents: bytemuck::cast_slice(crate::geometry::nature::DIRECTIONS.as_slice()),
            usage: gpu::BufferUsages::UNIFORM,
        });
        let view = gpu::BindingResource::TextureView;
        // Everything group 0 can bind but the frame, which each pass has its own of.
        let resources = [
            (binding::SHADOW_MAP, view(&shadow)),
            (
                binding::SHADOW_SAMPLER,
                gpu::BindingResource::Sampler(&sampler),
            ),
            (binding::ATLAS, view(&paint)),
            (binding::BRUSH, gpu::BindingResource::Sampler(&brush)),
            (binding::DIRECTIONS, directions.as_entire_binding()),
            (binding::SKY_MAP, view(&sky_map)),
            (binding::SKY, sky_frame.as_entire_binding()),
            (binding::LAMPS, lamplight.buffer.as_entire_binding()),
            (binding::SKY_STILL, view(&sky_still)),
            (binding::RAIN_MAP, view(&rain_map)),
            (binding::SMOKING, flues.buffer.as_entire_binding()),
        ];
        let batch = |label, pipeline, input: Input, light, scene: &gpu::Buffer| {
            let frame = (binding::SCENE, scene.as_entire_binding());
            let entries: Vec<_> = [frame]
                .into_iter()
                .chain(resources.iter().cloned())
                .map(|(binding, resource)| gpu::BindGroupEntry { binding, resource })
                .collect();
            Batch::new(&device, label, pipeline, &entries, &input.reads(light))
        };
        // A depth-only pass draws from its own frame; the sky passes share
        // the sun's pipelines.
        let make_pass = |light: bool, scene: &gpu::Buffer, shared: Option<&Pass>| {
            let label = if light { "light view" } else { "camera view" };
            let made = |input, shared: Option<&Batch>| {
                let pipeline = shared.map_or_else(
                    || pipeline(&device, &shader, light, input, msaa.samples),
                    |b| b.pipeline.clone(),
                );
                batch(label, pipeline, input, light, scene)
            };
            Pass {
                scene: made(Input::Static, shared.map(|p| &p.scene)),
                blocks: made(Input::Blocks, shared.map(|p| &p.blocks)),
                parts: made(Input::Parts, shared.map(|p| &p.parts)),
                trees: made(Input::Trees, shared.map(|p| &p.trees)),
                walkers: made(Input::Walkers, shared.map(|p| &p.walkers)),
                rigid: made(Input::Rigid, shared.map(|p| &p.rigid)),
            }
        };
        let sun = make_pass(true, &uniform, None);
        let sky = make_pass(true, &sky_frame, Some(&sun));
        let leaning = make_pass(true, &rain_frame, Some(&sun));
        let color = make_pass(false, &uniform, None);
        // Water, rain and smoke are drawn over the camera pass, from its frame.
        let over = |label, source, input| {
            let module = shaders::module(&device, label, source);
            let pipeline = pipeline(&device, &module, false, input, msaa.samples);
            batch(label, pipeline, input, false, &uniform)
        };
        let water = over("water", shaders::water(msaa.samples), Input::Water);
        let rain = over("rain", shaders::rain(), Input::Rain);
        let smoke = over("smoke", shaders::smoke(), Input::Smoke);
        let cube = device.create_buffer_init(&gpu::util::BufferInitDescriptor {
            label: Some("shared building cube"),
            contents: bytemuck::cast_slice(&mesh::BLOCK_CUBE),
            usage: gpu::BufferUsages::INDEX,
        });
        let quad = device.create_buffer_init(&gpu::util::BufferInitDescriptor {
            label: Some("shared billboard quad"),
            contents: bytemuck::cast_slice(&[0u16, 1, 2, 0, 2, 3]),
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
            quad,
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
            flues,
            shadow,
            sky_map,
            sky_still,
            rain_map,
            sky_key: SkyKey::default(),
            rain_key: SkyKey::default(),
            shadow_key: ShadowKey::default(),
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

    pub(super) fn pose_buffer(device: &gpu::Device, bytes: usize) -> gpu::Buffer {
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
                + self.flues.buffer.size()
                + self.template.size()
                + self.cube.size()
                + self.quad.size()
                + self.parts.vertices.size()
                + self.parts.indices.size()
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
}
