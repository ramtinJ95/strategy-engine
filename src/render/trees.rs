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

// An orthographic pixel has the same scale along every screen axis.
// The square beam's diagonal bounds its thickness at every yaw and tilt.
// Both passes use the eye's scale; skip indices only for a whole page.
pub(super) const FULL_PIXELS: f32 = 1.;
pub(super) const HIDDEN_PIXELS: f32 = 0.3;
pub(super) const SKIRT_PIXELS: f32 = 28.;
pub(super) fn limb_scale(metres_per_pixel: f32) -> f32 {
    2. * std::f32::consts::SQRT_2 / metres_per_pixel
}

// Pipeline overrides are typed f32s, not WGSL abstract floats. In
// particular the complement of the shoulder weight must round as in Rust.
pub(super) const CONSTANTS: &[(&str, f64)] = &[
    ("MIN_SCALE", nature::MIN_SCALE as f64),
    ("SCALE_STEP", nature::SCALE_STEP as f64),
    ("RIM_HEIGHT", nature::RIM_HEIGHT as f64),
    ("SHOULDER", nature::SHOULDER as f64),
    ("SHOULDER_RISE", nature::SHOULDER_RISE as f64),
    ("SPOKES", nature::SPOKES as f64),
    ("FULL_PIXELS", FULL_PIXELS as f64),
    ("HIDDEN_PIXELS", HIDDEN_PIXELS as f64),
];

impl Template {
    pub(super) fn topology(fir: bool) -> (Vec<[u32; 4]>, Vec<u32>, u32) {
        let mut vertices = Vec::<[u32; 4]>::new();
        let mut indices = Vec::new();
        let mut detail = Vec::new();
        let timber = u32::from_le_bytes(TIMBER);
        let limbs = nature::AXES.into_iter().filter(|_| !fir);
        for axis in std::iter::once(glam::Vec3::ZERO).chain(limbs) {
            let direction = u32::from_le_bytes(axis.extend(0.).to_array().map(|x| x as i8 as u8));
            let output = if direction == 0 {
                &mut indices
            } else {
                &mut detail
            };
            for face in super::mesh::BLOCK_FACES {
                let corners = face.map(|[a, b, c]| {
                    let index = vertices.len() as u32;
                    let offsets = u32::from_le_bytes([a as u8, b as u8, c as u8, 0]);
                    vertices.push([0, direction, offsets, timber]);
                    index
                });
                output.extend(super::mesh::quad_indices(corners));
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
                            1 + u32::from(fir),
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
        (vertices, indices, far)
    }

    pub fn new(device: &gpu::Device, fir: bool) -> Self {
        let (vertices, indices, far) = Self::topology(fir);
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

    pub fn range(&self, far: bool) -> Range<u32> {
        0..if far { self.far } else { self.near }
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
