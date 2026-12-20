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
                let trees::Topology {
                    vertices,
                    mut indices,
                    near,
                    limbs,
                } = trees::Topology::new(prop == Prop::Fir);
                if coarse {
                    indices.drain(..near as usize);
                } else {
                    indices.truncate(near as usize);
                }
                let far = indices.len() - limbs as usize;
                // Undo the oak index split: CPU order is trunk, limbs, foliage.
                indices[BLOCK..].rotate_left(far - BLOCK);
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
                    let tree = site.model.form.as_deref().unwrap();
                    for &i in &indices {
                        inputs.extend_from_slice(bytemuck::bytes_of(&vertices[i as usize]));
                        inputs.extend_from_slice(bytemuck::bytes_of(tree));
                    }
                    if morph {
                        let full = Mesh::sites(&mut [("tree", &*site)]);
                        assert_eq!(indices.len(), full.indices.len());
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
                    assert_eq!(indices.len(), mesh.indices.len());
                    cases.push((
                        prop,
                        x,
                        z,
                        width,
                        site.model.bounds,
                        expected.len()..expected.len() + indices.len(),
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
        let uniform = SceneUniform {
            view: view.to_cols_array(),
            light: light.to_cols_array(),
            limb_scale: scale,
            origin,
            sun_y: 1.,
        };
        let actual = readback(&r, &pipeline, &uniform, &inputs, expected.len());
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

fn corner_pipeline(r: &Renderer) -> gpu::ComputePipeline {
    // Call the actual entry bodies from compute; WGSL doesn't permit
    // calling a function while it still has stage or result attributes.
    let mut source = include_str!("../../settlement.wgsl")
        .replace("@vertex fn tree_project", "fn tree_project")
        .replace(
            "@vertex fn tree_shadow(t: Tree) -> @builtin(position)",
            "fn tree_shadow(t: Tree) ->",
        );
    source.push_str(
        "
struct Corner {
    world: vec3f, paint: u32,
    local: vec3f, pigment: u32,
    finish_flags: u32,
    clip: vec4f, shadow: vec4f,
}
@group(0) @binding(6) var<storage,read> poses: array<Tree>;
@group(0) @binding(7) var<storage,read_write> output: array<Corner>;
@compute @workgroup_size(64)
fn corners(@builtin(global_invocation_id) id: vec3u) {
    if id.x < arrayLength(&poses) {
        let t = poses[id.x];
        let v = tree_vertex(t);
        let s = tree_project(t);
        output[id.x] = Corner(v.world, pack4x8unorm(v.paint),
            s.relative, pack4x8unorm(vec4f(s.pigment,0.)), s.finish_flags,
            s.clip, tree_shadow(t));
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
    count: usize,
) -> Vec<Corner> {
    use gpu::BufferUsages as Usage;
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
