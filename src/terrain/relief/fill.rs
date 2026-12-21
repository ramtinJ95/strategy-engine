use super::{Cast, Field, World};
use crate::spatial::Bounds;
use glam::{DVec2, DVec3, Vec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Opposite corners [x,z] on the metre grid. Taper along Z from
/// native ground at the toe; the last two metres are level.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fill {
    /// West corner of the native end.
    pub toe: [i32; 2],
    /// East corner of the retained end (north or south).
    pub end: [i32; 2],
    /// Absolute elevation in metres. No cuts; at most 2 m above native ground.
    pub top: f64,
}

impl Fill {
    pub(crate) fn normalize_top(&mut self) {
        if self.top == 0. {
            self.top = 0.; // Store both signs of zero as +0.
        }
    }

    pub(super) fn at_cell(fills: &[Self], nw: DVec2) -> Option<Self> {
        fills
            .iter()
            .copied()
            .find(|f| f.bounds().contains(nw + 0.5))
    }

    // The toe is continuous with the native bed. Only the other
    // three edges require retaining walls and full-width setbacks.
    fn walls(self) -> [(DVec2, DVec2); 3] {
        let a = DVec2::from(self.toe.map(f64::from));
        let c = DVec2::from(self.end.map(f64::from));
        let b = DVec2::new(a.x, c.y);
        let d = DVec2::new(c.x, a.y);
        [(a, b), (b, c), (c, d)]
    }

    pub(crate) fn crosses(self, a: DVec2, b: DVec2, radius: f64) -> bool {
        // A body on top can use the full width right up to a wall.
        // On the low side even tangency can stop it at tick zero.
        let flat = |p: DVec2| DVec3::new(p.x, 0., p.y);
        let body = Cast::segment(flat(a), flat(b), flat(DVec2::splat(2. * radius)));
        let bounds = self.bounds();
        self.walls().into_iter().any(|(p, q)| {
            let axis = usize::from(p.y == q.y);
            let inside = if p[axis] == bounds.min[axis] {
                a[axis].min(b[axis]) >= p[axis] + radius
            } else {
                a[axis].max(b[axis]) <= p[axis] - radius
            };
            !inside && body.reaches([flat(p.min(q)), flat(p.max(q))])
        })
    }

    // The internal seam with the taper isn't a rim. Compare against
    // integer endpoints, not a rounded distance from the far edge.
    fn lip_rim(self, aim: DVec3) -> bool {
        let [west, toe] = self.toe;
        let [east, end] = self.end;
        let start = end + 2 * (toe - end).signum();
        aim.y == self.top
            && (f64::from(west)..=f64::from(east)).contains(&aim.x)
            && (f64::from(start.min(end))..=f64::from(start.max(end))).contains(&aim.z)
            && (aim.x == f64::from(west) || aim.x == f64::from(east) || aim.z == f64::from(end))
    }

    pub(super) fn height(self, field: &Field, p: DVec2) -> f64 {
        // Even a constant triangle can gain an ULP in a weighted sum.
        if (p.y - f64::from(self.end[1])).abs() <= 2. {
            return self.top;
        }
        let (indices, weights) = field.grid.facet(p);
        let [a, b, c] = indices.map(|i| self.vertex(field, field.grid.vertex(i).as_dvec3().xz()).y);
        a * weights[0] + b * weights[1] + c * weights[2]
    }

    pub(crate) fn envelope(self, field: &Field) -> [DVec3; 2] {
        let b = self.bounds();
        [
            DVec3::new(b.min.x, 0., b.min.y),
            // Enclose the actual f32 faces even if the top rounds upward.
            DVec3::new(
                b.max.x,
                f64::from(field.plan.peak.max(self.top as f32)),
                b.max.y,
            ),
        ]
    }

    // Shared by rendering, rain, picking and swept contact. The lattice
    // under the fill is unchanged, including the cell outside each wall.
    pub(crate) fn faces(self, field: &Field) -> impl Iterator<Item = ([Vec3; 3], bool)> + '_ {
        let b = self.bounds();
        let top = (b.min.y as i32..b.max.y as i32).flat_map(move |z| {
            (self.toe[0]..self.end[0]).flat_map(move |x| {
                let p = DVec2::new(x.into(), z.into());
                let [nw, ne, se, sw] = field.cell(p, Some(self));
                [[nw, ne, se], [nw, se, sw]].map(|tri| (tri.map(|v| v.as_vec3()), false))
            })
        });
        let sides = self.walls().into_iter().flat_map(move |(a, b)| {
            let step = (b - a).clamp(-DVec2::ONE, DVec2::ONE);
            (0..(b - a).abs().max_element() as i32).flat_map(move |i| {
                let p = a + step * f64::from(i);
                let [u, v] = [p, p + step].map(|q| self.vertex(field, q).as_vec3());
                let l = u.with_y(field.native(p) as f32);
                let r = v.with_y(field.native(p + step) as f32);
                [[u, l, v], [r, v, l]]
                    .into_iter()
                    .filter(|[a, b, _]| a != b)
                    .map(|tri| (tri, true))
            })
        });
        top.chain(sides)
    }

    pub(crate) fn bounds(self) -> Bounds {
        Bounds::segment(
            self.toe.map(f64::from).into(),
            self.end.map(f64::from).into(),
        )
    }

    // One metre stations on each X rail. Do not extrapolate or
    // reconstruct the flat lip: its authored elevation is exact.
    fn vertex(self, field: &Field, p: DVec2) -> DVec3 {
        let toe = DVec2::new(p.x, self.toe[1].into());
        let length = (f64::from(self.end[1]) - toe.y).abs() - 2.;
        let run = (p.y - toe.y).abs();
        let y = if run >= length {
            self.top
        } else {
            let start = field.native(toe);
            start + (self.top - start) * (run / length)
        };
        DVec3::new(p.x, y, p.y)
    }
}

impl Field {
    pub(super) fn cell(&self, p: DVec2, fill: Option<Fill>) -> [DVec3; 4] {
        [p, p + DVec2::X, p + 1., p + DVec2::Y].map(|q| match fill {
            Some(f) => f.vertex(self, q),
            None => DVec3::new(q.x, self.native(q), q.y),
        })
    }

    pub(in crate::terrain) fn lip_at(&self, aim: DVec3) -> Option<&Fill> {
        self.fills.iter().find(|f| f.lip_rim(aim))
    }

    pub(crate) fn hit(&self, cast: Cast, aim: Option<DVec3>) -> Option<f64> {
        // A camera's aim is exactly at t=1, even if the f32 lip rounds
        // down and the ray leaves the footprint before reaching its mesh.
        let rim = aim.filter(|&p| self.lip_at(p).is_some());
        let bed = self.grid.exposed_hit(cast, &self.fills, rim);
        let fills = self
            .fills
            .iter()
            .filter(|f| cast.reaches(f.envelope(self)))
            .flat_map(|f| {
                // Compare against the same corner in the drawn mesh.
                // Keep the original f64 aim for the winning point.
                let corner = rim
                    .filter(|&p| f.lip_rim(p))
                    .map(|p| p.with_y(f64::from(f.top as f32)));
                f.faces(self)
                    .filter_map(move |(face, _)| super::face_hit(cast, face, corner))
            });
        bed.map(|(t, _, _)| t)
            .into_iter()
            .chain(fills)
            .chain(rim.map(|_| 1.))
            .min_by(f64::total_cmp)
    }

    pub(super) fn check_fills(&mut self, world: &World, wet: bool) -> Result<(), &'static str> {
        if self.fills.len() > 16 {
            return Err("at most 16 retained fills per resident map");
        }
        for i in 0..self.fills.len() {
            self.fills[i].normalize_top();
            let fill = self.fills[i];
            if wet {
                return Err("retained fill requires dry relief");
            }
            let b = fill.bounds();
            let size = b.max - b.min;
            let in_band = self
                .plan
                .bands(0.)
                .iter()
                .any(|band| band.contains(b.min) && band.contains(b.max));
            // A map starts with a fresh world. A relief edit reuses
            // the already validated rectangles on the previous field.
            if !in_band && world.relief.is_some() {
                return Err("relief change leaves a retained fill outside its band");
            }
            if fill.toe[0] >= fill.end[0]
                || !(2.0..=16.).contains(&size.x)
                || !(3.0..=64.).contains(&size.y)
                || !fill.top.is_finite()
                || !in_band
            {
                return Err(
                    "fill needs a 2..16 m eastward width and 3..64 m length in one relief band",
                );
            }
            if self.fills[..i]
                .iter()
                .any(|other| other.bounds().overlaps(b))
                || world.spans.iter().any(|(id, span)| {
                    span.base(world.spans.links(id))
                        .any(|base| base.overlaps(b))
                })
            {
                return Err("retained fill intersects a structure");
            }
            // Native and finished surfaces share the same diagonal:
            // their difference is affine on each triangle. No interior
            // sample can exceed the extrema at its three vertices.
            for x in fill.toe[0]..=fill.end[0] {
                for z in b.min.y as i32..=b.max.y as i32 {
                    let p = DVec2::new(x.into(), z.into());
                    let native = self.native(p);
                    let y = fill.vertex(self, p).y;
                    if y < native {
                        return Err("retained fill would cut native ground");
                    }
                    // Dry native heights are nonnegative, so a top at or
                    // below 2 m always fits. Subtract from the higher
                    // value: y - 2 is exact for 2 <= y <= 2^53.
                    debug_assert!(native >= 0.);
                    if y > 2. && y - 2. > native {
                        return Err("retained fill exceeds 2 m above native ground");
                    }
                }
            }
        }
        Ok(())
    }
}

#[test]
fn retained_fill_walk_does_not_allocate_on_tick() {
    use crate::{Command, Session, test_alloc::ALLOCATIONS};
    let mut session = Session::default();
    for line in include_str!("../../../scenes/dry-landing.jsonl")
        .lines()
        .take(4)
    {
        session
            .execute(serde_json::from_str(line).unwrap())
            .unwrap();
    }
    let before = ALLOCATIONS.get();
    for _ in 0..242 {
        session.execute(Command::Step { ticks: 1 }).unwrap();
    }
    assert_eq!(ALLOCATIONS.get(), before);
    assert_eq!(session.motion().unwrap().tick, 242);
}
