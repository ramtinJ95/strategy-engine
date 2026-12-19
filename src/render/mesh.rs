//! Small procedural models for inspecting actual footprints and entrances.
use super::Camera;
use crate::{
    Site, Snapshot, World,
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

#[derive(Default)]
pub(super) struct Mesh {
    pub vertices: Vec<Vertex>,
}

impl Mesh {
    pub fn from_snapshot(scene: &Snapshot<'_>) -> Self {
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

    fn site(&mut self, id: &str, site: &Site) {
        if let Some((door, _)) = site.entrance() {
            // Inserting another site must not recolour existing roofs.
            let variant = id.bytes().map(usize::from).sum::<usize>() % ROOFS.len();
            self.house(site, ground(door, 0.), ROOFS[variant]);
        } else {
            self.basin(site);
        }
    }

    pub fn pick(world: &World, camera: Camera, pixel: Vec2) -> Option<String> {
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
            mesh.site(id, site);
            for triangle in mesh.vertices.as_chunks::<3>().0 {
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
                    selected = Some(id);
                }
            }
        }
        selected.cloned()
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

    fn house(&mut self, site: &Site, door: Vec3, tile: Paint) {
        let c = ground(site.center, 0.);
        let w = site.size.x as f32;
        let d = site.size.y as f32;
        let up = Vec3::Y;
        let wall = site.wall_height.unwrap_or(3.);
        let eaves = c + wall * up;
        self.block(c + wall * 0.5 * up, Vec3::new(w, wall, d), LIME);
        self.block(c + 0.22 * up, Vec3::new(w + 0.09, 0.44, d + 0.09), STONE);
        self.block(
            eaves - 0.18 * up,
            Vec3::new(w + 0.12, 0.18, d + 0.12),
            TIMBER,
        );
        let rise = site.rise();
        let ridge = eaves + up * rise;
        let x = Vec3::X * (w * 0.5 + 0.23);
        for sign in [-1., 1.] {
            let edge = eaves + Vec3::Z * sign * (d * 0.5 + 0.25) - up * 0.15;
            self.quad([ridge - x, ridge + x, edge + x, edge - x], tile);
            self.block(edge, Vec3::new(w + 0.52, 0.16, 0.15), TIMBER);
            let end = eaves + Vec3::X * sign * w * 0.5;
            self.triangle(
                [
                    end - up * 0.15 - Vec3::Z * (d * 0.5 + 0.25),
                    end - up * 0.15 + Vec3::Z * (d * 0.5 + 0.25),
                    end + up * rise,
                ],
                LIME,
            );
            self.block(end + up * rise * 0.5, Vec3::new(0.13, rise, 0.14), TIMBER);
            for z in [-1., 1.] {
                let tip = end + Vec3::X * sign * 0.025 + up * rise;
                let base = tip + Vec3::Z * z * (d * 0.5 + 0.25) - up * (rise + 0.15);
                self.quad([base, tip, tip - up * 0.17, base - up * 0.17], TIMBER);
            }
        }
        self.block(ridge, Vec3::new(w + 0.5, 0.16, 0.21), TIMBER);
        if w >= 3. && d >= 3. {
            let chimney = ridge + Vec3::new(w * 0.28, 0., -0.54);
            self.block(chimney, Vec3::new(0.62, 2., 0.64), STONE);
            self.block(chimney + up, Vec3::new(0.76, 0.16, 0.78), TIMBER);
        }

        // Fit timber bays to the facade and reserve the actual entrance, on any side.
        for n in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
            let tangent = up.cross(n);
            let (length, depth) = if n.x == 0. { (w, d) } else { (d, w) };
            let face = c + n * depth * 0.5;
            let has_door = (door - c).dot(n) > 0.;
            let size = |width, height, thickness| {
                tangent.abs() * width + up * height + n.abs() * thickness
            };
            let bays = ((length / 2.).round() as u32).clamp(1, 11) | 1;
            let spacing = length / bays as f32;
            for i in 0..=bays {
                let base = face + tangent * (i as f32 * spacing - length * 0.5);
                self.block(base + up * (wall * 0.5), size(0.13, wall, 0.13), TIMBER);
                if i == bays {
                    break;
                }
                let middle = base + tangent * spacing * 0.5;
                let width = spacing.min(1.6) * 0.68;
                if has_door && i == bays / 2 {
                    self.block(
                        door + up * 1.12 + n * 0.07,
                        size(width + 0.18, 2.24, 0.16),
                        TIMBER,
                    );
                    self.block(
                        door + up * 1.04 + n * 0.16,
                        size(width, 2.08, 0.04),
                        [159, 89, 43, 5],
                    );
                    for y in [0.48, 1.81] {
                        self.block(door + up * y + n * 0.19, size(width, 0.1, 0.04), TIMBER);
                    }
                    self.block(
                        door + up * 1.14 + n * 0.23 + tangent * width * 0.3,
                        size(0.1, 0.11, 0.13),
                        [225, 169, 66, 0],
                    );
                    self.block(
                        door + up * 0.09 + n * 0.29,
                        size(width + 0.25, 0.18, 0.46),
                        STONE,
                    );
                } else if spacing > 1. {
                    let pane = middle + up * 1.65;
                    self.block(pane, size(0.78, 1.14, 0.12), TIMBER);
                    self.block(pane + n * 0.07, size(0.61, 0.94, 0.04), [66, 83, 86, 0]);
                    self.block(pane + n * 0.1, size(0.06, 1., 0.06), TIMBER);
                    self.block(pane + n * 0.1, size(0.72, 0.07, 0.06), TIMBER);
                    self.block(pane + n * 0.09 - up * 0.55, size(0.94, 0.11, 0.29), TIMBER);
                }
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
