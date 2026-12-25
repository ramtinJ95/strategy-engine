use super::{DVec2, Side, Site, World, terrain::GROUND};
use crate::spatial::{Bounds, Frame, Index, Rect};
use glam::{DVec3, Vec3Swizzles};
use std::{
    cell::{Cell, OnceCell},
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
};

pub(crate) const ROAD_RADIUS: f64 = 1.0;
pub(crate) const CART_WIDTH: f64 = 1.2;
pub(crate) const MAX_CART_POINTS: usize = 32;
pub(crate) const PATH_RADIUS: f64 = 0.5;
pub(crate) const DOOR_LANDING: f64 = 1.5;
pub(crate) const SETBACK: f64 = PATH_RADIUS + 0.25;
#[cfg(test)]
thread_local! {
    /// An engine that wants this much more room around everything.
    pub(crate) static WIDER: std::cell::Cell<f64> = const { std::cell::Cell::new(0.) };
}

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
                .all(|p| project(p, segment).distance <= crate::network::EPS)
        });
        match (on, cart) {
            (false, _) => Ribbon::Graded,
            (true, false) => Ribbon::Native,
            (true, true) => Ribbon::Cart,
        }
    }
}

/// What a route leg rides on. A native ribbon follows the relief, and a
/// cart road is a native ribbon that also takes a cart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Ribbon {
    Graded,
    Native,
    Cart,
    /// None: open ground.
    Open,
}

impl Ribbon {
    pub(crate) fn follows_relief(self) -> bool {
        self != Self::Graded
    }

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
            let tangent = |p: DVec2| {
                pair.iter()
                    .any(|q| (p.y - q.y).abs() <= crate::network::EPS)
            };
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
                        return project(q, p).distance <= crate::network::EPS;
                    };
                    let other = p[1 - i];
                    if other.x == q.x {
                        return false; // Perpendicular approach.
                    }
                    // From the landing the gap grows linearly. Measure its
                    // maximum inside the face, not at a distant endpoint.
                    let edge = other.x.clamp(face.min.x, face.max.x);
                    let fraction = (edge - q.x) / (other.x - q.x);
                    (other.y - q.y).abs() * fraction <= crate::network::EPS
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
        let (mut enter, mut exit) = (0.0_f64, 1.0_f64);
        for axis in 0..2 {
            let delta = b[axis] - a[axis];
            if delta == 0.0 {
                if a[axis] <= self.min[axis] || a[axis] >= self.max[axis] {
                    return false;
                }
            } else {
                let t0 = (self.min[axis] - a[axis]) / delta;
                let t1 = (self.max[axis] - a[axis]) / delta;
                enter = enter.max(t0.min(t1));
                exit = exit.min(t0.max(t1));
            }
        }
        enter < exit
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

impl Site {
    /// How the plot stands on the ground. Every footprint, door and yard is
    /// worked out for the upright plot and turned through this.
    pub(crate) fn frame(&self) -> Frame {
        if self.turn == 0. {
            return Frame::UPRIGHT;
        }
        // A quarter turn is exact, so its walls stay on the grid.
        let quarters = self.turn / 90.;
        let along = if quarters.fract() == 0. {
            (0..quarters.rem_euclid(4.) as u8).fold(DVec2::X, |v, _| v.perp())
        } else {
            DVec2::from_angle(self.turn.to_radians())
        };
        Frame::new(self.center, along)
    }

    /// The same plot before its turn.
    pub(crate) fn upright(&self) -> std::borrow::Cow<'_, Site> {
        if self.turn == 0. {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut plan = self.clone();
        plan.turn = 0.;
        std::borrow::Cow::Owned(plan)
    }

    fn turned(&self, local: Bounds) -> Rect {
        Rect {
            frame: self.frame(),
            local,
        }
    }

    pub(crate) fn padded(&self, margin: f64) -> Rect {
        self.turned(self.upright().upright_padded(margin))
    }

    fn upright_padded(&self, margin: f64) -> Bounds {
        if self.high_crown {
            return self.trunk().expanded(margin);
        }
        let mut b = self.upright_parcel(margin);
        // Measure clearance for paths, roads and neighbouring sites from
        // the projecting structure rather than the wall behind it.
        let projection = if self.loading_bay() {
            Some((self.jamb().0, Self::LOADING_REACH))
        } else {
            self.rotor().map(|(rotor, end)| (end, rotor.reach()))
        };
        if let Some((end, distance)) = projection {
            let reach = end.xz().as_dvec2() * distance;
            b.min += reach.min(DVec2::ZERO);
            b.max += reach.max(DVec2::ZERO);
        }
        b
    }

    pub(crate) fn setback(&self) -> Rect {
        #[cfg(test)]
        return self.padded(SETBACK + WIDER.get());
        #[cfg(not(test))]
        self.padded(SETBACK)
    }

    pub(super) fn blocks(&self, road: &[DVec2]) -> bool {
        self.obstructs(road, ROAD_RADIUS)
    }

    /// Whether what broke of a wall piece lets a body straight through the
    /// line it stood in. An open gate that still closes is no breach.
    #[cfg(feature = "viewer")]
    pub(crate) fn breached(&self) -> bool {
        let Some(left) = self.wreckage().filter(|_| !self.can_close()) else {
            return false;
        };
        let axis = self.line_axis();
        let mut bars: Vec<[f64; 2]> = (left.iter()).map(|b| [b.min[axis], b.max[axis]]).collect();
        bars.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let half = 0.5 * self.size[axis];
        let mut free = self.center[axis] - half;
        for [from, to] in bars {
            if from - free >= crate::traffic::WIDTH {
                return true;
            }
            free = free.max(to);
        }
        self.center[axis] + half - free >= crate::traffic::WIDTH
    }

    // A damaged piece stands in the way only where something of it does.
    pub(super) fn obstructs(&self, road: &[DVec2], clearance: f64) -> bool {
        let blocks = |b: Rect| road.windows(2).any(|p| b.cuts(p[0], p[1]));
        match self.wreckage() {
            Some(left) => left
                .into_iter()
                .any(|b| blocks(b.expanded(clearance).into())),
            None => blocks(self.padded(clearance)),
        }
    }
}

pub(super) fn projection([lo, hi]: [DVec3; 2]) -> Bounds {
    Bounds {
        min: lo.xz(),
        max: hi.xz(),
    }
}

impl Site {
    pub(crate) fn parcel(&self, margin: f64) -> Rect {
        self.turned(self.upright_parcel(margin))
    }

    fn upright_parcel(&self, margin: f64) -> Bounds {
        let half = self.size * 0.5 + DVec2::splat(margin);
        Bounds {
            min: self.center - half,
            max: self.center + half,
        }
    }

    // The sill stays on the wall; only turn once clear of the posts.
    pub(super) fn entrance(&self) -> Option<(DVec2, DVec2)> {
        Some((
            self.door_on(self.parcel(0.))?,
            self.door_on(self.padded(SETBACK))?,
        ))
    }

    pub(crate) fn door_apron(&self) -> Option<Rect> {
        Some(apron(self.entrance()?))
    }

    // The door stands in the middle of the body's front wall, which a
    // side wing moves along the parcel's front.
    fn door_on(&self, Rect { frame, local: b }: Rect) -> Option<DVec2> {
        let mid = self.upright().body().center;
        Some(frame.world(match self.door? {
            Side::North => DVec2::new(mid.x, b.min.y),
            Side::East => DVec2::new(b.max.x, mid.y),
            Side::South => DVec2::new(mid.x, b.max.y),
            Side::West => DVec2::new(b.min.x, mid.y),
        }))
    }
}

/// The doorstep reserved in front of an entrance line, round end included.
pub(crate) fn apron((door, start): (DVec2, DVec2)) -> Rect {
    let end = door + (start - door).normalize() * DOOR_LANDING;
    Rect::strip(door, end, 0.).expanded(PATH_RADIUS)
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

// Use the landings as point targets. Through-links are added only in
// the traversal network, never as projection targets for a new path.
fn portals(world: &World, level: &str) -> Vec<[DVec2; 2]> {
    let mut ends = Vec::new();
    if level == GROUND {
        if let Some(t) = world.terrace {
            ends.extend(t.landings());
        }
        for id in world.spans.keys() {
            let links = world.spans.links(id);
            ends.extend(links.ground);
            ends.extend(links.stairs.map(|[_, bottom]| bottom));
            ends.extend(links.grades().map(|[bank, _]| bank));
        }
    } else {
        let links = world.spans.links(level);
        ends.extend(links.upper);
        ends.extend(links.stairs.map(|[top, _]| top));
        ends.extend(links.grades().map(|[_, deck]| deck));
    }
    ends.into_iter().map(|p| [p, p]).collect()
}

struct Link {
    distance: f64,
    next: DVec2,
    // None marks the last leg onto a road.
    corner: Option<usize>,
}

pub(super) fn connect<'a>(world: &'a World, generated: &[Road]) -> BTreeMap<&'a str, Option<Road>> {
    connect_where(world, generated, |_| true)
}

pub(super) fn connect_where<'a>(
    world: &'a World,
    generated: &[Road],
    affected: impl Fn(&str) -> bool,
) -> BTreeMap<&'a str, Option<Road>> {
    connect_with_landing(world, generated, affected, 0.)
}

/// The body must be clear of the last riser before a turn.
pub(crate) fn connect_with_landing<'a>(
    world: &'a World,
    generated: &[Road],
    affected: impl Fn(&str) -> bool,
    straight: f64,
) -> BTreeMap<&'a str, Option<Road>> {
    let mut paths = BTreeMap::new();
    for level in world.approach_levels() {
        let portals = portals(world, level);
        let roads: Vec<_> = world
            .roads
            .values()
            .chain(generated)
            .filter(|road| road.level() == level)
            .map(|r| &r[..])
            .chain(portals.iter().map(|p| p.as_slice()))
            .collect();
        let graph = Visibility::new(world, SETBACK, 0., level);
        let route = graph.router(&roads);
        paths.extend(
            world
                .sites
                .iter()
                .filter(|(_, site)| site.owner() == level)
                .filter_map(|(id, site)| {
                    let (door, start) = site.entrance()?;
                    if !affected(id) {
                        return None;
                    }
                    let landing = door + (start - door).normalize() * straight;
                    let extend = straight > door.distance(start);
                    let path = if site.disconnected || (extend && graph.blocked(start, landing)) {
                        None
                    } else {
                        let start = if extend { landing } else { start };
                        route(start).map(|(_, mut points)| {
                            // A diagonal last turn can clip the outer tip of an open
                            // door. Reserve a straight approach for its swing, but
                            // never cut a corner through a neighbour or double back
                            // past a closer road. The plan stays put as the leaf moves.
                            if let Some(&next) = points.get(1) {
                                let forward = (start - door).normalize();
                                let landing = door + forward * DOOR_LANDING;
                                if straight < DOOR_LANDING
                                    && forward.perp_dot(next - start).abs() > 1e-8
                                    && forward.dot(next - landing) >= 0.
                                    && !graph.blocked(start, landing)
                                    && !graph.blocked(landing, next)
                                {
                                    points[0] = landing;
                                }
                            }
                            points.insert(0, door);
                            world.polyline(level, points)
                        })
                    };
                    Some((id.as_str(), path))
                }),
        );
    }
    paths
}

// For small plans, grow a tree by the shortest visible connection to any
// point on the existing network. Pinned roads are immutable seeds. Without
// them, the first usable entrance in ID order seeds a point, not a road.
pub(super) fn generate(world: &World) -> Vec<Road> {
    if !world.auto_roads {
        return Vec::new();
    }
    world
        .approach_levels()
        .flat_map(|level| {
            generate_on(world, level)
                .into_iter()
                .map(move |points| world.polyline(level, points))
        })
        .collect()
}

// A witness along a single stroke, not a shortest-path search. Walk
// to this offset, then follow earlier branches to the same landing.
#[derive(Clone, Copy)]
struct Feeder {
    offset: f64,
    onward: f64,
}

impl Feeder {
    fn walk(self, from: f64) -> f64 {
        (from - self.offset).abs() + self.onward
    }
}

fn along(road: &[DVec2], point: DVec2) -> impl Iterator<Item = (Link, f64)> {
    road.windows(2).scan(0., move |prefix, pair| {
        let p = project(point, pair);
        let at = *prefix + pair[0].distance(p.next);
        *prefix += pair[0].distance(pair[1]);
        Some((p, at))
    })
}

fn contact(road: &[DVec2], point: DVec2) -> Option<f64> {
    along(road, point).find_map(|(p, at)| (p.distance <= crate::network::EPS).then_some(at))
}

// Classify each earlier stroke once per landing, after any shortening.
// Authored roads must touch the landing; a generated branch can end
// on an earlier feeder. Don't chase arbitrary chains of pinned roads.
fn mark_feeders(
    landing: DVec2,
    roads: &[&[DVec2]],
    authored: usize,
    linked: &mut Vec<Option<Feeder>>,
) {
    for &road in &roads[linked.len()..] {
        #[cfg(test)]
        FEEDER_CHECKS.set(FEEDER_CHECKS.get() + 1);
        let direct = contact(road, landing).map(|offset| Feeder { offset, onward: 0. });
        let feeder = direct.or_else(|| {
            if linked.len() < authored {
                return None;
            }
            let end = *road.last().unwrap();
            let onward = roads
                .iter()
                .zip(linked.iter())
                .find_map(|(&parent, &feed)| Some(feed?.walk(contact(parent, end)?)))?;
            let offset = road.windows(2).map(|p| p[0].distance(p[1])).sum();
            Some(Feeder { offset, onward })
        });
        linked.push(feeder);
    }
}

// Only claim coverage we can prove in one pass: a chain of straight
// rim strokes already built outwards from the landing.
fn paved(mut from: DVec2, to: DVec2, earlier: &[&[DVec2]]) -> bool {
    if from.y != to.y {
        return false;
    }
    for p in earlier.iter().flat_map(|r| r.windows(2)) {
        if p[0].y == from.y && p[1].y == from.y && Bounds::segment(p[0], p[1]).contains(from) {
            if Bounds::segment(p[0], p[1]).contains(to) {
                return true;
            }
            from.x = if from.x < to.x {
                p[0].x.max(p[1].x)
            } else {
                p[0].x.min(p[1].x)
            };
        }
    }
    false
}

// The ends stay connected. A segment leaving one end cannot meet
// the interior again unless it runs back along the missing stretch.
// Check *segments*, not roads: even the chosen feeder can return.
fn risks_junction(a: DVec2, b: DVec2, p: &[DVec2]) -> bool {
    use crate::network::EPS;
    if !Bounds::segment(a, b)
        .expanded(EPS)
        .overlaps(Bounds::segment(p[0], p[1]))
    {
        return false;
    }
    for (end, other) in [(a, b), (b, a)] {
        if let Some(i) = p.iter().position(|&q| q == end) {
            let u = other - end;
            let v = p[1 - i] - end;
            return u.dot(v) > 0. && u.perp_dot(v).abs() <= EPS * u.length().max(v.length());
        }
    }
    true
}

// connect() chooses the nearest visible projection when it can.
// Even with every junction intact a door can switch roads. Decline
// detours and only allow movement along the same changed retry.
fn same_approaches(
    world: &World,
    level: &str,
    old: &[&[DVec2]],
    new: &[&[DVec2]],
    allowances: &[(usize, f64)],
) -> bool {
    let graph = Visibility::new(world, SETBACK, 0., level);
    world
        .sites
        .values()
        .filter(|s| !s.disconnected && s.owner() == level)
        .filter_map(|s| s.entrance())
        .all(|(_, start)| {
            let a = nearest(start, old).unwrap();
            let b = nearest(start, new).unwrap();
            if graph.blocked(start, a.next) || graph.blocked(start, b.next) {
                return false;
            }
            a.next == b.next
                || allowances.iter().any(|&(i, budget)| {
                    let (Some(before), Some(after)) =
                        (contact(old[i], a.next), contact(new[i], b.next))
                    else {
                        return false;
                    };
                    // Charge the shift along the retry and any longer approach.
                    // Extending the straight doorstep can only shorten the diagonal.
                    (before - after).abs() + b.distance - a.distance + (DOOR_LANDING - SETBACK)
                        <= budget
                })
        })
}

// Decide all full roads first: shortening a winning retry must not
// change any later auction. Then substitute in build order, so only
// earlier, already final strokes can serve as feeders.
struct Retry {
    index: usize,
    portal: usize,
    points: [DVec2; 2],
}

fn shorten_retries(
    world: &World,
    level: &str,
    pinned: &[&[DVec2]],
    authored: usize,
    generated: &mut [Vec<DVec2>],
    retries: &mut [Retry],
    legal: impl Fn(DVec2, DVec2) -> bool,
) {
    if retries.is_empty() {
        return;
    }
    let old: Vec<_> = pinned[..authored]
        .iter()
        .copied()
        .chain(generated.iter().map(Vec::as_slice))
        .chain(pinned[authored..].iter().copied())
        .collect();
    let mut roads = old.clone();
    let mut feeders = BTreeMap::new();
    let mut allowances = Vec::new();
    // Same-level through-links also take junctions in their interiors.
    // Grades and flights meet this level only at a pinned portal.
    let crossings: Vec<_> = if level == GROUND {
        world
            .terrace
            .iter()
            .map(|t| t.landings())
            .chain(world.spans.keys().map(|id| world.spans.links(id).ground))
            .collect()
    } else {
        vec![world.spans.links(level).upper]
    };
    for retry in retries.iter_mut() {
        let index = authored + retry.index;
        let [start, landing] = retry.points;
        let linked = feeders.entry(retry.portal).or_default();
        mark_feeders(landing, &roads[..index], authored, linked);
        let direct = start.distance(landing);
        let mut price = direct;
        let mut end = landing;
        let mut onward = 0.;
        for (&road, &feed) in roads.iter().zip(linked.iter()) {
            let Some(feed) = feed else { continue };
            for (p, at) in along(road, start) {
                // join + onward - direct <= direct - join.
                if p.distance < price
                    && feed.walk(at) <= 2. * (direct - p.distance)
                    && legal(start, p.next)
                {
                    price = p.distance;
                    end = p.next;
                    onward = feed.walk(at);
                }
            }
        }
        if price == direct {
            continue;
        }
        // A straight join keeps the prefix. Otherwise the entire old
        // segment goes away. Protect even later roads and portal points.
        let cut = if start.y == landing.y
            && end.y == start.y
            && Bounds::segment(start, landing).contains(end)
        {
            end
        } else {
            start
        };
        if !paved(landing, cut, &roads[..index])
            && (roads
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != index)
                .flat_map(|(_, r)| r.windows(2))
                .any(|p| risks_junction(cut, landing, p))
                || crossings.iter().any(|p| risks_junction(cut, landing, p)))
        {
            continue;
        }
        // A simple path replaces this stretch at most once. Split
        // the unused walking budget between its two possible doors.
        allowances.push((index, direct - price - onward / 2.));
        retry.points[1] = end;
        roads[index] = &retry.points;
    }
    if !allowances.is_empty() && same_approaches(world, level, &old, &roads, &allowances) {
        for retry in retries {
            generated[retry.index][1] = retry.points[1];
        }
    }
}

fn generate_on(world: &World, level: &str) -> Vec<Vec<DVec2>> {
    let mut generated = Vec::new();
    let graph = Visibility::new(world, ROAD_RADIUS, 0.45, level);
    let mut anchors: Vec<DVec2> = Vec::new();
    for site in world
        .sites
        .values()
        .filter(|s| s.door.is_some() && !s.disconnected && s.owner() == level)
    {
        // Shorten the doorstep in tight lanes. Two facing doors can otherwise
        // request exactly the same seed point and produce no road at all.
        if let Some(p) = [2.25, 1.5, ROAD_RADIUS]
            .into_iter()
            .filter_map(|margin| site.door_on(site.padded(margin)))
            .find(|&p| !graph.blocked(p, p) && anchors.iter().all(|a| a.distance(p) >= 0.01))
        {
            anchors.push(p);
        }
    }
    if anchors.is_empty() {
        return generated;
    }
    let portals = portals(world, level);
    let seed = (world.roads.is_empty() && portals.is_empty()).then(|| [anchors.remove(0); 2]);
    let pinned: Vec<&[DVec2]> = world
        .roads
        .values()
        .filter(|road| road.level() == level)
        .map(|r| &r[..])
        .chain(seed.as_ref().map(|p| p.as_slice()))
        .chain(portals.iter().map(|p| p.as_slice()))
        .collect();
    let authored = pinned.len() - portals.len() - usize::from(seed.is_some());

    // A bound cannot become cheaper when solved. Site order alone
    // would break ties correctly; putting unpriced bounds first keeps
    // the old eager solves at equal cost. Nonnegative distances sort
    // by their bits, as in Network.
    let mut pending: BinaryHeap<_> = anchors
        .iter()
        .enumerate()
        .map(|(i, &p)| Reverse((nearest(p, &pinned).unwrap().distance.to_bits(), false, i)))
        .collect();
    enum Connection {
        Primary(Vec<DVec2>),
        Retry { portal: usize, rejected: f64 },
    }
    let mut paths: Vec<Option<Connection>> = (0..anchors.len()).map(|_| None).collect();

    let mut retries = Vec::new();
    let legal =
        |start, end| !graph.blocked(start, end) && world.rim_conflict(&[start, end]).is_none();

    'build: while !pending.is_empty() {
        let roads: Vec<_> = pinned[..authored]
            .iter()
            .copied()
            .chain(generated.iter().map(Vec::as_slice))
            .chain(pinned[authored..].iter().copied())
            .collect();
        // Keep the reverse search and its local-work budget until a road
        // is actually added. Each start can be priced once and retried once.
        let route = graph.router(&roads);
        let road = loop {
            let Some(Reverse((bits, _, i))) = pending.pop() else {
                break 'build;
            };
            let cost = f64::from_bits(bits);
            if !cost.is_finite() {
                break 'build;
            }
            let start = anchors[i];
            let Some(connection) = paths[i].take() else {
                if let Some((price, path)) = route(start) {
                    paths[i] = Some(Connection::Primary(path));
                    pending.push(Reverse((price.to_bits(), true, i)));
                } else {
                    // A later road may make this start reachable.
                    pending.push(Reverse((f64::INFINITY.to_bits(), false, i)));
                }
                continue;
            };
            if cost < 0.01 {
                continue;
            }
            let road = match connection {
                Connection::Primary(path) => round_bends(world, level, path),
                Connection::Retry { portal, .. } => {
                    // Price the full route to the landing until it wins.
                    // Promoting a short join sooner can divert a different
                    // house away from its only connection to another landing.
                    let points = [start, portals[portal][0]];
                    retries.push(Retry {
                        index: generated.len(),
                        portal,
                        points,
                    });
                    break points.to_vec();
                }
            };
            if world.rim_conflict(&road).is_none() {
                break road;
            }
            // Keep the nearest legal portal at its original site position.
            let alternative = portals
                .iter()
                .enumerate()
                .filter(|(_, p)| legal(start, p[0]))
                .min_by(|(_, p), (_, q)| start.distance(p[0]).total_cmp(&start.distance(q[0])));
            if let Some((portal, &[landing, _])) = alternative {
                let price = start.distance(landing);
                paths[i] = Some(Connection::Retry {
                    portal,
                    rejected: cost,
                });
                pending.push(Reverse((price.to_bits(), true, i)));
            }
        };
        drop(route); // Release the borrow of generated before appending.

        // Update the remaining lower bounds and heapify in linear time.
        let mut keys = pending.into_vec();
        for Reverse((bits, priced, i)) in &mut keys {
            let distance = nearest(anchors[*i], &[&road]).unwrap().distance;
            let price = f64::from_bits(*bits);
            let cutoff = match paths[*i] {
                Some(Connection::Retry { rejected, .. }) => price.min(rejected),
                _ => price,
            };
            if distance <= cutoff {
                // A tie can beat a portal, so reconsider the primary.
                *bits = distance.to_bits();
                *priced = false;
                paths[*i] = None;
            }
        }
        pending = BinaryHeap::from(keys);
        generated.push(road);
    }
    shorten_retries(
        world,
        level,
        &pinned,
        authored,
        &mut generated,
        &mut retries,
        legal,
    );
    generated
}

// Sample the same quadratic for the mesh, preview and traversal.
// Retain the safe angular route if rounding would violate a setback.
fn round_bends(world: &World, level: &str, points: Vec<DVec2>) -> Vec<DVec2> {
    if points.len() <= 2 {
        return points;
    }
    let mut rounded = vec![points[0]];
    for tri in points.windows(3) {
        let pivot = tri[1];
        let trim = |p: DVec2| pivot.lerp(p, (1.5 / pivot.distance(p)).min(0.4));
        let (a, b) = (trim(tri[0]), trim(tri[2]));
        for i in 0..=6 {
            let t = i as f64 / 6.;
            rounded.push(a.lerp(pivot, t).lerp(pivot.lerp(b, t), t));
        }
    }
    rounded.push(*points.last().unwrap());
    if world
        .sites
        .values()
        .any(|s| s.obstacle_on(level) && s.blocks(&rounded))
        || world.terrace.is_some_and(|t| t.blocks_road(&rounded))
        || world.spans.values().any(|s| s.blocks_road(&rounded))
        || world
            .grading()
            .is_some_and(|(plan, bench)| plan.blocks_road(&rounded, bench))
    {
        points
    } else {
        rounded
    }
}

// Share one visibility graph across every start for this set of targets.
// Extra corner space lets wider roads turn without clipping a footprint.
struct Visibility {
    index: Index,
    bounds: Vec<Rect>,
    corners: Vec<DVec2>,
}

/// A deck's footprint padded by a clearance, along the deck, so a diagonal
/// one blocks only the ground it covers.
fn slab(deck: &crate::terrain::Deck, pad: f64) -> Rect {
    Rect::strip(deck.a, deck.b, deck.half).expanded(pad)
}

impl Visibility {
    fn new(world: &World, clearance: f64, extra: f64, level: &str) -> Self {
        let obstacles = world.sites.values().filter(|s| s.obstacle_on(level));
        let mut bounds: Vec<_> = obstacles.clone().map(|s| s.padded(clearance)).collect();
        let mut corners: Vec<_> = obstacles
            .flat_map(|s| s.padded(clearance + extra).corners())
            .collect();
        if let Some(t) = world.terrace {
            bounds.extend(t.blocked(clearance).map(Rect::from));
            let [_, _, right, left] = t.blocked(clearance + extra)[1].corners();
            corners.extend([left, right]);
        }
        for (id, r) in world.spans.iter() {
            if level == GROUND {
                bounds.extend(r.ground_barriers(clearance).map(Rect::from));
            } else if level == id {
                bounds.extend(r.bounds().rim(clearance).map(Rect::from));
            } else {
                continue;
            }
            if let Some(f) = r.flight() {
                let [_, _, right, left] = f.bounds(clearance + extra).corners();
                corners.extend([left, right]);
            }
            let b = r.extent();
            corners.extend(
                Bounds {
                    min: b.min - clearance - extra,
                    max: b.max + clearance + extra,
                }
                .corners(),
            );
        }
        // A door approach keeps off decks: it meets a road where the road
        // is on the ground, never on a deck's side or under it.
        let decks = world
            .relief
            .as_ref()
            .map(|f| &f.decks)
            .or(world.streamed_decks.as_ref())
            .into_iter()
            .flat_map(|ds| ds.iter());
        for deck in decks.filter(|_| level == GROUND) {
            bounds.push(slab(deck, clearance));
            corners.extend(slab(deck, clearance + extra).corners());
        }
        if let Some((plan, bench)) = world.grading() {
            bounds.extend(plan.ungraded(bench, clearance).into_iter().map(Rect::from));
            corners.extend(
                plan.ungraded(bench, clearance + extra)
                    .iter()
                    .flat_map(Bounds::corners),
            );
        }
        Self {
            index: Index::new(&bounds.iter().map(|b| b.bounds()).collect::<Vec<_>>()),
            bounds,
            corners,
        }
    }

    fn blocked(&self, a: DVec2, b: DVec2) -> bool {
        self.index
            .candidates(Bounds::segment(a, b))
            .any(|i| self.bounds[i].cuts(a, b))
    }

    fn router(&self, roads: &[&[DVec2]]) -> impl Fn(DVec2) -> Option<(f64, Vec<DVec2>)> {
        #[cfg(test)]
        ROUTERS.set(ROUTERS.get() + 1);
        // A full reverse search serves every entrance for this exact road
        // set. A different set needs a fresh cache, even on failure.
        let full = OnceCell::new();
        let budget = Cell::new(self.corners.len().saturating_pow(2));
        move |start| {
            #[cfg(test)]
            SOLVES.set(SOLVES.get() + 1);
            let near = nearest(start, roads)?;
            if !self.blocked(start, near.next) {
                let mut path = vec![start];
                if near.next != start {
                    path.push(near.next);
                }
                return Some((near.distance, path));
            }
            // Every corner on a path of length <= radius lies within that
            // distance of the start. Double until proven optimal or exhaustive.
            // Keep original corner order for deterministic equal-length detours.
            let mut radius = (near.distance * 1.5).max(4.);
            loop {
                let mut corners: Vec<_> = self
                    .corners
                    .iter()
                    .copied()
                    .filter(|p| p.distance_squared(start) <= radius * radius)
                    .collect();
                if full.get().is_some() || corners.len() == self.corners.len() {
                    return self.detour(start, roads, &self.corners, &full);
                }
                // A reachable endpoint has to be in the same disc. Even
                // without obstacles, reaching a corner and then the closest
                // road must fit the budget too. These are lower bounds only.
                let local: Vec<_> = roads
                    .iter()
                    .flat_map(|r| r.windows(2))
                    .filter(|pair| project(start, pair).distance <= radius)
                    .collect();
                corners.retain(|p| {
                    nearest(*p, &local)
                        .is_some_and(|next| p.distance(start) + next.distance <= radius)
                });
                // Cap cumulative local corner pairs at one full search.
                // An absolute cutoff penalizes isolated detours in large towns.
                let remaining = budget.get().saturating_sub(corners.len().saturating_pow(2));
                budget.set(remaining);
                if remaining == 0 {
                    return self.detour(start, roads, &self.corners, &full);
                }
                let result = self.detour(start, &local, &corners, &OnceCell::new());
                if result.as_ref().is_some_and(|(d, _)| *d < radius - 1e-8) {
                    return result;
                }
                radius *= 2.;
            }
        }
    }

    fn detour(
        &self,
        start: DVec2,
        roads: &[&[DVec2]],
        corners: &[DVec2],
        cache: &OnceCell<Vec<Option<Link>>>,
    ) -> Option<(f64, Vec<DVec2>)> {
        let improve = |best: &mut Option<Link>, from: DVec2, candidate: Link| {
            if best
                .as_ref()
                .is_none_or(|old| candidate.distance < old.distance)
                && !self.blocked(from, candidate.next)
            {
                *best = Some(candidate);
            }
        };
        let direct = |p| {
            let mut best = None;
            for candidate in projections(p, roads) {
                improve(&mut best, p, candidate);
            }
            best
        };
        let via = |from: DVec2, i: usize, remaining: f64| Link {
            distance: from.distance(corners[i]) + remaining,
            next: corners[i],
            corner: Some(i),
        };
        // Multi-source Dijkstra from the roads back to every corner.
        let links = cache.get_or_init(|| {
            let mut links: Vec<_> = corners.iter().copied().map(direct).collect();
            let mut settled = vec![false; corners.len()];
            while let Some((i, distance)) = links
                .iter()
                .enumerate()
                .filter(|(i, _)| !settled[*i])
                .filter_map(|(i, l)| Some((i, l.as_ref()?.distance)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
            {
                settled[i] = true;
                for (j, &point) in corners.iter().enumerate() {
                    if !settled[j] {
                        improve(&mut links[j], point, via(point, i, distance));
                    }
                }
            }
            links
        });
        let mut best = direct(start);
        for (i, link) in links.iter().enumerate() {
            if let Some(link) = link {
                improve(&mut best, start, via(start, i, link.distance));
            }
        }
        let mut path = vec![start];
        let mut link = best.as_ref()?;
        let length = link.distance;
        loop {
            if path.last() != Some(&link.next) {
                path.push(link.next);
            }
            let Some(i) = link.corner else {
                return Some((length, path));
            };
            link = links[i].as_ref().unwrap();
        }
    }
}

fn projections(from: DVec2, roads: &[&[DVec2]]) -> impl Iterator<Item = Link> {
    roads
        .iter()
        .flat_map(|r| r.windows(2))
        .map(move |pair| project(from, pair))
}

/// The shortest line between two points round every obstacle, with this
/// clearance and `extra` room at the turns.
pub(crate) fn detour(
    world: &World,
    clearance: f64,
    extra: f64,
    from: DVec2,
    to: DVec2,
) -> Option<Vec<DVec2>> {
    let graph = Visibility::new(world, clearance, extra, GROUND);
    graph.router(&[&[to, to]])(from).map(|(_, line)| line)
}

pub(crate) fn closest(from: DVec2, road: &[DVec2]) -> DVec2 {
    nearest(from, &[road])
        .expect("validated road has at least one segment")
        .next
}

fn project(from: DVec2, pair: &[DVec2]) -> Link {
    #[cfg(test)]
    PROJECTIONS.set(PROJECTIONS.get() + 1);
    let delta = pair[1] - pair[0];
    let t = if delta == DVec2::ZERO {
        0.
    } else {
        (from - pair[0]).dot(delta) / delta.length_squared()
    };
    let next = pair[0] + delta * t.clamp(0., 1.);
    Link {
        distance: from.distance(next),
        next,
        corner: None,
    }
}

fn nearest(from: DVec2, roads: &[&[DVec2]]) -> Option<Link> {
    projections(from, roads).min_by(|a, b| a.distance.total_cmp(&b.distance))
}

#[cfg(all(test, debug_assertions))]
thread_local! { static CLIPS: Cell<usize> = const { Cell::new(0) }; }

#[cfg(test)]
thread_local! { pub(crate) static PAIRS: Cell<usize> = const { Cell::new(0) }; }

#[test]
fn round_bends_filters_the_same_projection_by_owner() {
    let mut s = crate::Session::default();
    s.execute(
        serde_json::from_str(
            r#"{"op":"map","plan":{"sites":{},"spans":{
        "pass":{"center":[0,0],"size":[64,32],"height":5,"clear_height":4.5,"opening_width":10}
    }}}"#,
        )
        .unwrap(),
    )
    .unwrap();
    // Test the setback filter alone, not whether a ground road can be
    // installed on a shoulder. The opening and rim are far from this bend.
    let bend = vec![
        DVec2::new(-20., 8.),
        DVec2::new(-14., 8.),
        DVec2::new(-14., 2.),
    ];
    let mut rock = Site::new([-17.25, 4.75], [4., 4.], None);
    rock.prop = Some(crate::Prop::Boulder);
    rock.level = Some("pass".into());
    s.world.place("rock".into(), rock.clone()).unwrap();
    assert_eq!(round_bends(&s.world, "pass", bend.clone()), bend);
    let rounded = round_bends(&s.world, GROUND, bend.clone());
    assert_eq!(rounded.get(4), Some(&DVec2::new(-14.375, 7.625)));

    rock.level = None;
    s.world.place("rock".into(), rock).unwrap();
    assert_eq!(round_bends(&s.world, GROUND, bend.clone()), bend);
}

#[cfg(test)]
thread_local! {
    static ROUTERS: Cell<usize> = const { Cell::new(0) };
    static SOLVES: Cell<usize> = const { Cell::new(0) };
    static FEEDER_CHECKS: Cell<usize> = const { Cell::new(0) };
    static PROJECTIONS: Cell<usize> = const { Cell::new(0) };
}

#[test]
fn rim_retry_junction_at_a_shared_end_depends_on_direction() {
    let cut = DVec2::new(-13., -9.);
    let landing = DVec2::new(-18., -9.);
    let mid = (cut + landing) * 0.5;
    for (a, b, risk) in [
        (cut, cut + DVec2::X, false),
        (cut, mid, true),
        (landing, landing - DVec2::X, false),
        (landing, mid, true),
        (cut, landing, true),
        (cut, cut, false),
        (landing, landing, false),
        (mid, mid, true),
    ] {
        for p in [[a, b], [b, a]] {
            assert_eq!(risks_junction(cut, landing, &p), risk, "{p:?}");
        }
    }
}

#[test]
fn rim_retry_guard_counts_the_upper_crossing_between_its_portals() {
    // Isolate substitution from the auction: supply a winning retry
    // across the deck and a feeder that would bypass its middle.
    let mut s = crate::Session::default();
    let map = include_str!("../scenes/terrace-rim.jsonl")
        .lines()
        .next()
        .unwrap();
    s.execute(serde_json::from_str(map).unwrap()).unwrap();
    let start = DVec2::new(-4., 0.);
    let landing = DVec2::new(4., 0.);
    let join = DVec2::new(1., 1.);
    let feeder = [landing, join];
    let points = [start, landing];
    let mut roads = [points.to_vec()];
    let mut retries = [Retry {
        index: 0,
        portal: 0,
        points,
    }];
    shorten_retries(
        &s.world,
        "pass",
        &[&feeder, &[landing; 2]],
        1,
        &mut roads,
        &mut retries,
        |_, _| true,
    );
    // Neither end of the upper crossing touches the retry, but [0,0] does.
    assert_eq!(roads[0], points);
}

#[test]
fn rim_retries_share_the_unchanged_road_set() {
    // All starts are at z=-9. The nearest portal to the four eastern
    // starts is x=-5, but reaching it would run along the rim. They
    // must retry west to the stair, losing to each 24 m western link.
    let mut session = crate::Session::default();
    let map = include_str!("../scenes/terrace-rim.jsonl")
        .lines()
        .next()
        .unwrap();
    let crate::Command::Map { mut plan } = serde_json::from_str(map).unwrap() else {
        unreachable!()
    };
    plan.auto_roads = true;
    plan.roads.clear();
    plan.sites.clear();
    plan.spans.get_mut("pass").unwrap().north_terrace_x = Some(-5.);
    for (stair, width, starts, expected, max_solves, feeder_checks, max_projections) in [
        (
            -146.,
            4.,
            &[-8., -14., -20., -26., -50., -74., -98., -122.][..],
            &[
                [-122., -146.],
                [-98., -122.],
                [-74., -98.],
                [-50., -74.],
                // Keep following the branch back to the same stair.
                // Neither the 24 m retry nor the last 6 m retry
                // should duplicate any of the roads already built.
                [-26., -50.],
                [-20., -26.],
                [-14., -20.],
                [-8., -14.],
            ][..],
            10,    // Eight first attempts and two shorter joins.
            1..=7, // One landing: classify each earlier stroke at most once.
            416,   // Including feeder walks and both doorstep projections.
        ),
        // At x=-9 the new road and the rejected portal are both 4 m
        // away. Generated roads precede portals, so the retry must expire.
        (
            -19.,
            2.,
            &[-9., -13.][..],
            &[[-13., -19.], [-9., -13.]][..],
            3,
            0..=0, // A new primary, not a shortened retry.
            32,
        ),
    ] {
        let mut plan = plan.clone();
        plan.terrace.as_mut().unwrap().stair_x = stair;
        for (i, &x) in starts.iter().enumerate() {
            plan.sites.insert(
                format!("house{i}"),
                Site::new([x, -13.25], [width, 4.], Some(Side::South)),
            );
        }
        session.execute(crate::Command::Map { plan }).unwrap();
        ROUTERS.set(0);
        SOLVES.set(0);
        FEEDER_CHECKS.set(0);
        PROJECTIONS.set(0);
        let roads = generate_on(&session.world, GROUND);
        assert_eq!(roads.len(), expected.len());
        for (road, pair) in roads.iter().zip(expected) {
            assert_eq!(road, &pair.map(|x| DVec2::new(x, -9.)));
        }
        let (routers, solves) = (ROUTERS.get(), SOLVES.get());
        let checks = FEEDER_CHECKS.get();
        let projections = PROJECTIONS.get();
        eprintln!(
            "{} starts: {routers} routers, {solves} solves, {checks} feeder checks, {projections} projections",
            starts.len()
        );
        assert!((1..=roads.len()).contains(&routers), "{routers} routers");
        assert!((1..=max_solves).contains(&solves), "{solves} solves");
        assert!(feeder_checks.contains(&checks), "{checks} feeder checks");
        assert!(projections <= max_projections, "{projections} projections");
    }
}

#[cfg(all(test, debug_assertions))]
#[test]
fn routing_work_budget_for_local_and_shared_detours() {
    // Count exact footprint clips, not milliseconds on a shared runner.
    let measure = |world: &World, entrances, limit| {
        CLIPS.set(0);
        let map = world.snapshot();
        let clips = CLIPS.get();
        assert_eq!(map.paths.len(), entrances);
        assert!(map.paths.values().all(Option::is_some));
        eprintln!("{entrances} entrances: {clips} clips");
        assert!(
            (1..=limit).contains(&clips),
            "{clips} footprint clips (budget {limit})"
        );
    };
    let mut town = crate::Session::default();
    town.execute(
        serde_json::from_str(include_str!("../scenes/town.jsonl").lines().next().unwrap()).unwrap(),
    )
    .unwrap();
    town.world
        .place("block".into(), Site::new([-71.75, -48.25], [1., 1.], None))
        .unwrap();
    assert!(
        town.world.snapshot().paths["bakery"]
            .as_ref()
            .unwrap()
            .len()
            > 3
    );
    measure(&town.world, 112, 1_000);
    town.world.roads.clear();
    town.world.auto_roads = true;
    measure(&town.world, 112, 4_000_000);

    let mut wall = World::default();
    wall.roads.insert(
        "main".into(),
        Road::Plain(vec![DVec2::new(-200., -20.), DVec2::new(200., -20.)]),
    );
    wall.place("wall".into(), Site::new([0., 0.], [380., 6.], None))
        .unwrap();
    for i in 0..96 {
        let center = [f64::from(i % 24 - 12) * 8., 10. + f64::from(i / 24) * 8.];
        wall.place(
            format!("hut{i}"),
            Site::new(center, [4., 4.], Some(Side::North)),
        )
        .unwrap();
    }
    measure(&wall, 96, 400_000);
}

#[test]
fn local_detours_match_a_full_corner_search() {
    let mut world = World::default();
    for (i, p) in [
        [-6., 0.],
        [0., 0.],
        [6., 0.],
        [-3., 5.],
        [3., 5.],
        [0., 10.],
        [20., 12.],
    ]
    .into_iter()
    .enumerate()
    {
        world
            .place(format!("block{i}"), Site::new(p, [3., 3.], None))
            .unwrap();
    }
    let road = [DVec2::new(-16., -4.), DVec2::new(16., -4.)];
    let roads = [road.as_slice()];
    let graph = Visibility::new(&world, SETBACK, 0., GROUND);
    let route = graph.router(&roads);
    let mut blocked = 0;
    for x in -18..=18 {
        for z in [3., 8., 13.] {
            let start = DVec2::new(f64::from(x), z);
            let end = nearest(start, &roads).unwrap().next;
            let obstructed = graph.bounds.iter().any(|b| b.cuts(start, end));
            assert_eq!(graph.blocked(start, end), obstructed);
            if obstructed {
                blocked += 1;
                let expected = graph.detour(start, &roads, &graph.corners, &OnceCell::new());
                assert_eq!(graph.router(&roads)(start), expected);
                assert_eq!(route(start), expected);
            }
        }
    }
    assert!(blocked > 40);
}
