//! Two fixed topologies. A 16-byte vertex addresses the same block or
//! crown controls used by the physical query, not a baked world position.
use super::{gpu, visibility::Chunk};
use crate::{
    PlacedSite,
    geometry::{
        TIMBER,
        nature::{self, Tree},
    },
};
use std::ops::Range;
use wgpu::util::DeviceExt;

pub(super) struct Template {
    pub vertices: gpu::Buffer,
    pub indices: gpu::Buffer,
    pub near: u32,
    pub far: u32,
}

// Far detail is a prefix of exactly the same stream. A fir's horizontal
// skirt bottoms face away from both the camera and the sun. Oak limbs
// retreat into the trunk before dropping their indices.
pub(super) const FAR: f32 = 168.;

impl Template {
    pub fn new(device: &gpu::Device, fir: bool) -> Self {
        let mut vertices = Vec::<[u32; 4]>::new();
        let mut indices = Vec::new();
        let mut detail = Vec::new();
        let timber = u32::from_le_bytes(TIMBER);
        for block in 0..if fir { 1 } else { 5 } {
            // Centre +/- face normal, then signs along each face axis.
            // Separate face vertices preserve the f32 evaluation order.
            for face in 0..6 {
                let first = vertices.len() as u32;
                for corner in 0..4 {
                    vertices.push([block, face, corner, timber]);
                }
                let output = if block == 0 {
                    &mut indices
                } else {
                    &mut detail
                };
                output.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
            }
        }
        for layer in 0..if fir { 4 } else { 5 } {
            let mut ids = [[None; 16]; 2];
            for (face, bottom) in nature::faces(fir) {
                let output = if bottom { &mut detail } else { &mut indices };
                output.extend(face.map(|point| {
                    let underside = bottom && layer > 0;
                    *ids[usize::from(underside)][point].get_or_insert_with(|| {
                        let index = vertices.len() as u32;
                        vertices.push([
                            5 + u32::from(fir),
                            layer,
                            point as u32,
                            u32::from(underside),
                        ]);
                        index
                    })
                }));
            }
        }
        let far = indices.len() as u32;
        indices.extend(detail);
        let upload = |contents, usage| {
            device.create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: Some("shared tree"),
                contents,
                usage,
            })
        };
        Self {
            vertices: upload(bytemuck::cast_slice(&vertices), gpu::BufferUsages::VERTEX),
            indices: upload(bytemuck::cast_slice(&indices), gpu::BufferUsages::INDEX),
            near: indices.len() as u32,
            far,
        }
    }

    pub fn range(&self, span: f32) -> Range<u32> {
        0..if span >= FAR { self.far } else { self.near }
    }
}

pub(super) fn layouts() -> [Option<gpu::VertexBufferLayout<'static>>; 2] {
    const CORNER: [gpu::VertexAttribute; 1] = gpu::vertex_attr_array![0=>Uint32x4];
    const POSE: [gpu::VertexAttribute; 13] = gpu::vertex_attr_array![
        1=>Float32x4,2=>Float32x4,3=>Float32x4,
        4=>Float32x4,5=>Uint32x4,6=>Float32x4,7=>Uint32x4,
        8=>Float32x4,9=>Uint32x4,10=>Float32x4,11=>Uint32x4,
        12=>Float32x4,13=>Uint32x4
    ];
    [
        Some(gpu::VertexBufferLayout {
            array_stride: 16,
            step_mode: gpu::VertexStepMode::Vertex,
            attributes: &CORNER,
        }),
        Some(gpu::VertexBufferLayout {
            array_stride: size_of::<Tree>() as u64,
            step_mode: gpu::VertexStepMode::Instance,
            attributes: &POSE,
        }),
    ]
}

#[derive(Default)]
pub(super) struct Stand {
    pub trees: Vec<Tree>,
    pub chunks: Vec<Chunk>,
}

impl Stand {
    pub fn prepare(sites: &mut [(&str, &PlacedSite)]) -> Self {
        let mut trees = Vec::with_capacity(sites.len());
        let chunks = super::mesh::chunks(sites, 0, |_, site| {
            trees.push(*site.model.form.as_deref().unwrap());
            trees.len()
        });
        Self { trees, chunks }
    }
}
