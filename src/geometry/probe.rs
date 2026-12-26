//! Continuous sweeps against the same solids and roof panels as the renderer.
//! No route graph, camera visibility or graphics adapter is involved.
use super::Shape;
use crate::{Part, World};
use glam::{DVec2, DVec3};
use serde::{Deserialize, Serialize};

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Hit {
    pub site: String,
    pub part: Part,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    /// Centre of the moving box (or point on the rain ray) at first contact.
    pub position: DVec3,
    pub distance: f64,
}

crate::state::state!(plain Hit);
crate::fingerprint::record!(Hit: site, part, level, position, distance);

#[derive(Debug, Serialize)]
pub struct Doorway {
    pub from: DVec3,
    pub to: DVec3,
    pub size: DVec3,
    pub hit: Option<Hit>,
    pub sample: DVec3,
    pub vertical: Option<Hit>,
    pub driven: Option<Hit>,
}

#[derive(Clone, Copy)]
pub(crate) struct Cast {
    pub(crate) start: DVec3,
    pub(crate) delta: DVec3,
    pub(crate) half: DVec3,
    pub(crate) limit: f64,
    /// Which way the box's x side runs on the ground.
    pub(crate) along: DVec2,
}

pub(crate) fn point(p: [f64; 3]) -> Result<DVec3, String> {
    let v = DVec3::from(p);
    if !v.is_finite() || v.abs().max_element() > 20_000. {
        return Err("probe coordinates must be within +/-20000 m".into());
    }
    Ok(v)
}

impl Cast {
    pub(crate) fn checked(from: [f64; 3], to: [f64; 3], size: [f64; 3]) -> Result<Self, String> {
        if !size.iter().all(|n| (0.01..=100.).contains(n)) {
            return Err("sweep dimensions must be 0.01..100 m".into());
        }
        Ok(Self::segment(point(from)?, point(to)?, size.into()))
    }

    pub(crate) fn segment(from: DVec3, to: DVec3, size: DVec3) -> Self {
        Self {
            start: from,
            delta: to - from,
            half: size * 0.5,
            limit: 1.,
            along: DVec2::X,
        }
    }

    pub(crate) fn rain(point: DVec3, drift: DVec3) -> Self {
        // Trace upstream. One unit of time is one metre of vertical rise.
        Self {
            start: point,
            delta: DVec3::Y - drift,
            half: DVec3::ZERO,
            limit: f64::INFINITY,
            along: DVec2::X,
        }
    }

    // Clip to the interval in which the cast overlaps all three slabs
    // simultaneously. A long diagonal camera ray can span the whole map
    // on each axis separately but pass through just one terrain tile.
    pub(crate) fn interval(self, bounds: [DVec3; 2]) -> Option<(f64, f64)> {
        self.clip(bounds, 0., self.limit)
    }

    // Test a single instant in the original cast's coordinates. Rebuilding
    // the box at the rounded hit position can lose a simultaneous contact.
    pub(crate) fn touches_at(self, bounds: [DVec3; 2], time: f64) -> bool {
        self.clip(bounds, time, time).is_some()
    }

    fn clip(self, [lo, hi]: [DVec3; 2], mut enter: f64, mut exit: f64) -> Option<(f64, f64)> {
        let lo = lo - self.half;
        let hi = hi + self.half;
        for axis in 0..3 {
            let origin = self.start[axis];
            let delta = self.delta[axis];
            if delta == 0. {
                if !(lo[axis]..=hi[axis]).contains(&origin) {
                    return None;
                }
            } else {
                let a = (lo[axis] - origin) / delta;
                let b = (hi[axis] - origin) / delta;
                enter = enter.max(a.min(b));
                exit = exit.min(a.max(b));
                if enter > exit {
                    return None;
                }
            }
        }
        Some((enter, exit))
    }

    pub(crate) fn entry(self, bounds: [DVec3; 2]) -> Option<f64> {
        self.interval(bounds).map(|(enter, _)| enter)
    }

    /// The box as `site` meets it: square to the plot, however it stands.
    /// A door is then as wide to a carrier at any angle as it is upright.
    pub(crate) fn square_to(mut self, site: &crate::Site) -> Self {
        self.along = site.frame().turn(DVec2::X);
        self
    }

    /// Room for the box turned to any angle.
    pub(crate) fn any_way(mut self) -> Self {
        let reach = self.half.x.hypot(self.half.z);
        (self.half.x, self.half.z) = (reach, reach);
        self
    }

    pub(crate) fn broad_phase(mut self) -> Self {
        // Conservative relative to the nanometre tolerance in contact().
        self.half += DVec3::splat(1e-8);
        self
    }

    pub(crate) fn reaches(self, bounds: [DVec3; 2]) -> bool {
        self.broad_phase().entry(bounds).is_some()
    }

    // Swept separating-axis test. On each axis, clip the time interval
    // to when the projected box and obstacle overlap. The intersection
    // covers the full motion, including thin walls between the endpoints.
    pub(crate) fn contact(self, shape: Shape) -> Option<f64> {
        let mut enter = 0.0_f64;
        let mut leave = self.limit;
        let upright = self.along == DVec2::X;
        let flat = |v: DVec2| DVec3::new(v.x, 0., v.y);
        let axes = [flat(self.along), DVec3::Y, flat(self.along.perp())];
        let mut clip = |axis: DVec3, min: f64, max: f64| {
            // A point crosses a thin roof at one instant. Parallel axes can
            // round that instant in opposite directions, leaving false holes.
            // Expand by a nanometre in world units, not a fraction of travel.
            let spread = if upright {
                axis
            } else {
                DVec3::from(axes.map(|a| axis.dot(a)))
            };
            let radius = spread.abs().dot(self.half) + 1e-9 * axis.length();
            let speed = axis.dot(self.delta);
            let (low, high) = (min - radius, max + radius);
            if speed == 0. {
                return low <= 0. && high >= 0.;
            }
            let (a, b) = (low / speed, high / speed);
            enter = enter.max(a.min(b));
            leave = leave.min(a.max(b));
            enter <= leave
        };
        let overlaps = match shape {
            Shape::Block {
                center,
                axes: half_axes,
            } => {
                let offset = center.as_dvec3() - self.start;
                let [x, y, z] = half_axes.map(|v| v.as_dvec3());
                let mut test = |axis: DVec3| {
                    let mid = axis.dot(offset);
                    let r = axis.dot(x).abs() + axis.dot(y).abs() + axis.dot(z).abs();
                    clip(axis, mid - r, mid + r)
                };
                // Most blocks rotate around one world axis: Y for hinges and
                // walls, X or Z for upright sails and braces. Then the common
                // axis makes edge crosses redundant. The sloping parts of a
                // building that stands turned share none, nor does rubble.
                let shared = upright
                    && [x, y, z]
                        .iter()
                        .any(|a| a.to_array().into_iter().filter(|v| *v != 0.).count() == 1);
                axes.into_iter().all(&mut test)
                    && [x, y, z].into_iter().all(&mut test)
                    && (shared
                        || [x, y, z]
                            .into_iter()
                            .all(|edge| axes.into_iter().all(|axis| test(edge.cross(axis)))))
            }
            Shape::Triangle(points) => {
                let [a, b, c] = points.map(|p| p.as_dvec3() - self.start);
                let mut test = |axis: DVec3| {
                    let dots = DVec3::new(axis.dot(a), axis.dot(b), axis.dot(c));
                    clip(axis, dots.min_element(), dots.max_element())
                };
                axes.into_iter().all(&mut test)
                    && test((b - a).cross(c - a))
                    && [b - a, c - b, a - c]
                        .into_iter()
                        .all(|edge| axes.into_iter().all(|axis| test(edge.cross(axis))))
            }
        };
        overlaps.then_some(enter)
    }
}

impl Cast {
    /// The stretch a point travels between first and last meeting one closed
    /// body, in the cast's own time and past both its ends.
    pub(crate) fn through(self, body: &[Shape]) -> Option<[f64; 2]> {
        let mut span = [f64::INFINITY, f64::NEG_INFINITY];
        for shape in body {
            let [enter, leave] = match *shape {
                Shape::Block { center, axes } => {
                    let mut span = [f64::NEG_INFINITY, f64::INFINITY];
                    let offset = center.as_dvec3() - self.start;
                    for axis in axes.map(|a| a.as_dvec3()) {
                        let (mid, half) = (axis.dot(offset), axis.length_squared());
                        let speed = axis.dot(self.delta);
                        if speed == 0. {
                            if mid.abs() > half {
                                span = [f64::INFINITY, f64::NEG_INFINITY];
                            }
                            continue;
                        }
                        let [a, b] = [(mid - half) / speed, (mid + half) / speed];
                        span = [span[0].max(a.min(b)), span[1].min(a.max(b))];
                    }
                    span
                }
                Shape::Triangle(points) => {
                    let [a, b, c] = points.map(|p| p.as_dvec3());
                    let (u, v) = (b - a, c - a);
                    let across = self.delta.cross(v);
                    let det = u.dot(across);
                    let from = self.start - a;
                    let s = from.dot(across) / det;
                    let turn = from.cross(u);
                    let t = self.delta.dot(turn) / det;
                    // Edge on, `det` is 0 and no comparison holds.
                    if !(s >= 0. && t >= 0. && s + t <= 1.) {
                        continue;
                    }
                    [v.dot(turn) / det; 2]
                }
            };
            if enter <= leave {
                span = [span[0].min(enter), span[1].max(leave)];
            }
        }
        (span[0] < span[1]).then_some(span)
    }
}

type Contact<'a> = (f64, &'a str, Part, &'a str);

// Terrain first, then site IDs in plan order. Equal contacts within
// one model keep the original part and piece traversal order.
pub(crate) fn contact_order((t, id): (f64, &str), (old, other): (f64, &str)) -> std::cmp::Ordering {
    t.partial_cmp(&old)
        .expect("finite sweep time")
        .then_with(|| {
            (id != crate::basis::TERRAIN, id).cmp(&(other != crate::basis::TERRAIN, other))
        })
}

impl Cast {
    // First contact per model, preserving the original cast even across cells.
    pub(crate) fn contacts<'a, const N: usize>(
        casts: [Cast; N],
        land: impl Fn(Cast) -> Option<(f64, Part, &'a str)>,
        sites: impl Iterator<Item = (&'a String, &'a crate::PlacedSite)>,
        mut emit: impl FnMut(usize, Contact<'a>),
    ) {
        for (i, &cast) in casts.iter().enumerate() {
            if let Some((t, part, level)) = land(cast) {
                emit(i, (t, crate::basis::TERRAIN, part, level));
            }
        }
        let reach = casts.map(|cast| cast.any_way().broad_phase());
        for (id, site) in sites {
            if !reach
                .iter()
                .any(|cast| cast.entry(site.model.bounds).is_some())
            {
                continue;
            }
            let casts = casts.map(|cast| cast.square_to(site));
            let mut nearest = [None; N];
            for (part, pieces) in site.model.parts() {
                for (shape, _) in pieces {
                    let bounds = match shape {
                        Shape::Block { center, axes } => {
                            let c = center.as_dvec3();
                            let r = axes[0].as_dvec3().abs()
                                + axes[1].as_dvec3().abs()
                                + axes[2].as_dvec3().abs();
                            [c - r, c + r]
                        }
                        Shape::Triangle([a, b, c]) => {
                            let [a, b, c] = [a.as_dvec3(), b.as_dvec3(), c.as_dvec3()];
                            [a.min(b).min(c), a.max(b).max(c)]
                        }
                    };
                    for ((cast, broad), best) in casts.iter().zip(&reach).zip(&mut nearest) {
                        let Some(enter) = broad.entry(bounds) else {
                            continue;
                        };
                        if best.is_some_and(|(old, _)| enter > old + 1e-6) {
                            continue;
                        }
                        if let Some(t) = cast.contact(shape)
                            && best.is_none_or(|(old, _)| t < old)
                        {
                            *best = Some((t, part));
                        }
                    }
                }
            }
            for (i, contact) in nearest.into_iter().enumerate() {
                if let Some((t, part)) = contact {
                    emit(i, (t, id, part, site.owner()));
                }
            }
        }
    }

    pub(crate) fn hit(self, time: f64, id: &str, part: Part, level: Option<String>) -> Hit {
        let travel = self.delta * time;
        Hit {
            site: id.into(),
            part,
            level,
            position: self.start + travel,
            distance: travel.length(),
        }
    }

    pub(crate) fn sweep_layered_sites(
        self,
        sites: &[(String, crate::PlacedSite)],
        mut emit: impl FnMut(f64, Hit),
    ) {
        Self::contacts(
            [self],
            |_| None,
            sites.iter().map(|(id, site)| (id, site)),
            |_, (t, id, part, level)| emit(t, self.hit(t, id, part, Some(level.into()))),
        );
    }
}

impl Cast {
    /// The contacts with sites alone, wherever they stand.
    pub(crate) fn sweep_sites<'a>(
        self,
        sites: impl Iterator<Item = (&'a String, &'a crate::PlacedSite)>,
        mut emit: impl FnMut(f64, Hit),
    ) {
        Self::contacts(
            [self],
            |_| None,
            sites,
            |_, (t, id, part, _)| emit(t, self.hit(t, id, part, None)),
        );
    }
}

impl World {
    fn nearest<const N: usize>(&self, casts: [Cast; N]) -> [Option<Contact<'_>>; N] {
        let mut nearest: [Option<Contact<'_>>; N] = [None; N];
        Cast::contacts(
            casts,
            |c| self.land_hit(c),
            self.sites.iter(),
            |i, c| {
                if nearest[i].is_none_or(|old| contact_order((c.0, c.1), (old.0, old.1)).is_lt()) {
                    nearest[i] = Some(c);
                }
            },
        );
        nearest
    }
    // Keep the original sweep parameter for support clipping. Reconstructing
    // it from the rounded hit position can put a shoulder through the wall.
    pub(crate) fn sweep_cast(&self, cast: Cast) -> Option<(f64, Hit)> {
        let contact = self.nearest([cast])[0]?;
        Some((contact.0, self.hit(cast, contact)))
    }

    fn trace<const N: usize>(&self, casts: [Cast; N]) -> [Option<Hit>; N] {
        let nearest = self.nearest(casts);
        std::array::from_fn(|i| nearest[i].map(|contact| self.hit(casts[i], contact)))
    }

    fn hit(&self, cast: Cast, (time, id, part, owner): Contact<'_>) -> Hit {
        let level = self.level_tag(owner).map(str::to_owned);
        cast.hit(time, id, part, level)
    }

    pub(crate) fn entry_line(&self, id: &str, center_y: f64) -> Result<(DVec3, DVec3), String> {
        let error = || format!("doorway requires a building: {id}");
        let site = self.sites.get(id).ok_or_else(error)?;
        self.site_entry(id, site, center_y)
    }

    pub(crate) fn site_entry(
        &self,
        id: &str,
        site: &crate::PlacedSite,
        center_y: f64,
    ) -> Result<(DVec3, DVec3), String> {
        let (door, outside) = site
            .entrance()
            .ok_or_else(|| format!("doorway requires a building: {id}"))?;
        let floor = site
            .support
            .as_ref()
            .map_or_else(|| self.surface(door).0, |s| s.elevation);
        Ok(Self::door_line(door, outside, center_y + floor))
    }

    pub(crate) fn door_line(door: glam::DVec2, outside: glam::DVec2, y: f64) -> (DVec3, DVec3) {
        let n = (outside - door).normalize();
        let outward = DVec3::new(n.x, 0., n.y);
        let center = DVec3::new(door.x, y, door.y);
        (
            center + outward * crate::basis::DOOR_LANDING,
            center - outward * 0.5,
        )
    }

    pub fn doorway(&self, id: &str, width: f64, height: f64) -> Result<Doorway, String> {
        let (size, center_y) = super::body(width, height)?;
        let (from, to) = self.entry_line(id, center_y)?;
        let sample = DVec3::new(to.x, to.y - center_y + 0.55, to.z);
        let [hit, vertical, driven] = self.trace([
            Cast::segment(from, to, size),
            Cast::rain(sample, DVec3::ZERO),
            Cast::rain(sample, (to - from).normalize()),
        ]);
        Ok(Doorway {
            from,
            to,
            size,
            hit,
            sample,
            vertical,
            driven,
        })
    }
}
