//! Interpolation and quantized colours hide subpixel drift. Run the
//! production deformation function before projection and compare every
//! full-detail triangle, including hidden faces, to the actual pick mesh.
use super::*;
use crate::{Prop, geometry::nature::DIRECTIONS};
use glam::{Mat4, Vec3};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Corner {
    world: [f32; 3],
    paint: u32,
    relative: [f32; 3],
    pigment: u32,
    finish_flags: u32,
    _pad: [u32; 3],
    clip: [f32; 4],
    shadow: [f32; 4],
    copy_clip: [f32; 4],
    lighting: [[f32; 4]; 3],
    copy_shadow: [f32; 4],
    body_clip: [f32; 4],
    body_shadow: [f32; 4],
    receiver: [f32; 4],
}

const BLOCK: usize = 6 * 6;
const FULL: f32 = 100.;
const PARTIAL: f32 = 18.;
const HIDDEN: f32 = 5.;

#[test]
#[ignore = "read back tree vertices; requires a wgpu adapter"]
fn tree_vertices_match_full_precision_picks() {
    let r = Renderer::new().unwrap();
    let pipeline = corner_pipeline(&r);
    // Distinct exact projections catch a pass using the wrong matrix.
    let view = Mat4::from_scale(Vec3::new(0.5, 1., -1.));
    let light = Mat4::from_scale(Vec3::new(1., -1., 0.25));
    // At twelve pixels the short crown list is selected but all limbs
    // are still full size. Also exercise the long list on collapsed crowns.
    for (scale, origin, projection) in [
        (FULL, [9899.75, 9900.5], None),
        (PARTIAL, [0.25, -0.75], None),
        (HIDDEN, [0.25, -0.75], None),
    ]
    .into_iter()
    .chain([1., 3.25, 4., 18.].map(|w| {
        (
            trees::limb_scale(w / 12.),
            [9899.75, 9900.5],
            Some((w, 12.)),
        )
    }))
    .chain(
        [(4., [0.25, -0.75]), (3.25, [9899.75, 9900.5])]
            .into_iter()
            .flat_map(|(w, origin)| {
                [16.5, 18., 19.5].map(|d| (trees::limb_scale(w / d), origin, Some((w, d))))
            }),
    ) {
        // The retracted-beam fixtures use a one-metre plot.
        let diameter = projection.map_or(scale / (2. * std::f32::consts::SQRT_2), |(_, d)| d);
        if scale == HIDDEN {
            assert_eq!(distant::retention(diameter), 0.);
        } else if scale == PARTIAL {
            let retain = distant::retention(diameter);
            assert!(retain > 0. && retain < 1.);
        }
        let coarse = projection.is_some() && diameter <= 16.;
        let morph = diameter > 16.125 && diameter < 20.;
        let mut inputs = Vec::new();
        let mut expected = Vec::new();
        let mut original = Vec::new();
        let mut cases = Vec::new();
        for (x, z, elevation, rise) in [0., 1500., -1500., 9900., -9900., 9999.75]
            .map(|x| (x, -x, 2.875, 0.8125))
            .into_iter()
            .chain([(9900., 9900., 16., 3.), (-9900., -9900., 0., 0.)])
        {
            for prop in [Prop::Oak, Prop::Fir] {
                let corners = template_corners(prop == Prop::Fir, coarse);
                for (width, seed, high) in [
                    (1., 4, true),
                    (3.25, 17, true),
                    (4., 0, false),
                    (18., u32::MAX, false),
                ] {
                    if let Some((w, _)) = projection {
                        if w != width {
                            continue;
                        }
                    } else if scale != FULL && !(x == 0. && width == 1. && prop == Prop::Oak) {
                        continue;
                    }
                    let mut world = single(prop, x, width, high, seed, 0.);
                    let site = world.sites.get_mut("tree").unwrap();
                    site.plan.center.y = z.into();
                    site.model =
                        crate::geometry::Model::build("tree", &site.plan, elevation, rise).into();
                    append_tree(&mut inputs, &corners, site);
                    if morph {
                        let full = Mesh::sites(&mut [("tree", &*site)]);
                        assert_eq!(corners.len(), full.indices.len());
                        original.extend(
                            full.indices
                                .iter()
                                .map(|&i| full.vertices[i as usize].position),
                        );
                    }
                    let expansion;
                    let reference = if scale != FULL {
                        expansion = distant::expanded(
                            site,
                            trees::Detail {
                                coarse,
                                hidden_limbs: false,
                            },
                            diameter,
                        );
                        &expansion
                    } else {
                        &*site
                    };
                    let mesh = Mesh::sites(&mut [("tree", reference)]);
                    assert_eq!(corners.len(), mesh.indices.len());
                    cases.push((
                        prop,
                        x,
                        z,
                        width,
                        site.model.bounds,
                        expected.len()..expected.len() + corners.len(),
                    ));
                    expected.extend(mesh.indices.iter().map(|&i| mesh.vertices[i as usize]));
                }
            }
        }

        assert_eq!(
            cases.len(),
            if scale == FULL {
                64
            } else if projection.is_some() {
                16
            } else {
                1
            }
        );
        let uniform = SceneUniform::pack([view, light], Light::NOON, scale, origin);
        let actual = readback(&r, &pipeline, &uniform, &inputs, &expected);
        let offset = Vec3::new(origin[0], 0., origin[1]);
        for (prop, x, z, width, bounds, range) in cases {
            let chunk = visibility::Chunk::new(0, 1, bounds);
            for i in range.clone() {
                let a = actual[i];
                let b = expected[i];
                let msg = || {
                    format!(
                        "{prop:?} at ({x},{z}), width {width}, scale {scale}, corner {}",
                        i - range.start
                    )
                };
                if morph && b.paint != crate::geometry::TIMBER {
                    // Decide movement per axis from the two CPU meshes,
                    // not the shader's partner tags. Fixed axes (including
                    // folded oak rim X/Z) must retain their exact bits.
                    for (axis, (got, want)) in a.world.into_iter().zip(b.position).enumerate() {
                        if original[i][axis] == want {
                            assert_eq!(
                                got.to_bits(),
                                want.to_bits(),
                                "{} at {diameter} px: fixed axis {axis}",
                                msg()
                            );
                            continue;
                        }
                        let ulp = want.abs().next_up() - want.abs();
                        assert!(
                            (got - want).abs() <= ulp.max(0.000002),
                            "{} at {diameter} px: {got} vs {want}",
                            msg()
                        );
                    }
                } else if scale == PARTIAL && (BLOCK..5 * BLOCK).contains(&(i - range.start)) {
                    // Only the additional partly retained beam cases use this
                    // tolerance (smoothstep and interpolation round separately).
                    assert!(
                        Vec3::from(a.world).abs_diff_eq(b.position.into(), 0.000002),
                        "{}",
                        msg()
                    );
                } else {
                    assert_eq!(
                        a.world,
                        b.position,
                        "{}: check rounded(); driver contraction can move corners ~1.4 mm at 9,900 m and fail shared_tree_budget",
                        msg()
                    );
                }
                // The GPU culls timber too; analytical f64 block extents
                // omit the f32 additions accounted for in the chunk.
                let world = Vec3::from(a.world);
                assert!(chunk.contains(world), "caster bounds {}", msg());
                if b.paint != crate::geometry::TIMBER {
                    let [lo, hi] = bounds;
                    let p = world.as_dvec3();
                    assert!(
                        p.cmpge(lo).all() && p.cmple(hi).all(),
                        "crown bounds {}",
                        msg()
                    );
                }
                assert_eq!(a.paint.to_le_bytes(), b.paint, "paint {}", msg());
                assert_eq!(
                    a.pigment.to_le_bytes()[..3],
                    b.paint[..3],
                    "pigment {}",
                    msg()
                );
                assert_eq!(a.finish_flags, u32::from(b.paint[3]), "finish {}", msg());
                let p = Vec3::from(a.world) - offset;
                assert_eq!(a.relative, p.to_array(), "relative {}", msg());
                assert_eq!(a.clip, (view * p.extend(1.)).to_array(), "camera {}", msg());
                assert_eq!(
                    a.shadow,
                    (light * p.extend(1.)).to_array(),
                    "shadow {}",
                    msg()
                );
            }
        }
    }
}

#[test]
#[ignore = "rotated close-up clips; requires a wgpu adapter"]
fn rotated_tree_clips_match_separate_copies() {
    let r = Renderer::new().unwrap();
    let pipeline = corner_pipeline(&r);
    let corners = template_corners(false, false);
    for (world, cam) in close_up_oaks() {
        let site = &world.sites["tree"];
        let mesh = Mesh::sites(&mut [("tree", site)]);
        let copies: Vec<_> = mesh
            .indices
            .iter()
            .map(|&i| mesh.vertices[i as usize])
            .collect();
        assert_eq!(copies.len(), 200 * 3);
        let mut inputs = Vec::new();
        append_tree(&mut inputs, &corners, site);

        // These targets are whole atlas repeats. Match draw's local
        // origin and the actual scene height bounds, not a diagonal test view.
        let local = Camera {
            target: [0.; 2],
            ..cam
        };
        let [view, light] = local.matrices(world.height_bounds(), Light::NOON.direction);
        let uniform = SceneUniform::pack(
            [view, light],
            Light::NOON,
            trees::limb_scale(cam.span / cam.size[0] as f32),
            cam.target,
        );
        let actual = readback(&r, &pipeline, &uniform, &inputs, &copies);
        let mut changed = 0;
        let mut peak = [0f32; 4];
        for (i, (a, b)) in actual.iter().zip(&copies).enumerate() {
            assert_eq!(
                a.world.map(f32::to_bits),
                b.position.map(f32::to_bits),
                "world {cam:?} corner {i}"
            );
            for axis in [0, 3] {
                assert_eq!(
                    a.clip[axis].to_bits(),
                    a.copy_clip[axis].to_bits(),
                    "{cam:?} corner {i} axis {axis}"
                );
            }
            if a.clip.map(f32::to_bits) == a.copy_clip.map(f32::to_bits) {
                continue;
            }
            changed += 1;
            for (j, v) in peak.iter_mut().enumerate() {
                let delta = (a.clip[j] - a.copy_clip[j]).abs();
                assert!(delta.is_finite());
                *v = v.max(delta);
            }
        }
        eprintln!(
            "{} x={}: {changed}/600 different clips, peak {peak:?}",
            r.backend, cam.target[0]
        );
        if r.backend == "Metal" {
            // Same world bits, different rounding in the two rotated dot
            // products. Bound absolute clip error (Y can cross zero).
            // 1.5 epsilon in Y is less than 0.000054 px at 600 rows.
            let [_, y, z, _] = peak;
            assert!(
                y <= 1.5 * f32::EPSILON && z <= 0.5 * f32::EPSILON,
                "{peak:?}"
            );
        } else {
            assert_eq!(changed, 0, "{cam:?}: {peak:?}");
        }
    }
}

fn template_corners(fir: bool, coarse: bool) -> Vec<[u32; 4]> {
    let trees::Topology {
        vertices,
        mut indices,
        near,
        limbs,
    } = trees::Topology::new(fir);
    if coarse {
        indices.drain(..near as usize);
    } else {
        indices.truncate(near as usize);
    }
    let far = indices.len() - limbs as usize;
    // Undo the oak index split: CPU order is trunk, limbs, foliage.
    indices[BLOCK..].rotate_left(far - BLOCK);
    indices.into_iter().map(|i| vertices[i as usize]).collect()
}

fn append_tree(inputs: &mut Vec<u8>, corners: &[[u32; 4]], site: &crate::PlacedSite) {
    let tree = site.model.form.as_deref().unwrap();
    for corner in corners {
        inputs.extend_from_slice(bytemuck::bytes_of(corner));
        inputs.extend_from_slice(bytemuck::bytes_of(tree));
    }
}

#[test]
#[ignore = "read back WGSL light and both clip positions; requires a wgpu adapter"]
fn packed_light_preserves_orthographic_w_and_every_light_bit() {
    // What is packed is as long as the struct the shader reads.
    let source = crate::render::shaders::settlement();
    let shader = gpu::naga::front::wgsl::parse_str(&source).unwrap();
    let scene = (shader.types.iter())
        .find(|(_, t)| t.name.as_deref() == Some("Scene"))
        .unwrap();
    let gpu::naga::TypeInner::Struct { span, .. } = scene.1.inner else {
        unreachable!()
    };
    assert_eq!(size_of::<SceneUniform>(), span as usize);
    let r = Renderer::new().unwrap();
    let pipeline = corner_pipeline(&r);
    let world = single(Prop::Oak, 3., 4., false, 17, 0.);
    let site = &world.sites["tree"];
    let mut inputs = Vec::new();
    append_tree(&mut inputs, &template_corners(false, false)[..1], site);
    let copies = Mesh::sites(&mut [("tree", site)]);
    // Distinct components, including a non-unit Y, catch constants or swapped lanes.
    let sun = Light {
        direction: Vec3::new(-0.7, 0.81, 0.31),
        ambient: Vec3::new(0.32, 0.42, 0.53),
        direct: Vec3::new(0.94, 0.85, 0.66),
    };
    let cam = Camera {
        target: [2., -3.],
        tilt: Some(43.),
        yaw: 17.,
        ..Camera::default()
    };
    let [view, light] = cam.matrices(world.height_bounds(), sun.direction);
    let uniform = SceneUniform::pack([view, light], sun, FULL, [0.; 2]);
    let c = readback(&r, &pipeline, &uniform, &inputs, &copies.vertices[..1])[0];
    let tree = Vec3::from(c.relative).extend(1.);
    let copy = Vec3::from(copies.vertices[0].position).extend(1.);
    let body = Vec3::new(1.25, 0.5, -1.5).extend(1.);
    for (got, expected) in [
        (c.clip, view * tree),
        (c.shadow, light * tree),
        (c.copy_clip, view * copy),
        (c.copy_shadow, light * copy),
        (c.body_clip, view * body),
        (c.body_shadow, light * body),
        (c.receiver, light * tree),
    ] {
        assert_eq!(got[3].to_bits(), 1f32.to_bits());
        // Dot product contraction may differ between the CPU and GPU.
        assert!(
            expected.abs_diff_eq(got.into(), 4. * f32::EPSILON),
            "{got:?} vs {expected:?}"
        );
    }
    for (got, expected) in c
        .lighting
        .into_iter()
        .zip([sun.direction, sun.direct, sun.ambient])
    {
        assert_eq!(
            got.map(f32::to_bits),
            expected.extend(0.).to_array().map(f32::to_bits)
        );
    }
}

fn corner_pipeline(r: &Renderer) -> gpu::ComputePipeline {
    // Call the actual entry bodies from compute; WGSL doesn't permit
    // calling a function while it still has stage or result attributes.
    let mut source = crate::render::shaders::settlement()
        .replace("@vertex fn ", "fn ")
        .replace("-> @builtin(position) vec4f", "-> vec4f")
        .replace("@builtin(vertex_index) ", "")
        .replace("@builtin(instance_index) ", "");
    // Derivatives and PCF require a fragment stage. Reuse just the actual
    // receiver projection between the derivatives and the texture lookup.
    let (_, shade) = source.split_once("fn lit_surface").unwrap();
    let (project, _) = shade.split_once("let uv =").unwrap();
    let projection = &project[project.rfind("let p =").unwrap()..];
    source.push_str(&format!(
        "\nfn receiver(s: Surface) -> vec4f {{ {projection} return light; }}"
    ));
    source.push_str(
        "
struct Corner {
    world: vec3f, paint: u32,
    local: vec3f, pigment: u32,
    finish_flags: u32,
    clip: vec4f, shadow: vec4f, copy_clip: vec4f,
    lighting: array<vec4f,3>,
    copy_shadow: vec4f, body_clip: vec4f, body_shadow: vec4f, receiver: vec4f,
}
@group(0) @binding(6) var<storage,read> poses: array<Tree>;
@group(0) @binding(7) var<storage,read_write> output: array<Corner>;
@group(0) @binding(8) var<storage,read> copies: array<vec4u>;
@compute @workgroup_size(64)
fn corners(@builtin(global_invocation_id) id: vec3u) {
    if id.x < arrayLength(&poses) {
        let t = poses[id.x];
        let v = tree_vertex(t);
        let s = tree_project(t);
        let c = copies[id.x];
        let copy = Vertex(bitcast<vec3f>(c.xyz), unpack4x8unorm(c.w));
        let body = Body(vec3f(0.,0.25,0.), vec4f(1.), vec2f(0.), vec3f(1.25,0.,-1.5),
                        vec2u(10000u,20000u), vec2f(1.,0.), 0u, vec2u(0u), vec2f(0.));
        let sun = lighting();
        output[id.x] = Corner(v.world, pack4x8unorm(v.paint),
            s.relative, pack4x8unorm(vec4f(s.pigment,0.)), s.finish_flags,
            s.clip, tree_shadow(t), project(copy, 0u, 1u).clip,
            array(vec4f(sun.direction,0.), vec4f(sun.direct,0.), vec4f(sun.ambient,0.)),
            shadow(copy), body_project(body, 0u).clip, body_shadow(body), receiver(s));
    }
}",
    );
    let shader = r.device.create_shader_module(gpu::ShaderModuleDescriptor {
        label: Some("tree corners"),
        source: gpu::ShaderSource::Wgsl(source.into()),
    });
    r.device
        .create_compute_pipeline(&gpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("corners"),
            compilation_options: gpu::PipelineCompilationOptions {
                constants: trees::CONSTANTS,
                ..Default::default()
            },
            cache: None,
        })
}

fn readback(
    r: &Renderer,
    pipeline: &gpu::ComputePipeline,
    uniform: &SceneUniform,
    inputs: &[u8],
    copies: &[Vertex],
) -> Vec<Corner> {
    use gpu::BufferUsages as Usage;
    let count = copies.len();
    let upload = |contents, usage| {
        r.device
            .create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
    };
    let data = [
        (0, upload(bytemuck::bytes_of(uniform), Usage::UNIFORM)),
        (
            5,
            upload(bytemuck::cast_slice(DIRECTIONS.as_slice()), Usage::UNIFORM),
        ),
        (6, upload(inputs, Usage::STORAGE)),
        (
            7,
            upload(
                &vec![0; count * size_of::<Corner>()],
                Usage::STORAGE | Usage::COPY_SRC,
            ),
        ),
        (8, upload(bytemuck::cast_slice(copies), Usage::STORAGE)),
    ];
    let group = r.device.create_bind_group(&gpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &data
            .each_ref()
            .map(|(binding, buffer)| gpu::BindGroupEntry {
                binding: *binding,
                resource: buffer.as_entire_binding(),
            }),
    });
    let mut encoder = r.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((count as u32).div_ceil(64), 1, 1);
    }
    r.queue.submit([encoder.finish()]);
    let (tx, rx) = mpsc::channel();
    gpu::util::DownloadBuffer::read_buffer(
        &r.device,
        &r.queue,
        &data[3].1.slice(..),
        move |result| tx.send(result).unwrap(),
    );
    r.device
        .poll(gpu::PollType::Wait {
            submission_index: None,
            timeout: Some(WAIT),
        })
        .unwrap();
    let mapped = rx.recv_timeout(WAIT).unwrap().unwrap();
    bytemuck::cast_slice(&mapped).to_vec()
}
