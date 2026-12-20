//! Interpolation and quantized colours hide subpixel drift. Run the
//! production deformation function before projection and compare every
//! full-detail triangle, including hidden faces, to the actual pick mesh.
use super::*;
use crate::{Prop, geometry::nature::DIRECTIONS};

#[test]
#[ignore = "read back tree vertices; requires a wgpu adapter"]
fn tree_vertices_match_full_precision_picks() {
    let r = Renderer::new().unwrap();
    let mut inputs = Vec::<u8>::new();
    let mut expected = Vec::new();
    let mut cases = Vec::new();
    for x in [0., 1500., -1500., 9900., -9900., 9999.75] {
        for prop in [Prop::Oak, Prop::Fir] {
            let (vertices, indices, _) = trees::Template::topology(prop == Prop::Fir);
            for (width, seed, high) in [
                (1., 4, true),
                (3.25, 17, true),
                (4., 0, false),
                (18., u32::MAX, false),
            ] {
                let mut world = single(prop, x, width, high, seed, 0.);
                let site = world.sites.get_mut("tree").unwrap();
                site.model =
                    crate::geometry::Model::build("tree", &site.plan, 2.875, 0.8125).into();
                let tree = site.model.form.as_deref().unwrap();
                for &i in &indices {
                    inputs.extend_from_slice(bytemuck::bytes_of(&vertices[i as usize]));
                    inputs.extend_from_slice(bytemuck::bytes_of(tree));
                }
                let mesh = Mesh::sites(&mut [("tree", site)]);
                assert_eq!(indices.len(), mesh.indices.len());
                cases.push((
                    prop,
                    x,
                    width,
                    expected.len()..expected.len() + indices.len(),
                ));
                expected.extend(
                    mesh.indices
                        .iter()
                        .map(|&i| mesh.vertices[i as usize].position),
                );
            }
        }
    }

    let shader = r.device.create_shader_module(gpu::ShaderModuleDescriptor {
        label: Some("tree corners"),
        source: gpu::ShaderSource::Wgsl(
            concat!(
                include_str!("../../settlement.wgsl"),
                "
@group(0) @binding(6) var<storage,read> poses: array<Tree>;
@group(0) @binding(7) var<storage,read_write> positions: array<vec4f>;
@compute @workgroup_size(64)
fn corners(@builtin(global_invocation_id) id: vec3u) {
    if id.x < arrayLength(&poses) {
        positions[id.x] = vec4f(tree_vertex(poses[id.x]).world,1.);
    }
}"
            )
            .into(),
        ),
    });
    let pipeline = r
        .device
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
        });
    use gpu::BufferUsages as Usage;
    let upload = |contents, usage| {
        r.device
            .create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
    };
    let uniform = SceneUniform {
        limb_scale: 100.,
        ..bytemuck::Zeroable::zeroed()
    };
    let data = [
        (0, upload(bytemuck::bytes_of(&uniform), Usage::UNIFORM)),
        (
            5,
            upload(bytemuck::cast_slice(DIRECTIONS.as_slice()), Usage::UNIFORM),
        ),
        (6, upload(&inputs, Usage::STORAGE)),
        (
            7,
            upload(
                &vec![0; expected.len() * 16],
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
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((expected.len() as u32).div_ceil(64), 1, 1);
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
    let actual: Vec<_> = bytemuck::cast_slice::<u8, [f32; 4]>(&mapped)
        .iter()
        .map(|&[x, y, z, _]| [x, y, z])
        .collect();
    // The distant prefix reorders triangles but not corners within them.
    let sorted = |points: &[[f32; 3]]| {
        let (triangles, rest) = points.as_chunks::<3>();
        assert!(rest.is_empty());
        let mut triangles = triangles.to_vec();
        triangles.sort_unstable_by_key(|face| face.map(|p| p.map(f32::to_bits)));
        triangles
    };
    for (prop, x, width, range) in cases {
        let gpu = sorted(&actual[range.clone()]);
        let cpu = sorted(&expected[range]);
        for (a, b) in gpu.iter().zip(cpu) {
            assert_eq!(*a, b, "{prop:?} at {x}, width {width}");
        }
    }
}
