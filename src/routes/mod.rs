use super::{DVec2, Site, World};
use crate::basis::{EPS, GROUND};
use crate::spatial::Bounds;
pub(crate) use crate::spatial::projection;
use glam::Vec3Swizzles;
#[cfg(test)]
use std::cell::Cell;

mod auto;
mod graph;
mod site;
#[cfg(test)]
mod tests;
pub(crate) use auto::{connect, connect_where, connect_with_landing, generate};
use graph::project;
pub(crate) use graph::{closest, detour};
pub(crate) use site::apron;

pub(crate) use crate::basis::{
    CART_WIDTH, DOOR_LANDING, MAX_CART_POINTS, PATH_RADIUS, ROAD_RADIUS, SETBACK,
};
#[cfg(test)]
thread_local! {
    /// An engine that wants this much more room around everything.
    pub(crate) static WIDER: Cell<f64> = const { Cell::new(0.) };
    pub(crate) static PAIRS: Cell<usize> = const { Cell::new(0) };
    static ROUTERS: Cell<usize> = const { Cell::new(0) };
    static SOLVES: Cell<usize> = const { Cell::new(0) };
    static FEEDER_CHECKS: Cell<usize> = const { Cell::new(0) };
    static PROJECTIONS: Cell<usize> = const { Cell::new(0) };
}
#[cfg(all(test, debug_assertions))]
thread_local! { static CLIPS: Cell<usize> = const { Cell::new(0) }; }

/// A single-surface road or doorway connection. Plain arrays are the
/// original wire format. On layered maps they must avoid crossings and
/// are resolved at load to { level, points }. Native always means ground.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum Road {
    Plain(#[schemars(with = "Vec<[f64; 2]>")] Vec<DVec2>),
    On {
        /// "ground" or the ID of the supporting span.
        level: String,
        #[schemars(with = "Vec<[f64; 2]>")]
        points: Vec<DVec2>,
    },
    /// A road on level ground with its own paved width in metres. The
    /// other level roads are 2 m wide.
    Sized {
        width: f64,
        #[schemars(with = "Vec<[f64; 2]>")]
        points: Vec<DVec2>,
    },
    /// A ground ribbon fitted to relief, including any retained fill.
    Native {
        native_width: f64,
        /// Older two-point foot roads only promised body clearance.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        cart: bool,
        #[schemars(with = "Vec<[f64; 2]>")]
        points: Vec<DVec2>,
        /// Cut-and-fill bed limits. Without them the ribbon follows the ground.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        earthwork: Option<crate::Earthwork>,
        /// Carry the road on a crossing kit: a deck over water, or steps.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deck: Option<crate::DeckPlan>,
    },
}

crate::state::state!(plain crate::basis::Ribbon, Road);

impl crate::fingerprint::Canonical for Road {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        match self {
            Self::Plain(points) => {
                0u8.feed(out);
                points.feed(out);
            }
            Self::On { level, points } => {
                1u8.feed(out);
                level.feed(out);
                points.feed(out);
            }
            Self::Sized { width, points } => {
                4u8.feed(out);
                width.feed(out);
                points.feed(out);
            }
            Self::Native {
                native_width,
                cart,
                points,
                earthwork,
                deck,
            } => {
                (if *cart { 3u8 } else { 2u8 }).feed(out);
                native_width.feed(out);
                points.feed(out);
                // Roads on natural ground keep their earlier identity.
                if let Some(e) = earthwork {
                    "earthwork.v1".feed(out);
                    e.feed(out);
                }
                if let Some(d) = deck {
                    "deck.v1".feed(out);
                    d.kit.feed(out);
                }
            }
        }
    }
}

impl std::ops::Deref for Road {
    type Target = [DVec2];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Plain(points)
            | Self::On { points, .. }
            | Self::Sized { points, .. }
            | Self::Native { points, .. } => points,
        }
    }
}

impl Road {
    /// The same kind of road along part of its line.
    pub(crate) fn stretch(&self, part: Vec<DVec2>) -> Self {
        let mut road = self.clone();
        match &mut road {
            Self::Plain(points)
            | Self::On { points, .. }
            | Self::Sized { points, .. }
            | Self::Native { points, .. } => {
                *points = part;
            }
        }
        road
    }

    /// Paved widths a level road can have: as narrow as a cart still rides.
    pub(crate) const WIDTHS: std::ops::RangeInclusive<f64> = CART_WIDTH..=4.;

    /// A road on level ground, as wide as asked.
    pub(crate) fn level_ground(points: Vec<DVec2>, width: f64) -> Self {
        if width == 2. * ROAD_RADIUS {
            Self::Plain(points)
        } else {
            Self::Sized { width, points }
        }
    }

    /// Half the ground kept clear along the centre line. A native ribbon
    /// reserves the common road's, whatever its paint.
    pub(crate) fn radius(&self) -> f64 {
        match self {
            Self::Sized { width, .. } => width * 0.5,
            _ => ROAD_RADIUS,
        }
    }

    /// Half the ground a road keeps clear of props: a native ribbon's whole
    /// level bed and its deck's kerbs, not just its paint.
    pub(crate) fn clearance(&self) -> f64 {
        match self {
            Self::Native {
                native_width,
                earthwork,
                deck,
                ..
            } => earthwork
                .map_or(native_width * 0.5, |bed| bed.level(*native_width))
                .max(deck.as_ref().map_or(0., |d| d.half(*native_width))),
            _ => self.radius(),
        }
    }

    /// The paved width.
    pub fn width(&self) -> f64 {
        match self {
            Self::Native { native_width, .. } => *native_width,
            _ => 2. * self.radius(),
        }
    }

    pub(crate) fn decked(&self) -> bool {
        matches!(self, Self::Native { deck: Some(_), .. })
    }

    /// Carried somewhere on a kit that no cart may ride. A loaded crew
    /// goes round it wherever another road does.
    pub(crate) fn foot_only(&self) -> bool {
        matches!(self, Self::Native { deck: Some(d), .. } if !d.takes_carts())
    }

    pub(crate) fn shapes_ground(&self) -> bool {
        matches!(
            self,
            Self::Native {
                earthwork: Some(_),
                ..
            }
        )
    }

    pub fn level(&self) -> &str {
        match self {
            Self::Plain(_) | Self::Sized { .. } | Self::Native { .. } => GROUND,
            Self::On { level, .. } => level,
        }
    }

    // Both endpoints must lie on the SAME segment. A plain shortcut
    // joining different arms of a bend does not inherit the hill profile.
    pub(crate) fn ribbon(&self, a: DVec2, b: DVec2) -> Ribbon {
        let Self::Native { cart, .. } = self else {
            return Ribbon::Graded;
        };
        let on = self.windows(2).any(|segment| {
            [a, b]
                .into_iter()
                .all(|p| project(p, segment).distance <= EPS)
        });
        match (on, cart) {
            (false, _) => Ribbon::Graded,
            (true, false) => Ribbon::Native,
            (true, true) => Ribbon::Cart,
        }
    }
}

pub(crate) use crate::basis::Ribbon;

impl Ribbon {
    /// The leg's ribbon on any of these roads; a cart road wins over a
    /// foot ribbon that shares the segment.
    pub(crate) fn under<'r>(roads: impl IntoIterator<Item = &'r Road>, a: DVec2, b: DVec2) -> Self {
        let mut best = Self::Graded;
        for road in roads {
            match road.ribbon(a, b) {
                Self::Cart => return Self::Cart,
                Self::Native => best = Self::Native,
                Self::Graded | Self::Open => {}
            }
        }
        best
    }
}

impl World {
    /// The graded plan that door approaches respect: the resident field's,
    /// or the plan a region map was baked from.
    pub(crate) fn grading(&self) -> Option<(crate::Relief, Option<crate::Bench>)> {
        self.relief
            .as_ref()
            .map(|f| (f.plan, f.bench))
            .or(self.graded)
    }

    pub(super) fn polyline(&self, level: &str, points: Vec<DVec2>) -> Road {
        if self.spans.is_empty() {
            Road::Plain(points)
        } else {
            Road::On {
                level: level.into(),
                points,
            }
        }
    }

    pub(super) fn road_level(
        &self,
        points: &[DVec2],
        requested: Option<&str>,
    ) -> Result<&str, String> {
        self.resolve_road(points, requested).map_err(|reason| {
            // A ribbon through the link cannot be made legal by choosing
            // either level. The span already supplies this part of the road.
            for (id, span) in self.spans.iter() {
                if requested.is_some_and(|level| level != GROUND && level != id) {
                    continue;
                }
                for [g, d] in self.spans.links(id).grades() {
                    let [_, across] = span.axes();
                    let offset = DVec2::AXES[across] * ROAD_RADIUS;
                    let strip = Bounds::segment(g - offset, d + offset);
                    if points.windows(2).any(|p| strip.cuts(p[0], p[1])) {
                        return format!(
                            "grade link on span {id}: end one road at each landing \
                             (ground [{},{}], {id} [{},{}])",
                            g.x, g.y, d.x, d.y
                        );
                    }
                }
            }
            reason
        })
    }

    // The ordinary terrace barrier excludes crossings. Only an end cap
    // at a declared landing can touch the shared face, not a road along it.
    fn rim_conflict(&self, points: &[DVec2]) -> Option<&str> {
        self.spans.iter().find_map(|(id, span)| {
            span.north_terrace_x?;
            let face = span.bounds();
            let pair = self.spans.links(id).north.unwrap();
            // Network joins near-coincident points. Count them as contact,
            // but still require the road to end at the exact landing.
            let tangent = |p: DVec2| pair.iter().any(|q| (p.y - q.y).abs() <= EPS);
            let cap = points.iter().enumerate().any(|(i, &p)| {
                tangent(p)
                    && (face.min.x..=face.max.x).contains(&p.x)
                    && (!(i == 0 || i + 1 == points.len()) || !pair.contains(&p))
            });
            let side = points.windows(2).any(|p| {
                if p[0].y == p[1].y {
                    return tangent(p[0])
                        && p[0].x.max(p[1].x) >= face.min.x
                        && p[0].x.min(p[1].x) <= face.max.x;
                }
                pair.iter().any(|&q| {
                    let Some(i) = p.iter().position(|&v| v == q) else {
                        // A skew road can join mid-segment even with both ends outside.
                        return project(q, p).distance <= EPS;
                    };
                    let other = p[1 - i];
                    if other.x == q.x {
                        return false; // Perpendicular approach.
                    }
                    // From the landing the gap grows linearly. Measure its
                    // maximum inside the face, not at a distant endpoint.
                    let edge = other.x.clamp(face.min.x, face.max.x);
                    let fraction = (edge - q.x) / (other.x - q.x);
                    (other.y - q.y).abs() * fraction <= EPS
                })
            });
            (cap || side).then_some(id.as_str())
        })
    }

    fn resolve_road(&self, points: &[DVec2], requested: Option<&str>) -> Result<&str, String> {
        if let Some(id) = self.rim_conflict(points) {
            return Err(format!(
                "end the road at the north terrace landing of span {id}"
            ));
        }
        let level = match requested {
            Some(id) => id,
            None if self.spans.is_empty() => GROUND,
            None => {
                // Legacy roads never crossed an opening. Don't guess
                // which of two surfaces a new crossing was intended for.
                if self.spans.values().any(|s| s.blocks_road(points)) {
                    return Err(
                        "road crosses a span edge, opening or stairs; specify a level".into(),
                    );
                }
                self.surface_at(points[0], None)?.level
            }
        };
        if level == GROUND {
            for (id, span) in self.spans.iter() {
                if span
                    .ground_barriers(ROAD_RADIUS)
                    .any(|b| points.windows(2).any(|p| b.cuts(p[0], p[1])))
                {
                    if span.banks().next().is_some() {
                        return Err(format!(
                            "ground road intersects a shoulder, bank rim or stairs of span {id}"
                        ));
                    }
                    return Err(format!(
                        "ground road intersects a shoulder or stairs of span {id}"
                    ));
                }
            }
            return Ok(GROUND);
        }
        let (id, span) = self
            .spans
            .get_key_value(level)
            .ok_or_else(|| format!("unknown road level {level}"))?;
        // A span deck is convex. A metre of clearance at every vertex
        // keeps the entire two-metre ribbon and its end caps on the deck.
        let b = span.bounds();
        if points
            .iter()
            .any(|&p| p.cmplt(b.min + ROAD_RADIUS).any() || p.cmpgt(b.max - ROAD_RADIUS).any())
        {
            return Err(format!("road would leave the deck of span {id}"));
        }
        Ok(id)
    }

    // The projected plot and actual triangle extrema must both fit. No
    // corner can escape a rectangular support if their union fits.
    pub(crate) fn check_support(
        &self,
        site: &crate::PlacedSite,
        level: &str,
    ) -> Result<Option<usize>, String> {
        if site.level.is_none() {
            return Ok(None);
        }
        let plot = site.parcel(0.).bounds();
        let outline = projection(site.model.bounds);
        let min = plot.min.min(outline.min);
        let max = plot.max.max(outline.max);
        // An open leaf or rounded f32 rock can reach beyond the parcel.
        let setback = Bounds { min, max }.expanded(ROAD_RADIUS);
        let blocks = |[a, b]: [DVec2; 2]| setback.cuts(a, b);
        if let Some(apron) = site.door_apron() {
            let (id, span) = self
                .spans
                .iter()
                .find(|(_, span)| span.opening().overlaps(plot))
                .ok_or("a ground door requires a dry span opening")?;
            let gap = span.opening();
            let fits = |b: Bounds| b.min.cmpgt(gap.min).all() && b.max.cmplt(gap.max).all();
            // The assembled bounds include the swinging leaf, eaves, ridge
            // and chimney. Unlike a rock, a house needs air above its roof.
            if !fits(Bounds { min, max }) {
                return Err(format!("house and door must clear opening walls of {id}"));
            }
            if site.model.bounds[1].y >= span.clear_height {
                return Err(format!("house must clear underside of {id}"));
            }
            // Span::validate already clears the maximum walking height.
            if !fits(apron.bounds()) {
                return Err(format!("door apron must fit inside opening of {id}"));
            }
            if blocks(span.links().ground) {
                return Err(format!("site would block the ground crossing of {id}"));
            }
            return Ok(None);
        }
        for (slot, (id, span)) in self.spans.iter().enumerate() {
            // Network::build always adds these two through-roads. Reserve
            // their normal road setback, but only on the owning surface.
            if level == id {
                if !span.covers(min) || !span.covers(max) {
                    return Err(format!("boulder must fit entirely on deck {id}"));
                }
                if blocks(span.links().upper) {
                    return Err(format!("site would block the deck crossing of {id}"));
                }
                return Ok(span.opening().overlaps(outline).then_some(slot));
            }
            if level == GROUND && span.bounds().overlaps(Bounds { min, max }) {
                let gap = span.opening();
                let [along, _] = span.axes();
                if min[along] <= gap.min[along] || max[along] >= gap.max[along] {
                    return Err(format!("boulder must clear opening walls of {id}"));
                }
                if site.model.bounds[1].y > span.clear_height {
                    return Err(format!("boulder protrudes through underside of {id}"));
                }
            }
            if level == GROUND && blocks(span.links().ground) {
                return Err(format!("site would block the ground crossing of {id}"));
            }
        }
        Ok(None)
    }

    // Reserve the entire doorstep, including its round end. Check both
    // placement orders before committing the new site or replacing a trial.
    pub(super) fn check_door_aprons(
        &self,
        id: &str,
        site: &crate::PlacedSite,
    ) -> Result<(), String> {
        let apron = site.door_apron();
        for (key, other) in &self.sites {
            if key == id || other.level.is_none() || other.owner() != GROUND {
                continue;
            }
            if apron.is_some_and(|a| a.overlaps(projection(other.model.bounds))) {
                return Err(format!("door apron obstructed by {key}"));
            }
            if other
                .door_apron()
                .is_some_and(|a| a.overlaps(projection(site.model.bounds)))
            {
                return Err(format!("would obstruct door apron of {key}"));
            }
        }
        Ok(())
    }

    // Generate approaches only where a door can use them. A through
    // deck still participates in Network, but needs no visibility graph
    // or grade landing targets of its own.
    fn approach_levels(&self) -> impl Iterator<Item = &str> {
        std::iter::once(GROUND).chain(self.spans.keys().filter_map(|id| {
            self.sites
                .values()
                .any(|s| s.door.is_some() && s.owner() == id)
                .then_some(id.as_str())
        }))
    }
}

impl Bounds {
    pub(crate) fn expanded(self, margin: f64) -> Self {
        Self {
            min: self.min - margin,
            max: self.max + margin,
        }
    }
    pub(crate) fn crowds(self, other: Self) -> bool {
        #[cfg(test)]
        PAIRS.set(PAIRS.get() + 1);
        self.min.cmplt(other.max).all() && other.min.cmplt(self.max).all()
    }

    // Clip a segment to the open interior. Touching a padded edge is legal:
    // that's precisely where a detour follows the side of a building.
    pub(crate) fn cuts(&self, a: DVec2, b: DVec2) -> bool {
        #[cfg(all(test, debug_assertions))]
        CLIPS.set(CLIPS.get() + 1);
        self.clip(a, b).is_some()
    }

    fn rim(self, clearance: f64) -> impl Iterator<Item = Bounds> {
        let [a, b, c, d] = self.corners();
        [(a, b), (b, c), (c, d), (d, a)]
            .into_iter()
            .map(move |(a, b)| Bounds::segment(a, b).expanded(clearance))
    }

    pub(crate) fn corners(&self) -> [DVec2; 4] {
        [
            self.min,
            DVec2::new(self.max.x, self.min.y),
            self.max,
            DVec2::new(self.min.x, self.max.y),
        ]
    }
}

impl crate::Relief {
    // Ribbons and foundations are horizontal. Reserve both ungraded
    // bands even where a particular seed happens to leave a flat spot.
    pub(crate) fn bands(self, pad: f64) -> [Bounds; 2] {
        let outer = f64::from(self.half()) + pad;
        let inner = f64::from(self.half_pass) - pad;
        [(-outer, -inner), (inner, outer)].map(|(x0, x1)| Bounds {
            min: DVec2::new(x0, -outer),
            max: DVec2::new(x1, outer),
        })
    }

    // Cut the level bench out of its otherwise ungraded band. Overlapping
    // strips leave no diagonal shortcut through a corner of the cutout.
    fn ungraded(self, bench: Option<crate::Bench>, pad: f64) -> Vec<Bounds> {
        // Subtract each graded rectangle from the blocked bands. Trim the
        // remaining strip on each axis before cutting on the next one.
        let mut blocked = Vec::new();
        for band in self.bands(pad) {
            blocked.push(band);
        }
        for bench in bench.into_iter().flat_map(crate::Bench::parcels) {
            let b = bench.bounds();
            let cut = Bounds {
                min: b.min + pad,
                max: b.max - pad,
            };
            let mut next = Vec::new();
            for mut band in blocked {
                if !band.overlaps(cut) {
                    next.push(band);
                    continue;
                }
                for axis in 0..2 {
                    if band.min[axis] < cut.min[axis] {
                        let mut before = band;
                        before.max[axis] = cut.min[axis];
                        next.push(before);
                        band.min[axis] = cut.min[axis];
                    }
                    if band.max[axis] > cut.max[axis] {
                        let mut after = band;
                        after.min[axis] = cut.max[axis];
                        next.push(after);
                        band.max[axis] = cut.max[axis];
                    }
                }
            }
            blocked = next;
        }
        blocked
    }

    pub(crate) fn blocks_road(self, points: &[DVec2], bench: Option<crate::Bench>) -> bool {
        self.blocks_strip(points, bench, ROAD_RADIUS)
    }

    pub(crate) fn blocks_strip(
        self,
        points: &[DVec2],
        bench: Option<crate::Bench>,
        radius: f64,
    ) -> bool {
        let bounds = self.ungraded(bench, radius);
        points
            .windows(2)
            .any(|p| bounds.iter().any(|b| b.cuts(p[0], p[1])))
    }

    pub(crate) fn conflicts(self, site: &Site, bench: Option<crate::Bench>) -> bool {
        site.prop.is_none()
            && !site.takes_slopes()
            && self
                .ungraded(bench, 0.)
                .iter()
                .any(|&b| site.parcel(2.).crowds(b))
    }
}

impl crate::terrain::Field {
    pub(crate) fn blocks_road(&self, points: &[DVec2], radius: f64) -> bool {
        self.plan.blocks_strip(points, self.bench, radius)
    }

    pub(crate) fn conflicts(&self, site: &Site) -> bool {
        self.plan.conflicts(site, self.bench)
    }
}

impl crate::terrain::Flight {
    pub(crate) fn bounds(self, clearance: f64) -> Bounds {
        let w = crate::terrain::HALF_WIDTH + clearance;
        Bounds {
            min: DVec2::new(self.stair_x - w, self.edge_z - clearance),
            max: DVec2::new(self.stair_x + w, self.toe() + clearance),
        }
    }
}

impl crate::Terrace {
    fn blocked(self, clearance: f64) -> [Bounds; 2] {
        [
            Bounds {
                min: DVec2::new(-30000., self.edge_z - clearance),
                max: DVec2::new(30000., self.edge_z + clearance),
            },
            self.flight().bounds(clearance),
        ]
    }

    pub(crate) fn blocks_road(self, points: &[DVec2]) -> bool {
        let bounds = self.blocked(ROAD_RADIUS);
        points
            .windows(2)
            .any(|p| bounds.iter().any(|b| b.cuts(p[0], p[1])))
    }

    pub(crate) fn conflicts(self, site: &Site) -> bool {
        // Keep the entire footprint, doorstep and road end caps on a level.
        let a = site.parcel(2.);
        self.blocked(0.).iter().any(|&b| a.crowds(b))
    }
}

impl crate::Span {
    fn ground_barriers(self, pad: f64) -> impl Iterator<Item = Bounds> {
        let [first, last, _] = self.slabs();
        [first, last]
            .into_iter()
            .map(move |s| Bounds {
                min: s.min.xz() - pad,
                max: s.max.xz() + pad,
            })
            .chain(self.flight().map(|f| f.bounds(pad)))
            .chain(self.bank_rims(pad))
    }

    // Plots and legacy roads must stay outside the opening and off the rim.
    fn blocked(self, clearance: f64, reserve_opening: bool) -> impl Iterator<Item = Bounds> {
        self.bounds()
            .rim(clearance)
            .chain(self.bank_rims(clearance))
            .chain(reserve_opening.then(|| self.opening().expanded(clearance)))
            .chain(self.flight().map(|f| f.bounds(clearance)))
    }

    fn bank_rims(self, pad: f64) -> impl Iterator<Item = Bounds> {
        self.banks()
            .flat_map(move |bank| projection([bank.min, bank.max]).rim(pad))
    }

    pub(crate) fn conflicts(self, site: &Site) -> bool {
        let plot = site.parcel(2.);
        self.blocked(0., site.level.is_none())
            .any(|b| plot.crowds(b))
    }

    pub(crate) fn blocks_road(self, points: &[DVec2]) -> bool {
        self.blocked(ROAD_RADIUS, true)
            .any(|b| points.windows(2).any(|p| b.cuts(p[0], p[1])))
    }
}
