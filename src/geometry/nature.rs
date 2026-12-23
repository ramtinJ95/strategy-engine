//! Outdoor props share the site's triangle and block assembly.
use super::{Model, Paint, Part, Shape, Site, Vec3, finish, ground};
use crate::{Prop, generate::Stream, spatial::Bounds};
use bytemuck::{Pod, Zeroable};
use std::sync::LazyLock;

impl Site {
    fn tree_width(&self) -> f32 {
        self.size.min_element() as f32
    }

    fn trunk_width(&self) -> f32 {
        self.tree_width() * 0.13
    }

    // Match the exact f32 centre and block half-axes used in the assembly.
    pub(crate) fn trunk(&self) -> Bounds {
        let c = self.center.as_vec2().as_dvec2();
        let half = f64::from(self.trunk_width() * 0.5);
        Bounds {
            min: c - half,
            max: c + half,
        }
    }

    // Both species fit a half-width: the widest oak clusters sit at
    // 0.21 + 0.29 and the bottom fir skirt at 0.5. Round outwards for
    // the f32 additions used to position a cluster and its rim.
    pub(crate) fn crown_envelope(&self) -> Bounds {
        let c = self.center.as_vec2().as_dvec2();
        let width = f64::from(self.tree_width());
        let radius = width * 0.5 + (c.abs().max_element() + width) * 4. * f64::from(f32::EPSILON);
        Bounds {
            min: c - radius,
            max: c + radius,
        }
    }
}

// The vertex pipeline specializes the same constants at creation.
pub(crate) const BEAM_RADIUS: f32 = 0.035;
pub(crate) const MIN_SCALE: f32 = 0.76;
pub(crate) const SCALE_STEP: f32 = 0.02;
pub(crate) const RIM_HEIGHT: f32 = 0.34;
pub(crate) const SHOULDER: f32 = 0.72;
pub(crate) const SHOULDER_RISE: f32 = 0.57;
pub(crate) const SPOKES: usize = 7;
pub(crate) const AXES: [Vec3; 4] = [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z];

// Shared by probes and both vertex passes. A layer picks one rotation
// and seven independent radial scale codes. Never roll or take a sine
// while drawing (or querying) a tree.
pub(crate) static DIRECTIONS: LazyLock<[[f32; 2]; 100 * SPOKES]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let phase = (i / SPOKES) as f32 * 0.01;
        let (sin, cos) =
            (((i % SPOKES) as f32 + phase) * std::f32::consts::TAU / SPOKES as f32).sin_cos();
        [cos, sin]
    })
});

// Point IDs in both species templates: base, tip, seven rim points,
// then seven shoulders on an oak. Preserve triangle order for probe ties.
// The second flag marks a fir's horizontal underside.
pub(crate) fn faces(fir: bool) -> impl Iterator<Item = ([usize; 3], bool)> {
    static SKIRT: LazyLock<[[usize; 3]; 14]> = LazyLock::new(|| {
        std::array::from_fn(|i| {
            let (a, b) = edge(i / 2);
            [[a, 1, b], [b, 0, a]][i % 2]
        })
    });
    static CLUSTER: LazyLock<[[usize; 3]; 28]> = LazyLock::new(|| {
        std::array::from_fn(|i| {
            let (a, b) = edge(i / 4);
            [
                [a, 0, b],
                [a, b, b + SPOKES],
                [a, b + SPOKES, a + SPOKES],
                [a + SPOKES, b + SPOKES, 1],
            ][i % 4]
        })
    });
    fn edge(i: usize) -> (usize, usize) {
        (2 + i, 2 + (i + 1) % SPOKES)
    }
    let indices = if fir {
        SKIRT.as_slice()
    } else {
        CLUSTER.as_slice()
    };
    indices.iter().map(move |&face| (face, fir && face[1] == 0))
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct Layer {
    base: [f32; 3],
    radius: f32,
    height: f32,
    phase: u32,
    scales: u32,
    paint: Paint,
}

impl Layer {
    fn new(roll: &mut Stream, base: Vec3, radius: f32, height: f32, paint: Paint) -> Self {
        Self {
            base: base.to_array(),
            radius,
            height,
            phase: roll.pick(100),
            scales: (0..SPOKES).fold(0, |bits, i| bits | (roll.pick(13) << (4 * i))),
            paint,
        }
    }

    fn points(&self, fir: bool, depth: f32, elevation: f32) -> [Vec3; 16] {
        let base = Vec3::from(self.base);
        let up = Vec3::Y * self.height;
        let rim = if fir { base } else { base + up * RIM_HEIGHT };
        let mut points = [Vec3::ZERO; 16];
        points[0] = base;
        points[1] = base + up;
        for i in 0..SPOKES {
            let [cos, sin] = DIRECTIONS[self.phase as usize * SPOKES + i];
            let scale = MIN_SCALE + ((self.scales >> (4 * i)) & 15) as f32 * SCALE_STEP;
            let p = rim + Vec3::new(self.radius * cos, 0., depth * sin) * scale;
            points[2 + i] = p;
            if !fir {
                points[2 + SPOKES + i] = base.lerp(p, SHOULDER) + up * SHOULDER_RISE;
            }
        }
        for p in &mut points {
            p.y += elevation;
        }
        points
    }
}

// The complete per-tree deformation, also the immutable instance stream.
// Keep the original f32 evaluation order, including terrain translation
// last. No tree owns an expanded mesh or a list of collision triangles.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct Tree {
    // trunk centre and half-width
    root: [f32; 4],
    // trunk half-height, limb centre Y, limb half-run and half-rise
    branch: [f32; 4],
    // in-plane perpendicular, beam radius and terrain translation
    normal: [f32; 4],
    layers: [Layer; 5],
}

impl Tree {
    // The projected detail test uses the same dimensions as the geometry.
    pub(crate) fn detail_radius(&self) -> f32 {
        if self.fir() {
            self.layers[0].radius
        } else {
            self.normal[2]
        }
    }

    pub fn fir(&self) -> bool {
        self.layers[4].radius == 0.
    }

    pub(super) fn trunk(&self) -> Shape {
        let [x, y, z, r] = self.root;
        Shape::Block {
            center: Vec3::new(x, y, z),
            axes: [Vec3::X * r, Vec3::Y * self.branch[0], Vec3::Z * r],
        }
    }

    pub(super) fn limbs(&self) -> impl Iterator<Item = Shape> {
        let [x, _, z, _] = self.root;
        let [_, y, run, rise] = self.branch;
        let [nx, ny, r, _] = self.normal;
        AXES.into_iter()
            .take(if self.fir() { 0 } else { 4 })
            .map(move |d| Shape::Block {
                center: Vec3::new(x, y, z) + d * run,
                axes: [
                    d * run + Vec3::Y * rise,
                    d.cross(Vec3::Y) * r,
                    d * nx + Vec3::Y * ny,
                ],
            })
    }

    pub(super) fn foliage(&self) -> impl Iterator<Item = (Shape, Paint)> {
        let fir = self.fir();
        self.layers
            .iter()
            .take(if fir { 4 } else { 5 })
            .flat_map(move |layer| {
                let p = layer.points(fir, layer.radius, self.normal[3]);
                faces(fir).map(move |(face, bottom)| {
                    let paint = if bottom {
                        self.layers[0].paint
                    } else {
                        layer.paint
                    };
                    (Shape::Triangle(face.map(|i| p[i])), paint)
                })
            })
    }
}

impl Tree {
    /// Each layer of the crown as one closed body, and its finish.
    pub(super) fn crown_layers(&self) -> impl Iterator<Item = (Vec<Shape>, u8)> {
        let faces = if self.fir() { 2 * SPOKES } else { 4 * SPOKES };
        let mut leaves = self.foliage().peekable();
        std::iter::from_fn(move || {
            let code = leaves.peek()?.1[3];
            Some((leaves.by_ref().take(faces).map(|(s, _)| s).collect(), code))
        })
    }
}

impl Model {
    pub(super) fn nature(&mut self, site: &Site, prop: Prop, crown_rise: f32, elevation: f32) {
        let c = ground(site.center, 0.);
        let width = site.tree_width();
        let mut roll = Stream::new(site.asset_seed.unwrap_or(0), 0);
        let h = width * (1.32 + roll.pick(8) as f32 * 0.08);
        if prop == Prop::Boulder {
            let paint = [
                [139, 128, 112, finish::ROCK],
                [151, 148, 127, finish::ROCK],
                [107, 111, 106, finish::ROCK],
            ][roll.pick(3) as usize];
            self.section(Part::Rock, |m| {
                let layer = Layer::new(&mut roll, c, site.size.x as f32 * 0.5, h * 0.32, paint);
                let points = layer.points(false, site.size.y as f32 * 0.5, 0.);
                for (face, _) in faces(false) {
                    m.triangle(face.map(|i| points[i]), paint);
                }
            });

            return;
        }
        let fir = prop == Prop::Fir;
        let h = if fir { h * 1.33 } else { h };
        // Lift the whole head, not just the leaves. An oak's lowest limb
        // starts one beam radius below its centreline at most.
        let branch = 0.33 * h;
        let radius = width * BEAM_RADIUS;
        let skirt = 0.16;
        let lift = if site.high_crown {
            let lowest = if fir { skirt * h } else { branch - radius };
            (3.4 + crown_rise - lowest).max(0.)
        } else {
            0.
        };
        let base = c + Vec3::Y * lift;
        let trunk = 0.64 * h + lift;

        let mut layers = [Layer::default(); 5];
        if fir {
            let greens = [
                [35, 83, 68, finish::FOLIAGE],
                [52, 105, 78, finish::FOLIAGE],
                [74, 128, 85, finish::FOLIAGE],
                [114, 147, 84, finish::FOLIAGE],
            ];

            for (i, paint) in greens.into_iter().enumerate() {
                let base = base + Vec3::Y * h * (skirt + i as f32 * 0.17);
                layers[i] = Layer::new(
                    &mut roll,
                    base,
                    width * (0.5 - i as f32 * 0.085),
                    h * 0.36,
                    paint,
                );
            }
        } else {
            let [shade, light] = [
                [
                    [82, 122, 49, finish::FOLIAGE],
                    [138, 161, 61, finish::FOLIAGE],
                ],
                [
                    [66, 111, 55, finish::FOLIAGE],
                    [104, 151, 63, finish::FOLIAGE],
                ],
                [
                    [112, 130, 45, finish::FOLIAGE],
                    [169, 166, 58, finish::FOLIAGE],
                ],
            ][roll.pick(3) as usize];

            for (i, axis) in AXES.into_iter().enumerate() {
                let level = 0.42 + roll.pick(5) as f32 * 0.035;
                let base = base + axis * width * 0.21 + Vec3::Y * h * level;
                layers[i] = Layer::new(&mut roll, base, width * 0.29, h * 0.33, shade);
            }
            layers[4] = Layer::new(
                &mut roll,
                base + Vec3::Y * h * 0.59,
                width * 0.38,
                h * 0.41,
                light,
            );
        }
        let limb = (Vec3::X * width + Vec3::Y * h) * 0.12;
        let side = Vec3::Z * radius;
        let normal = limb.cross(side).normalize() * side.length();
        let tree = Tree {
            root: [c.x, 0.5 * trunk + elevation, c.z, site.trunk_width() * 0.5],
            branch: [
                0.5 * trunk,
                base.y + branch + limb.y + elevation,
                limb.x,
                limb.y,
            ],
            normal: [normal.x, normal.y, radius, elevation],
            layers,
        };
        self.form = Some(Box::new(tree));
    }
}
