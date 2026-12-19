//! Outdoor props share the site's triangle and block assembly.
use super::{Model, Paint, Part, Site, TIMBER, Vec3, finish, ground};
use crate::{Prop, generate::Stream, spatial::Bounds};
use std::ops::Range;

pub(super) struct TreeRanges {
    pub trunk: Range<usize>,
    pub crown: Range<usize>,
}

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

impl Model {
    pub(super) fn nature(
        &mut self,
        site: &Site,
        prop: Prop,
        crown_rise: f32,
    ) -> Option<TreeRanges> {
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
                m.cluster(
                    &mut roll,
                    c,
                    site.size.x as f32 * 0.5,
                    site.size.y as f32 * 0.5,
                    h * 0.32,
                    paint,
                );
            });
            return None;
        }

        let fir = prop == Prop::Fir;
        let h = if fir { h * 1.33 } else { h };
        // Lift the whole head, not just the leaves. An oak's lowest limb
        // starts one beam radius below its centreline at most.
        let branch = 0.33 * h;
        let radius = width * 0.035;
        let skirt = 0.16;
        let lift = if site.high_crown {
            let lowest = if fir { skirt * h } else { branch - radius };
            (3.4 + crown_rise - lowest).max(0.)
        } else {
            0.
        };
        let base = c + Vec3::Y * lift;
        let trunk = 0.64 * h + lift;
        let mut upright = self.pieces.len()..self.pieces.len();
        self.section(Part::Trunk, |m| {
            m.block(
                c + Vec3::Y * (0.5 * trunk),
                Vec3::new(site.trunk_width(), trunk, site.trunk_width()),
                TIMBER,
            );
            upright.end = m.pieces.len();
            // Limbs pick as timber but belong to the overhead volume.
            if !fir {
                for axis in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
                    let limb = (axis * width + Vec3::Y * h) * 0.12;
                    let side = axis.cross(Vec3::Y) * radius;
                    m.oriented_block(
                        base + Vec3::Y * branch + limb,
                        limb,
                        side,
                        limb.cross(side).normalize() * side.length(),
                        TIMBER,
                    );
                }
            }
        });
        self.section(Part::Foliage, |m| {
            if fir {
                let greens = [
                    [35, 83, 68, finish::FOLIAGE],
                    [52, 105, 78, finish::FOLIAGE],
                    [74, 128, 85, finish::FOLIAGE],
                    [114, 147, 84, finish::FOLIAGE],
                ];
                for (i, paint) in greens.into_iter().enumerate() {
                    let base = base + Vec3::Y * h * (skirt + i as f32 * 0.17);
                    let radius = width * (0.5 - i as f32 * 0.085);
                    let ring = rim(&mut roll, base, radius, radius);
                    for (a, b) in edges(ring) {
                        m.triangle([a, base + Vec3::Y * h * 0.36, b], paint);
                        m.triangle([b, base, a], greens[0]);
                    }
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
                for axis in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
                    let level = 0.42 + roll.pick(5) as f32 * 0.035;
                    let base = base + axis * width * 0.21 + Vec3::Y * h * level;
                    m.cluster(&mut roll, base, width * 0.29, width * 0.29, h * 0.33, shade);
                }
                m.cluster(
                    &mut roll,
                    base + Vec3::Y * h * 0.59,
                    width * 0.38,
                    width * 0.38,
                    h * 0.41,
                    light,
                );
            }
        });
        site.high_crown.then_some(TreeRanges {
            crown: upright.end..self.pieces.len(),
            trunk: upright,
        })
    }

    fn cluster(
        &mut self,
        roll: &mut Stream,
        base: Vec3,
        x: f32,
        z: f32,
        height: f32,
        paint: Paint,
    ) {
        let up = Vec3::Y * height;
        let ring = rim(roll, base + up * 0.34, x, z);
        let shoulder = |p: Vec3| base.lerp(p, 0.72) + up * 0.57;
        for (a, b) in edges(ring) {
            self.triangle([a, base, b], paint);
            self.quad([a, b, shoulder(b), shoulder(a)], paint);
            self.triangle([shoulder(a), shoulder(b), base + up], paint);
        }
    }
}

fn rim(roll: &mut Stream, base: Vec3, x: f32, z: f32) -> [Vec3; 7] {
    let phase = roll.pick(100) as f32 * 0.01;
    std::array::from_fn(|i| {
        let (sin, cos) = ((i as f32 + phase) * std::f32::consts::TAU / 7.).sin_cos();
        base + Vec3::new(x * cos, 0., z * sin) * (0.76 + roll.pick(13) as f32 * 0.02)
    })
}

fn edges(ring: [Vec3; 7]) -> impl Iterator<Item = (Vec3, Vec3)> {
    (0..ring.len()).map(move |i| (ring[i], ring[(i + 1) % ring.len()]))
}
