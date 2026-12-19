//! Small procedural models for inspecting actual footprints and entrances.
mod house;

use super::Camera;
use crate::{
    Part, Site, Snapshot, World,
    routes::{PATH_RADIUS, ROAD_RADIUS},
};
use bytemuck::{Pod, Zeroable};
use glam::{DVec2, Vec2, Vec3};
use std::f32::consts::TAU;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Vertex {
    position: [f32; 3],
    paint: [u8; 4],
}

// sRGB pigments; fourth byte selects the surface pattern in settlement.wgsl.
type Paint = [u8; 4];
const GRASS: Paint = [126, 151, 92, 1];
const ROAD: Paint = [186, 139, 88, 2];
const PATH: Paint = [225, 185, 124, 2];
const ROOFS: [Paint; 3] = [[138, 82, 56, 3], [77, 99, 125, 3], [173, 73, 42, 3]];
const STONE: Paint = [154, 147, 132, 4];
const TIMBER: Paint = [91, 56, 42, 0];
const LIME: Paint = [238, 210, 164, 0];

fn ground(p: DVec2, elevation: f32) -> Vec3 {
    Vec3::new(p.x as f32, elevation, p.y as f32)
}

pub(super) struct Section<'a> {
    pub id: &'a str,
    pub part: Part,
    pub range: std::ops::Range<usize>,
}

#[derive(Default)]
pub(super) struct Mesh<'a> {
    pub vertices: Vec<Vertex>,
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
        for road in scene.roads() {
            mesh.ribbon(road, ROAD_RADIUS as f32, 0.02, ROAD);
        }
        for path in scene.paths.values().flatten() {
            mesh.ribbon(path, PATH_RADIUS as f32, 0.012, PATH);
        }
        for (id, site) in &scene.world.sites {
            mesh.site(id, site);
        }
        mesh
    }

    fn section(&mut self, id: &'a str, part: Part, emit: impl FnOnce(&mut Self)) {
        let start = self.vertices.len();
        emit(self);
        self.sections.push(Section {
            id,
            part,
            range: start..self.vertices.len(),
        });
    }

    fn site(&mut self, id: &'a str, site: &Site) {
        if let Some((door, _)) = site.entrance() {
            // Inserting another site must not recolour existing roofs.
            let variant = id.bytes().map(usize::from).sum::<usize>() % ROOFS.len();
            self.house(id, site, ground(door, 0.), ROOFS[variant]);
        } else {
            self.section(id, Part::Basin, |m| m.basin(site));
        }
    }

    pub fn pick(
        world: &'a World,
        camera: Camera,
        pixel: Vec2,
        cutaway: Option<&str>,
    ) -> Option<(String, Part)> {
        let (origin, step) = camera.ray(pixel);
        let mut nearest = 1.;
        let mut selected = None;
        // Selection needs neither a GPU nor a route rebuild. Reuse scratch
        // space for the same site triangles used by the colour pass.
        let mut mesh = Self::default();
        // Double-sided ray/triangle intersection. Depth is in the same [0,1]
        // range as the render pass, including the near and far clipping planes.
        for (id, site) in &world.sites {
            mesh.vertices.clear();
            mesh.sections.clear();
            mesh.site(id, site);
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

    fn block(&mut self, center: Vec3, size: Vec3, paint: Paint) {
        let d = size * 0.5;
        let x = Vec3::X * d.x;
        let y = Vec3::Y * d.y;
        let z = Vec3::Z * d.z;
        self.oriented_block(center, x, y, z, paint);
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

    fn basin(&mut self, site: &Site) {
        let c = ground(site.center, 0.);
        let w = site.size.x as f32;
        let d = site.size.y as f32;
        self.block(c + Vec3::Y * 0.35, Vec3::new(w, 0.7, d), STONE);
        self.block(
            c + Vec3::Y * 0.71,
            Vec3::new(w - 0.36, 0.04, d - 0.36),
            [65, 157, 167, 6],
        );
        for sign in [-1., 1.] {
            self.block(
                c + Vec3::Y * 0.76 + Vec3::X * sign * (w - 0.18) * 0.5,
                Vec3::new(0.18, 0.12, d),
                STONE,
            );
            self.block(
                c + Vec3::Y * 0.76 + Vec3::Z * sign * (d - 0.18) * 0.5,
                Vec3::new(w - 0.36, 0.12, 0.18),
                STONE,
            );
        }
        self.block(c + Vec3::Y, Vec3::new(0.48, 1., 0.48), STONE);
        self.block(c + Vec3::Y * 1.5, Vec3::new(0.82, 0.18, 0.82), STONE);
    }
}
