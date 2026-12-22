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
        include_str!("../settlement.wgsl")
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
    // Sun, sky, solid surfaces, then water. The sun draws every solid face
    // once at the same tree detail and no water; the eye's two passes draw
    // those faces and then each water face once.
    let water: u32 = geometry.pages().map(|p| p.water_run.len() as u32 / 3).sum();
    let (passes, full) = draw(None);
    assert_eq!(passes, 4);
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
}

#[test]
#[ignore = "offscreen water depth; requires a wgpu adapter"]
fn shallow_water_shows_its_bed_and_deep_water_hides_it() {
    let world = load("readiness");
    let mut renderer = Renderer::new().unwrap();
    let geometry = renderer.upload(&world, None).unwrap();
    let camera = Camera {
        target: [140., 34.],
        size: [320, 200],
        span: 48.,
        tilt: Some(50.),
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let target = renderer.target(camera.size);
    let mut draw = |on: bool| {
        let mut frame = Frame::default();
        frame.effects.set(effects::Effect::WaterDepth, on);
        renderer.draw(&geometry, camera, &target, None, &frame);
        renderer.readback(&target.output).unwrap()
    };
    let (on, off) = (draw(true), draw(false));
    // How far the bed moves each water pixel away from opaque water, by depth.
    let (mut shallow, mut deep) = (Vec::new(), Vec::new());
    for i in 0..96 * 28 {
        let p = glam::DVec2::new(
            116. + 0.5 * f64::from(i % 96),
            26. + 0.5 * f64::from(i / 96),
        );
        let water = world.water(p);
        let Some(surface) = water.surface_elevation else {
            continue;
        };
        let pixel = camera.project(Vec3::new(p.x as f32, surface as f32, p.y as f32));
        let [x, y] = [pixel.x as usize, pixel.y as usize];
        if x >= 320 || y >= 200 {
            continue;
        }
        let at = (y * 320 + x) * 4;
        let moved: u32 = (0..3)
            .map(|c| on[at + c].abs_diff(off[at + c]) as u32)
            .sum();
        if water.depth < 0.15 {
            shallow.push(moved);
        } else if water.depth > 0.45 {
            deep.push(moved);
        }
    }
    let mean = |v: &[u32]| v.iter().sum::<u32>() as f32 / v.len() as f32;
    assert!(
        shallow.len() > 20 && deep.len() > 20,
        "{} {}",
        shallow.len(),
        deep.len()
    );
    let (shallow, deep) = (mean(&shallow), mean(&deep));
    assert!(
        shallow > 3. * deep.max(1.),
        "shallow {shallow}, deep {deep}"
    );
}
