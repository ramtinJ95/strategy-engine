//! Run the production water shading from compute at chosen surface clocks.
use super::*;
use glam::{Mat4, Vec2, Vec3};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Probe {
    p: [f32; 3],
    shade: f32,
    n: [f32; 3],
    footprint: f32,
    current: [f32; 2],
    _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct Shaded {
    rgb: [f32; 3],
    _a: f32,
    normal: [f32; 3],
    _b: f32,
}

fn probe(p: Vec3, n: Vec3, current: Vec2) -> Probe {
    Probe {
        p: p.to_array(),
        shade: 0.4,
        n: n.normalize().to_array(),
        // Magnified, as at settlement zoom.
        footprint: 0.05,
        current: current.to_array(),
        _pad: [0.; 2],
    }
}

fn shade(r: &Renderer, seconds: f32, probes: &[Probe]) -> Vec<Shaded> {
    use gpu::BufferUsages as Usage;
    let source = format!(
        "{}
struct Probe {{ p: vec3f, shade: f32, n: vec3f, footprint: f32, current: vec2f }}
struct Shaded {{ rgb: vec3f, normal: vec3f }}
@group(0) @binding(6) var<storage,read> probes: array<Probe>;
@group(0) @binding(7) var<storage,read_write> shaded: array<Shaded>;
@compute @workgroup_size(64)
fn surface(@builtin(global_invocation_id) id: vec3u) {{
    if id.x < arrayLength(&probes) {{
        let q = probes[id.x];
        let w = water(q.p, q.current, q.shade, q.footprint, q.n);
        shaded[id.x] = Shaded(w.rgb, w.normal);
    }}
}}",
        crate::render::shaders::settlement()
    );
    let module = r.device.create_shader_module(gpu::ShaderModuleDescriptor {
        label: Some("water probes"),
        source: gpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = r
        .device
        .create_compute_pipeline(&gpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: Some("surface"),
            compilation_options: gpu::PipelineCompilationOptions {
                constants: trees::CONSTANTS,
                ..Default::default()
            },
            cache: None,
        });
    let (atlas, _) = atlas::upload(&r.device, &r.queue).unwrap();
    let brush = r.device.create_sampler(&gpu::SamplerDescriptor {
        address_mode_u: gpu::AddressMode::Repeat,
        address_mode_v: gpu::AddressMode::Repeat,
        mag_filter: gpu::FilterMode::Linear,
        min_filter: gpu::FilterMode::Linear,
        mipmap_filter: gpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    let uniform = SceneUniform {
        seconds,
        ..SceneUniform::pack([Mat4::IDENTITY; 2], Light::default(), 1., [0.; 2])
    };
    let upload = |contents, usage| {
        r.device
            .create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
    };
    let scene = upload(bytemuck::bytes_of(&uniform), Usage::UNIFORM);
    let inputs = upload(bytemuck::cast_slice(probes), Usage::STORAGE);
    let output = upload(
        &vec![0; probes.len() * size_of::<Shaded>()],
        Usage::STORAGE | Usage::COPY_SRC,
    );
    let group = r.device.create_bind_group(&gpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            gpu::BindGroupEntry {
                binding: 0,
                resource: scene.as_entire_binding(),
            },
            gpu::BindGroupEntry {
                binding: 3,
                resource: gpu::BindingResource::TextureView(&atlas),
            },
            gpu::BindGroupEntry {
                binding: 4,
                resource: gpu::BindingResource::Sampler(&brush),
            },
            gpu::BindGroupEntry {
                binding: 6,
                resource: inputs.as_entire_binding(),
            },
            gpu::BindGroupEntry {
                binding: 7,
                resource: output.as_entire_binding(),
            },
        ],
    });
    let mut encoder = r.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((probes.len() as u32).div_ceil(64), 1, 1);
    }
    r.queue.submit([encoder.finish()]);
    let (tx, rx) = mpsc::channel();
    gpu::util::DownloadBuffer::read_buffer(&r.device, &r.queue, &output.slice(..), move |result| {
        tx.send(result).unwrap()
    });
    r.device
        .poll(gpu::PollType::Wait {
            submission_index: None,
            timeout: Some(WAIT),
        })
        .unwrap();
    let mapped = rx.recv_timeout(WAIT).unwrap().unwrap();
    bytemuck::cast_slice(&mapped).to_vec()
}

#[test]
#[ignore = "read back WGSL water shading; requires a wgpu adapter"]
fn still_water_ignores_the_surface_clock() {
    let r = Renderer::new().unwrap();
    let up = Vec3::Y;
    let slope = Vec3::new(0.3, 1., -0.2);
    let at = |x, z| Vec3::new(x, 2., z);
    let still = [
        probe(at(96.3, 90.24), up, Vec2::ZERO),
        probe(at(97.71, 88.6), slope, Vec2::ZERO),
        probe(at(-12.5, 40.125), up, Vec2::ZERO),
    ];
    // A barely moving surface stays within a shade of still water; a
    // river does move. Every pair shares a point and a normal.
    let creeping = [
        probe(at(96.3, 90.24), up, Vec2::new(1e-4, 0.)),
        probe(at(97.71, 88.6), slope, Vec2::new(0., -1e-4)),
    ];
    let river = probe(at(96.3, 90.24), up, Vec2::new(0.9, -0.4));
    let probes = [&still[..], &creeping[..], &[river]].concat();
    let rest = shade(&r, 0., &probes);
    for seconds in [0.35, 1.3, 17.7, 1023.9] {
        let now = shade(&r, seconds, &probes);
        // Texture and normal alike, bit for bit.
        assert_eq!(now[..3], rest[..3], "{seconds} s");
        for (slow, still) in now[3..5].iter().zip(&rest[..2]) {
            let drift = (Vec3::from(slow.rgb) - Vec3::from(still.rgb)).abs();
            assert!(drift.max_element() < 2e-3, "{seconds} s: {drift}");
        }
        assert_ne!(now[5].rgb, rest[5].rgb, "{seconds} s");
    }
}

#[test]
#[ignore = "read back WGSL water shading; requires a wgpu adapter"]
fn neighbouring_water_faces_agree_along_their_shared_edge() {
    let r = Renderer::new().unwrap();
    // The midpoint of a lattice diagonal, seen from a level face and from
    // the steeper face beside it on a spring.
    let edge = Vec3::new(44.5, 3.1, -43.5);
    let current = Vec2::new(0.8, -0.45);
    let faces = [
        probe(edge, Vec3::Y, current),
        probe(edge, Vec3::new(-0.45, 1., 0.3), current),
    ];
    for seconds in [0., 0.7, 1.6] {
        let [level, steep] = shade(&r, seconds, &faces)[..] else {
            unreachable!()
        };
        // Lighting may follow each face; the painted surface may not.
        assert_eq!(level.rgb, steep.rgb, "{seconds} s");
        assert_ne!(level.normal, steep.normal);
    }
}

#[test]
#[ignore = "offscreen water pass; requires a wgpu adapter"]
fn the_water_pass_draws_each_water_face_once_and_keeps_span_cutaways() {
    let world = load("readiness");
    let mut renderer = Renderer::new().unwrap();
    let mut geometry = renderer.upload(&world, None).unwrap();
    geometry.disable_culling = true;
    let camera = Camera {
        size: [64, 64],
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let target = renderer.target(camera.size);
    let mut draw = |cutaway| {
        let stats = renderer.draw(&geometry, camera, &target, cutaway, &Frame::default());
        (stats.passes, stats.last_static)
    };
    // Sun, the sky's still and moving passes, solid surfaces, then water.
    // The sun draws every solid face once at the same tree detail and no
    // water; the eye's two passes draw those faces and then each water
    // face once.
    let water: u32 = geometry.pages().map(|p| p.water_run.len() as u32 / 3).sum();
    let (passes, full) = draw(None);
    assert_eq!(passes, 5);
    assert!(water > 0);
    assert_eq!(full.camera, full.shadow + water);
    // The ground page that carries the water also carries the span's cap.
    let cap = geometry
        .pages()
        .find_map(|p| match &p.kind {
            buffers::Kind::Indexed { roofs, .. } if !p.water_run.is_empty() => roofs.get("ridge"),
            _ => None,
        })
        .map(|r| r.len() as u32 / 3)
        .unwrap();
    let (_, cut) = draw(Some("ridge"));
    assert!(cap > 0);
    assert_eq!(full.camera - cut.camera, cap);
    // Water is a finish, whatever draws it: the Terrace has no river, and
    // its fountain's water is the run the water pass draws.
    let terrace = renderer.upload(&load("terrace"), None).unwrap();
    assert!(terrace.pages().any(|p| !p.water_run.is_empty()));
}

#[test]
#[ignore = "offscreen water depth; requires a wgpu adapter"]
fn the_bed_shows_through_as_much_as_the_water_depth_lets_it() {
    // The Terrace fountain: a flat stone floor under still water.
    let world = load("terrace");
    let basin = &world.sites["fountain"];
    // Each block's bottom, top and whether it is water.
    let blocks: Vec<_> = (basin.model.pieces.iter())
        .filter_map(|&(shape, paint)| match shape {
            crate::geometry::Shape::Block { center, axes } => {
                let h = axes[1].y.abs();
                Some((
                    center.y - h,
                    center.y + h,
                    paint[3] == crate::geometry::finish::WATER,
                ))
            }
            crate::geometry::Shape::Triangle(_) => None,
        })
        .collect();
    let (_, surface, _) = blocks.iter().find(|b| b.2).copied().unwrap();
    // The floor is the one stone block that stands on the ground.
    let ground = basin.model.bounds[0].y as f32;
    let floor = (blocks.iter())
        .filter(|b| !b.2 && (b.0 - ground).abs() < 1e-3)
        .map(|b| b.1)
        .fold(f32::MIN, f32::max);
    let depth = surface - floor;
    assert!((0.2..1.).contains(&depth), "{depth}");
    let mut renderer = Renderer::new().unwrap();
    let geometry = renderer.upload(&world, None).unwrap();
    let tilt = 60f32;
    let camera = Camera {
        target: basin.center.to_array().map(|v| v as f32),
        target_y: surface,
        size: [320, 320],
        span: 8.,
        tilt: Some(tilt),
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let mut dry_world = world.clone();
    let fountain = dry_world.sites.get_mut("fountain").unwrap();
    for (shape, paint) in &mut std::sync::Arc::get_mut(&mut fountain.model).unwrap().pieces {
        if paint[3] == crate::geometry::finish::WATER {
            *shape = crate::geometry::Shape::Block {
                center: Vec3::ZERO,
                axes: [Vec3::ZERO; 3],
            };
            paint[3] = crate::geometry::finish::STONE;
        }
    }
    let dry_geometry = renderer.upload(&dry_world, None).unwrap();
    let target = renderer.target(camera.size);
    let mut draw = |geometry: &Geometry, frame: Frame| {
        renderer.draw(geometry, camera, &target, None, &frame);
        renderer.readback(&target.output).unwrap()
    };
    let mut off = Frame::default();
    off.effects.set(effects::Effect::WaterDepth, false);
    let (on, off, bed) = (
        draw(&geometry, Frame::default()),
        draw(&geometry, off),
        draw(&dry_geometry, Frame::default()),
    );
    let linear = |b: u8| {
        let c = f32::from(b) / 255.;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    // Off, the water hides its bed; on, the target blends what the water
    // lets through. Sample the open water between the central column (and
    // what it hides) and the walls the slanted ray would reach.
    let mut seen = Vec::new();
    for i in 0..27 * 27 {
        let o = Vec2::new((i % 27) as f32, (i / 27) as f32) * 0.1 - 1.3;
        if o.abs().max_element() < 1. {
            continue;
        }
        let p = basin.center.as_vec2() + o;
        let pixel = camera.project(Vec3::new(p.x, surface, p.y));
        let at = (pixel.y as usize * 320 + pixel.x as usize) * 4;
        let c = (0..3)
            .max_by(|&a, &b| {
                let spread = |c: usize| (linear(bed[at + c]) - linear(off[at + c])).abs();
                spread(a).total_cmp(&spread(b))
            })
            .unwrap();
        let (on, off, bed) = (linear(on[at + c]), linear(off[at + c]), linear(bed[at + c]));
        if (bed - off).abs() > 0.03 {
            seen.push((on - off) / (bed - off));
        }
    }
    assert!(seen.len() > 100, "{}", seen.len());
    seen.sort_by(f32::total_cmp);
    let measured = seen[seen.len() / 2];
    let expected = (-crate::render::water::EXTINCTION * depth / tilt.to_radians().sin()).exp();
    assert!(
        (measured - expected).abs() < 0.05,
        "measured {measured}, expected {expected}"
    );
}
