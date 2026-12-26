//! Two levels for each species. A 16-byte vertex addresses the same block or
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

// Observe the actual buffers and draw operands, including first_instance.
#[cfg(test)]
#[derive(Debug, PartialEq)]
pub(super) struct Submission {
    pub page: gpu::Buffer,
    pub fir: bool,
    pub indices: Range<u32>,
    pub instances: Range<u32>,
}

#[derive(Clone)]
pub(super) struct Template {
    pub vertices: gpu::Buffer,
    pub indices: gpu::Buffer,
    pub near: u32,
    pub coarse: u32,
    pub limbs: u32,
}

// Project the crown envelope (the plot's shorter side). detail_radius is
// the widest skirt radius on firs, the half-beam on oaks. limb_scale already
// contains the square diagonal factor. Use the actual render target width.
const DIAGONAL: f32 = 2. * std::f32::consts::SQRT_2;
const FIR_SCALE: f32 = 2. / DIAGONAL;
const OAK_SCALE: f32 = 1. / (DIAGONAL * nature::BEAM_RADIUS);
pub(super) const COARSE_PIXELS: f32 = 16.;
// Leave a small interval with identical endpoints before dropping indices:
// CPU and GPU products need not round the threshold the same way.
pub(super) const MERGED_PIXELS: f32 = COARSE_PIXELS + 0.125;
pub(super) const OPEN_PIXELS: f32 = 20.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Detail {
    pub coarse: bool,
    pub hidden_limbs: bool,
}

impl Detail {
    pub fn for_page(fir: bool, max_radius: f32, scale: f32) -> Self {
        let projected = max_radius * scale;
        let diameter = projected * if fir { FIR_SCALE } else { OAK_SCALE };
        Self {
            coarse: diameter <= COARSE_PIXELS,
            hidden_limbs: !fir && projected <= HIDDEN_PIXELS,
        }
    }
}

// An orthographic pixel has the same scale along every screen axis.
// The square beam's diagonal bounds its thickness at every yaw and tilt.
// Both passes use the eye's scale; skip indices only for a whole page.
pub(super) const FULL_PIXELS: f32 = 1.;
pub(super) const HIDDEN_PIXELS: f32 = 0.3;
pub(super) fn limb_scale(metres_per_pixel: f32) -> f32 {
    DIAGONAL / metres_per_pixel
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
    ("FIR_SCALE", FIR_SCALE as f64),
    ("OAK_SCALE", OAK_SCALE as f64),
    ("MERGED_PIXELS", MERGED_PIXELS as f64),
    ("OPEN_PIXELS", OPEN_PIXELS as f64),
];

// Fold each side oak cluster vertically. Keep the rounded top, with
// four spokes. Firs retain seven on the bottom, five on the two
// middle skirts and four on the tip, with matching undersides.
fn partner(point: usize, fir: bool, layer: u32) -> Option<usize> {
    let i = point.checked_sub(2)?;
    if !fir && layer != 4 {
        return Some(if i < nature::SPOKES {
            point + nature::SPOKES
        } else {
            point - nature::SPOKES
        });
    }
    let i = i % nature::SPOKES;
    if !fir || layer == 3 {
        return match i {
            0 | 2 | 4 => Some(point + 1),
            1 | 3 | 5 => Some(point - 1),
            _ => None,
        };
    }
    match i {
        0 | 3 => Some(point + 1),
        1 | 4 => Some(point - 1),
        _ => None,
    }
}

pub(super) struct Topology {
    pub vertices: Vec<[u32; 4]>,
    pub indices: Vec<u16>,
    pub near: u32,
    pub limbs: u32,
}

impl Topology {
    pub fn new(fir: bool) -> Self {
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
            for (face, flip) in super::mesh::BLOCK_FACES
                .into_iter()
                .zip(super::mesh::BLOCK_FACE_FLIP)
            {
                let [a, b, c, d] = face.map(|[i, j, k]| {
                    let index = vertices.len() as u32;
                    let offsets = u32::from_le_bytes([i as u8, j as u8, k as u8, 0]);
                    vertices.push([0, direction, offsets, timber]);
                    index
                });
                let quad = if flip { [a, d, c, b] } else { [a, b, c, d] };
                output.extend(super::mesh::quad_indices(quad));
            }
        }
        let mut coarse = indices.clone();
        for layer in 0..if fir { 4 } else { 5 } {
            // The broad first skirt defines a fir's footprint even at a
            // steep tilt. Keep all seven points on both sides of that rim.
            let partner = |point| {
                if fir && layer == 0 {
                    None
                } else {
                    partner(point, fir, layer)
                }
            };
            let mut ids = [[None; 16]; 2];
            for (face, bottom) in nature::faces(fir) {
                let underside = bottom && layer > 0;
                let ids = &mut ids[usize::from(underside)];
                let mut vertex = |point: usize| {
                    *ids[point].get_or_insert_with(|| {
                        let index = vertices.len() as u32;
                        let mate = partner(point).unwrap_or(0) as u32;
                        vertices.push([
                            1 + u32::from(fir),
                            layer,
                            point as u32,
                            (mate << 1) | u32::from(underside),
                        ]);
                        index
                    })
                };
                indices.extend(face.map(&mut vertex));
                let [a, b, c] = face.map(|i| partner(i).map_or(i, |j| i.min(j)));
                if a != b && b != c && c != a {
                    coarse.extend([a, b, c].map(vertex));
                }
            }
        }
        let limbs = detail.len() as u32;
        indices.extend_from_slice(&detail);
        let near = indices.len() as u32;
        indices.extend(coarse);
        indices.extend(detail);
        let indices = indices
            .into_iter()
            .map(|i| u16::try_from(i).unwrap())
            .collect();
        Self {
            vertices,
            indices,
            near,
            limbs,
        }
    }
}

impl Template {
    pub fn new(device: &gpu::Device, fir: bool) -> Self {
        Self::upload(device, Topology::new(fir))
    }

    fn upload(device: &gpu::Device, topology: Topology) -> Self {
        let Topology {
            vertices,
            indices,
            near,
            limbs,
        } = topology;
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
            near,
            coarse: indices.len() as u32 - near,
            limbs,
        }
    }

    pub fn range(&self, detail: Detail) -> Range<u32> {
        let (start, count) = if detail.coarse && self.coarse != 0 {
            (self.near, self.coarse)
        } else {
            (0, self.near)
        };
        start..start + count - if detail.hidden_limbs { self.limbs } else { 0 }
    }

    // Replay the pre-LOD controls for the original precision budgets.
    #[cfg(test)]
    pub fn original(device: &gpu::Device, fir: bool) -> Self {
        let mut t = Topology::new(fir);
        for v in &mut t.vertices {
            if v[0] != 0 {
                v[3] &= 1;
            }
        }
        t.indices.truncate(t.near as usize);
        Self::upload(device, t)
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
        let chunks = super::mesh::chunks(sites, 0, false, |_, site| {
            trees.push(*site.model.form.as_deref().unwrap());
            trees.len()
        });
        Self { trees, chunks }
    }
}
