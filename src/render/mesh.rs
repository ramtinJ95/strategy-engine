//! Tessellate shared site assemblies and the ground for drawing and picking.

use super::{Camera, visibility::Chunk};
use crate::{
    Part, Snapshot, World,
    geometry::{Cast, Model, Paint, Shape, ground},
    routes::{PATH_RADIUS, ROAD_RADIUS},
};
use bytemuck::{Pod, Zeroable};
use glam::{DVec2, DVec3, Vec2, Vec3};
use std::f32::consts::TAU;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Vertex {
    position: [f32; 3],
    paint: [u8; 4],
}

const GRASS: Paint = [126, 151, 92, 1];
const ROAD: Paint = [186, 139, 88, 2];
const PATH: Paint = [225, 185, 124, 2];

// Each moving body streams two vec4s. The body, optional pack and stride
// weights are immutable and shared between both passes and all walkers.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct Walker {
    center: [f32; 3],
    width: f32,
    forward: [f32; 2],
    height: f32,
    stride: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct BodyVertex {
    vertex: Vertex,
    swing: f32,
    sole: f32,
}

impl Walker {
    pub(crate) fn pose(
        position: DVec3,
        size: DVec3,
        heading: DVec3,
        distance: f64,
        moving: bool,
    ) -> Self {
        let heading = heading.as_vec3();
        Self {
            center: position.as_vec3().to_array(),
            width: size.x as f32,
            forward: [heading.x, heading.z],
            height: size.y as f32,
            stride: if moving {
                (distance * std::f64::consts::TAU / 1.4).sin() as f32
            } else {
                0.
            },
        }
    }

    pub(super) const VERTICES: usize = 9 * 36;
    pub(super) const PACKED_VERTICES: usize = Self::VERTICES + 5 * 36;

    pub(super) fn template() -> Vec<BodyVertex> {
        let mut mesh = Mesh::default();
        let mut vertices = Vec::with_capacity(Self::PACKED_VERTICES);
        let mut block = |offset: [f32; 3], size: [f32; 3], paint, swing| {
            let [x, y, z] = size;
            mesh.oriented_block(
                Vec3::from(offset) - Vec3::Y * 0.5,
                Vec3::X * (x * 0.5),
                Vec3::Y * (y * 0.5),
                Vec3::Z * (z * 0.5),
                paint,
            );
            vertices.extend(mesh.vertices.drain(..).map(|vertex| BodyVertex {
                vertex,
                swing,
                // Boots extend below the clearance box by a fixed number
                // of metres, not a fraction of the body's height.
                sole: if vertex.position[1] <= -0.499 {
                    crate::geometry::BODY_CLEARANCE as f32
                } else {
                    0.
                },
            }));
        };
        let blue = [31, 123, 184, 0];
        let leather = [65, 43, 41, 0];
        let ochre = [255, 178, 49, 0];
        for side in [-1., 1.] {
            block(
                [side * 0.16, 0.18, 0.],
                [0.23, 0.36, 0.31],
                leather,
                side * 0.14,
            );
            block(
                [side * 0.34, 0.54, 0.],
                [0.15, 0.30, 0.22],
                blue,
                -side * 0.10,
            );
        }
        block([0., 0.51, 0.], [0.62, 0.42, 0.44], blue, 0.);
        block([0., 0.45, 0.], [0.65, 0.045, 0.47], leather, 0.);
        block([0., 0.73, 0.], [0.73, 0.09, 0.55], ochre, 0.);
        block([0., 0.86, 0.], [0.54, 0.28, 0.58], ochre, 0.);
        block([0., 0.84, 0.28], [0.38, 0.13, 0.12], [230, 160, 113, 0], 0.);
        // A strapped delivery chest. The whole rotating load fits within
        // the carrier's 0.4 m horizontal clearance radius, including trim.
        let red = [193, 46, 31, 0];
        let canvas = [255, 232, 161, 0];
        block([0., 0.60, -0.35], [0.79, 0.32, 0.25], red, 0.);
        block([0., 0.765, -0.35], [0.81, 0.035, 0.27], red, 0.);
        for side in [-1., 1.] {
            block([side * 0.245, 0.61, -0.35], [0.088, 0.36, 0.29], canvas, 0.);
        }
        block([0., 0.62, -0.49], [0.78, 0.032, 0.035], leather, 0.);
        assert_eq!(vertices.len(), Self::PACKED_VERTICES);
        vertices
    }
}

pub(super) struct Section<'a> {
    pub id: &'a str,
    pub part: Part,
    pub range: std::ops::Range<usize>,
}

#[derive(Default)]
pub(super) struct Mesh<'a> {
    pub vertices: Vec<Vertex>,
    pub chunks: Vec<Chunk>,
    pub sections: Vec<Section<'a>>,
}

impl<'a> Mesh<'a> {
    pub fn from_snapshot(scene: &Snapshot<'a>) -> Self {
        let mut mesh = Self::default();
        // Cover the allowed camera targets plus the widest orthographic view.
        // The entire vertex buffer can then be reused while the camera moves.
        let x = Vec3::X * 30_000.;
        let z = Vec3::Z * 30_000.;
        mesh.quad([-x - z, x - z, x + z, -x + z], GRASS);
        if let Some(field) = &scene.world.relief {
            for (bounds, triangles) in field.patches() {
                let start = mesh.vertices.len();
                for triangle in triangles {
                    mesh.triangle(triangle, [126, 151, 92, 10]);
                }
                mesh.chunks
                    .push(Chunk::new(start, mesh.vertices.len(), bounds));
            }
        }
        if let Some(t) = scene.world.terrace {
            mesh.terrace(t);
        }
        let elevation = |p| scene.world.surface(p).0 as f32;
        for road in scene.roads() {
            mesh.ribbon(road, ROAD_RADIUS as f32, elevation(road[0]) + 0.02, ROAD);
        }
        for path in scene.paths.values().flatten() {
            mesh.ribbon(path, PATH_RADIUS as f32, elevation(path[0]) + 0.012, PATH);
        }
        // Bake nearby assemblies together, retaining ID order within each
        // cell. Bounds include overhangs, not just the nominal 16 m cell.
        let mut sites: Vec<_> = scene.world.sites.iter().collect();
        let key = |p: DVec2| ((p.y / 16.).floor() as i32, (p.x / 16.).floor() as i32);
        sites.sort_by_key(|(_, site)| key(site.center));
        for group in sites.chunk_by(|a, b| key(a.1.center) == key(b.1.center)) {
            let start = mesh.vertices.len();
            let [mut lo, mut hi] = group[0].1.model.bounds;
            for &(id, site) in group {
                mesh.site(id, &site.model);
                lo = lo.min(site.model.bounds[0]);
                hi = hi.max(site.model.bounds[1]);
            }
            mesh.chunks
                .push(Chunk::new(start, mesh.vertices.len(), [lo, hi]));
        }
        mesh
    }

    fn terrace(&mut self, t: crate::Terrace) {
        let stone = [148, 135, 118, 4];
        for (i, s) in t.slabs().enumerate() {
            let a = s.min.as_vec3();
            let b = s.max.as_vec3();
            let x = Vec3::X * (b.x - a.x);
            let z = Vec3::Z * (b.z - a.z);
            let h = Vec3::Y * b.y;
            let surface = if s.part == Part::Terrace {
                GRASS
            } else if i % 2 == 0 {
                [211, 191, 151, 0]
            } else {
                [193, 175, 139, 0]
            };
            self.quad([b - x - z, b - z, b, b - x], surface);
            self.quad([b - x - h, b - h, b, b - x], stone);
            if s.part == Part::Stairs {
                for side in [b - x, b] {
                    self.quad([side - h, side - z - h, side - z, side], stone);
                }
            }
        }
        let [top, bottom] = t.landings();
        // Keep the ground ribbons on their level. The treads themselves
        // supply the sloping connection; never drape a road over them.
        for (p, end, y) in [(top, t.edge_z, t.rise()), (bottom, t.toe(), 0.)] {
            let a = ground(p, y as f32 + 0.02);
            let b = ground(DVec2::new(t.stair_x, end), a.y);
            let x = Vec3::X * ROAD_RADIUS as f32;
            self.quad([a - x, a + x, b + x, b - x], ROAD);
            self.ribbon(&[p], ROAD_RADIUS as f32, a.y, ROAD);
        }
    }

    fn site(&mut self, id: &'a str, model: &Model) {
        for section in &model.sections {
            let start = self.vertices.len();
            for &(shape, paint) in &model.pieces[section.range.clone()] {
                match shape {
                    Shape::Triangle(points) => self.triangle(points, paint),
                    Shape::Block {
                        center,
                        axes: [x, y, z],
                    } => self.oriented_block(center, x, y, z, paint),
                }
            }
            self.sections.push(Section {
                id,
                part: section.part,
                range: start..self.vertices.len(),
            });
        }
    }

    pub fn pick(
        world: &'a World,
        camera: Camera,
        pixel: Vec2,
        cutaway: Option<&str>,
        mut nearest: f32,
    ) -> Option<(String, Part)> {
        let (origin, step) = camera.ray(pixel);
        // Model bounds include overhangs and open leaves. Allow for f32
        // rounding of the rendered corners and the triangle depth test,
        // especially far from the origin or with a very wide view.
        let scale = origin.abs().max_element() + step.abs().max_element();
        let ray = Cast {
            start: origin.as_dvec3(),
            delta: step.as_dvec3(),
            half: DVec3::splat(f64::from(16. * f32::EPSILON * scale)),
            limit: f64::from(nearest),
        };
        let mut selected = None;
        // Selection needs neither a GPU nor a route rebuild. Reuse scratch
        // space for the same site triangles used by the colour pass.
        let mut mesh = Self::default();
        // Double-sided ray/triangle intersection. Depth is in the same [0,1]
        // range as the render pass, including the near and far clipping planes.
        for (id, site) in &world.sites {
            if !ray.reaches(site.model.bounds) {
                continue;
            }
            mesh.vertices.clear();
            mesh.sections.clear();
            mesh.site(id, &site.model);
            for section in &mesh.sections {
                if section.part == Part::Roof && Some(section.id) == cutaway {
                    continue;
                }
                for triangle in mesh.vertices[section.range.clone()].as_chunks::<3>().0 {
                    let [a, b, c] = triangle.map(|v| Vec3::from(v.position));
                    let edge = b - a;
                    let cross = step.cross(c - a);
                    let determinant = edge.dot(cross);
                    if determinant.abs() < 1e-7 {
                        continue;
                    }
                    let offset = origin - a;
                    let u = offset.dot(cross) / determinant;
                    if !(0.0..=1.0).contains(&u) {
                        continue;
                    }
                    let perpendicular = offset.cross(edge);
                    let v = step.dot(perpendicular) / determinant;
                    if v < 0. || u + v > 1. {
                        continue;
                    }
                    let depth = (c - a).dot(perpendicular) / determinant;
                    if depth >= 0. && depth < nearest {
                        nearest = depth;
                        selected = Some((id, section.part));
                    }
                }
            }
        }
        selected.map(|(id, part)| (id.clone(), part))
    }

    fn triangle(&mut self, points: [Vec3; 3], paint: Paint) {
        self.vertices.extend(points.map(|v| Vertex {
            position: v.to_array(),
            paint,
        }));
    }

    fn quad(&mut self, [a, b, c, d]: [Vec3; 4], paint: Paint) {
        self.triangle([a, b, c], paint);
        self.triangle([a, c, d], paint);
    }

    fn oriented_block(&mut self, center: Vec3, x: Vec3, y: Vec3, z: Vec3, paint: Paint) {
        for (u, v, axis) in [(x, y, z), (z, y, x), (x, z, y)] {
            for origin in [center + axis, center - axis] {
                self.quad(
                    [
                        origin - u - v,
                        origin + u - v,
                        origin + u + v,
                        origin - u + v,
                    ],
                    paint,
                );
            }
        }
    }

    // Round caps also close the outside of each bend, without changing the route.
    fn ribbon(&mut self, points: &[DVec2], radius: f32, height: f32, paint: Paint) {
        for edge in points.windows(2) {
            let a = ground(edge[0], height);
            let b = ground(edge[1], height);
            let offset = Vec3::Y.cross(b - a).normalize_or_zero() * radius;
            self.quad([a - offset, b - offset, b + offset, a + offset], paint);
        }
        for point in points {
            let c = ground(*point, height);
            let ring = |i: u32| {
                let (sin, cos) = (TAU * i as f32 / 16.).sin_cos();
                c + Vec3::new(cos, 0., sin) * radius
            };
            for i in 0..16 {
                self.triangle([c, ring(i), ring(i + 1)], paint);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Landscape, Recipe};
    use std::sync::Arc;

    #[test]
    fn clipped_picker_matches_exhaustive_site_triangles() {
        let recipe = Recipe {
            seed: 73,
            landscape: Landscape::Hillside,
            ..Recipe::default()
        };
        let world = recipe.build().unwrap();
        let mut reference = recipe.build().unwrap();
        // Keep the triangle and cutaway tests identical, but force every
        // assembly through them on the reference path.
        for site in reference.sites.values_mut() {
            Arc::get_mut(&mut site.model).unwrap().bounds = [DVec3::NEG_INFINITY, DVec3::INFINITY];
        }
        let mut hits = 0;
        for (yaw, tilt, span) in [
            (0., 30., 32.),
            (64., 48., 48.),
            (90., 80., 18.),
            (247., 35., 34.),
        ] {
            let camera = Camera {
                yaw,
                tilt: Some(tilt),
                span,
                ..Camera::default()
            }
            .resolve()
            .unwrap();
            for y in 0..6 {
                for x in 0..10 {
                    let pixel = Vec2::new(48. + x as f32 * 96., 50. + y as f32 * 100.);
                    let (_, depth, _) = camera.terrain(&world, pixel);
                    let cutaway = (x % 2 == 0).then_some("mill");
                    let pick = |w| Mesh::pick(w, camera, pixel, cutaway, depth);
                    let expected = pick(&reference);
                    hits += usize::from(expected.is_some());
                    assert_eq!(pick(&world), expected, "{camera:?} at {pixel}");
                }
            }
        }
        assert!(hits > 30 && hits < 210);
    }
}
