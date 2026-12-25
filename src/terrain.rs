//! Terrain queries use the same treads and hillside facets as the renderer.
mod calm_reach;
mod hydrology;
mod relief;
mod span;
use crate::{Part, World, geometry::Cast, spatial::Bounds};
pub use calm_reach::{CalmReach, GradeContact};
use glam::{DVec2, DVec3, Vec3Swizzles};
pub use hydrology::{Hydrology, PAINTABLE, Paint, Spillway, Stroke, WaterInput};
pub(crate) use hydrology::{River, Sample};
pub(crate) use relief::{
    Arch, BENT_CAP, BENT_FOOT, Deck, Decks, Field, Form, Ground, Lattice, Mover, PIER_LID, Steps,
    lip, paint_ribbon, stands_clear,
};
pub use relief::{Bench, DeckPlan, Earthwork, Fill, Incline, Masonry, Relief, Step};
#[cfg(feature = "viewer")]
pub(crate) use relief::{CART_GRADE, crossing_kits};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use span::{Bank, Crossing, GROUND, NorthSouthBank, Span, SpanOrientation};
pub(crate) use span::{Spans, Transition};

pub(crate) const HALF_WIDTH: f64 = 1.25;
const RUN: f64 = 0.5;
const RISE: f64 = 0.18;

/// Horizontal velocity in m/s; discharge in litres/s. Damp banks
/// retain wetness but have no surface, current or channel discharge.
#[derive(Debug, Serialize)]
pub struct Water {
    pub at: DVec2,
    pub bed_elevation: f64,
    pub surface_elevation: Option<f64>,
    pub depth: f64,
    pub current: DVec2,
    pub discharge_lps: f64,
    pub wetness: f64,
}

impl Water {
    fn dry(at: DVec2, bed_elevation: f64) -> Self {
        Self {
            at,
            bed_elevation,
            surface_elevation: None,
            depth: 0.,
            current: DVec2::ZERO,
            discharge_lps: 0.,
            wetness: 0.,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Terrace {
    pub edge_z: f64,
    pub stair_x: f64,
    /// 2..24 treads; each has a 0.5 m run and 0.18 m rise.
    pub steps: u32,
}

crate::state::state!(plain Bench);

impl crate::fingerprint::Canonical for Bench {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        "bench.v1".feed(out);
        self.min.feed(out);
        self.max.feed(out);
        if let Some(r) = self.incline {
            "incline.v1".feed(out);
            r.inland.feed(out);
            r.ends.feed(out);
            r.heights.feed(out);
            if let Some(s) = r.step {
                "step.v1".feed(out);
                s.foot.feed(out);
                s.brow.feed(out);
                s.wall.name().feed(out);
            }
        }
        if let Some([min, max]) = self.landing {
            "landing.v1".feed(out);
            min.feed(out);
            max.feed(out);
        }
    }
}

impl crate::fingerprint::Canonical for Relief {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        let Relief {
            seed,
            peak,
            half_pass,
            side,
            age,
        } = self;
        seed.feed(out);
        peak.feed(out);
        half_pass.feed(out);
        side.feed(out);
        // Young land keeps the hash it had before age was an input.
        if *age != 0. {
            age.feed(out);
        }
    }
}

crate::fingerprint::record!(Fill: toe, end, top);
crate::fingerprint::record!(Earthwork: max_grade, max_cut, max_fill, cut_slope, fill_slope, shoulder);

impl crate::fingerprint::Canonical for Vec<Fill> {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        // Old plans go straight to hydrology's option tag (0 or 1).
        if !self.is_empty() {
            // Restore hashes the input before validation. Apply the
            // same zero rule, without changing the order in inspect.
            let mut fills = self.clone();
            for fill in &mut fills {
                fill.normalize_top();
            }
            fills.sort_unstable_by_key(|f| (f.toe, f.end, f.top.to_bits()));
            255u8.feed(out);
            fills.as_slice().feed(out);
        }
    }
}

impl crate::fingerprint::Canonical for Hydrology {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        let Hydrology {
            spillway,
            water,
            paint,
        } = self;
        spillway.feed(out);
        match *water {
            // Direct runoff keeps the hash it had before rainfall existed.
            WaterInput::Runoff(mm) => mm.feed(out),
            // No legal runoff is u16::MAX, so this prefix is rainfall's own.
            WaterInput::Rainfall(mm) => {
                u16::MAX.feed(out);
                mm.feed(out);
            }
        }
        // An unpainted plan keeps the hash it had before paint existed.
        if !paint.is_blank() {
            254u8.feed(out);
            for layer in paint.layers() {
                layer.as_slice().feed(out);
            }
        }
    }
}

crate::fingerprint::record!(Spillway: id, at, release_lps);
crate::fingerprint::record!(Terrace: edge_z, stair_x, steps);

impl crate::fingerprint::Canonical for Span {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        let Self {
            center,
            size,
            height,
            clear_height,
            opening_width,
            stair_x,
            west_bank,
            east_bank,
            orientation,
            north_bank,
            south_bank,
            north_terrace_x,
            resolved_north_z: _, // Derived from center, size and the plan terrace.
        } = self;
        center.feed(out);
        size.feed(out);
        height.feed(out);
        clear_height.feed(out);
        opening_width.feed(out);
        stair_x.feed(out);
        west_bank.feed(out);
        east_bank.feed(out);
        // 0 and 1 already begin the two plain orientations. Prefix the
        // attached variant only, preserving every legacy v1 plan byte.
        if let Some(x) = north_terrace_x {
            2u8.feed(out);
            x.feed(out);
        }
        orientation.feed(out);
        north_bank.feed(out);
        south_bank.feed(out);
    }
}

crate::fingerprint::record!(Bank: length, height, link_z);
crate::fingerprint::record!(NorthSouthBank: length, height, link_x);
crate::fingerprint::tags!(SpanOrientation { EastWest = 0, NorthSouth = 1 });

#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    Shelf,
    Tread,
    Shoulder,
    Cap,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Slab {
    pub min: DVec3,
    pub max: DVec3,
    role: Role,
}

impl Terrace {
    pub(crate) fn validate(self) -> Result<(), String> {
        if !(2..=24).contains(&self.steps) || !self.landings().into_iter().all(crate::in_bounds) {
            return Err("terrace needs 2..24 steps with both landings within +/-10000 m".into());
        }
        Ok(())
    }

    pub(crate) fn flight(self) -> Flight {
        Flight {
            edge_z: self.edge_z,
            stair_x: self.stair_x,
            steps: self.steps,
            height: self.rise(),
            rise: RISE,
        }
    }

    pub(crate) fn toe(self) -> f64 {
        self.flight().toe()
    }

    pub(crate) fn rise(self) -> f64 {
        RISE * f64::from(self.steps)
    }

    pub(crate) fn landings(self) -> [DVec2; 2] {
        self.flight().landings()
    }

    fn shelf(self) -> Slab {
        Slab {
            min: DVec3::new(-30000., 0., -30000.),
            max: DVec3::new(30000., self.rise(), self.edge_z),
            role: Role::Shelf,
        }
    }

    pub(crate) fn slabs(self) -> impl Iterator<Item = Slab> {
        std::iter::once(self.shelf()).chain(self.flight().treads())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Flight {
    pub edge_z: f64,
    pub stair_x: f64,
    pub steps: u32,
    height: f64,
    rise: f64,
}

impl Flight {
    // Both neighbours must compute a riser's coordinate in the same order.
    fn edge(self, i: u32) -> f64 {
        self.edge_z + RUN * f64::from(i)
    }

    pub(crate) fn toe(self) -> f64 {
        self.edge(self.steps)
    }

    pub(crate) fn landings(self) -> [DVec2; 2] {
        [self.edge_z - 1., self.toe() + 1.].map(|z| DVec2::new(self.stair_x, z))
    }

    pub(crate) fn treads(self) -> impl DoubleEndedIterator<Item = Slab> {
        (0..self.steps).map(move |i| {
            // Dividing the deck height into rises and multiplying back can lose an ULP.
            let y = if i == 0 {
                self.height
            } else {
                self.rise * f64::from(self.steps - i)
            };
            Slab {
                min: DVec3::new(self.stair_x - HALF_WIDTH, 0., self.edge(i)),
                max: DVec3::new(self.stair_x + HALF_WIDTH, y, self.edge(i + 1)),
                role: Role::Tread,
            }
        })
    }

    // Use the walk surface's slab order and edge ownership, not the
    // body's Y or a rounded tread index. Only inset at real risers.
    pub(crate) fn seat_foot(self, p: &mut DVec3, inset: f64) -> bool {
        if !(self.stair_x - HALF_WIDTH..=self.stair_x + HALF_WIDTH).contains(&p.x)
            || !(self.edge_z..=self.toe() + 1.).contains(&p.z)
        {
            return false;
        }
        if p.z >= self.toe() {
            p.z = p.z.max(self.toe() + inset);
            p.y = 0.;
        } else {
            let slab = self
                .treads()
                .find(|s| s.contains(p.xz()))
                .expect("contiguous treads cover [edge_z, toe) across the full stair width");
            // The first tread is flush with the deck or shelf.
            let flush = slab.min.z == self.edge_z;
            p.z = crate::basis::tread_station(p.z, [slab.min.z, slab.max.z], inset, flush);
            p.y = slab.max.y;
        }
        true
    }

    pub(crate) fn append(self, path: &mut Vec<DVec3>, center_y: f64, width: f64, up: bool) {
        // Lift wide bodies before the leading edge touches the second riser.
        let shift = (width * 0.5 - RUN + 0.001).max(0.);
        let first = path.len();
        for slab in self.treads() {
            let edge = DVec3::new(self.stair_x, center_y + slab.max.y, slab.max.z + shift);
            path.extend([edge, edge - DVec3::Y * self.rise]);
        }
        if up {
            path[first..].reverse();
        }
    }
}

#[test]
fn stair_treads_partition_every_flight_up_to_the_toe() {
    let edges = [0.001, 0.1, 0.3, 0.7, -0.3, 123.4, -9999., 9976.];
    for edge_z in edges
        .into_iter()
        .chain((-100..=100).map(|k| 1e-3 * f64::from(k)))
    {
        // Terrace: 2..=24. Span: ceil(height / 0.18), up to 45.
        for steps in 2..=45 {
            let flight = Flight {
                edge_z,
                stair_x: -0.3,
                steps,
                rise: RISE,
                height: RISE * f64::from(steps),
            };
            let mut edge = edge_z;
            for slab in flight.treads() {
                assert_eq!(edge.to_bits(), slab.min.z.to_bits(), "{edge_z} / {steps}");
                assert!(slab.min.z < slab.max.z);
                for x in [flight.stair_x - HALF_WIDTH, flight.stair_x + HALF_WIDTH] {
                    assert!(slab.contains(DVec2::new(x, edge)));
                    assert!(!slab.contains(DVec2::new(x, slab.max.z)));
                }
                edge = slab.max.z;
            }
            assert_eq!(edge.to_bits(), flight.toe().to_bits(), "{edge_z} / {steps}");
        }
    }
}

impl Slab {
    fn footprint(&self) -> Bounds {
        crate::spatial::projection([self.min, self.max])
    }

    fn part(&self) -> Part {
        match self.role {
            Role::Shelf => Part::Terrace,
            Role::Tread => Part::Stairs,
            Role::Shoulder | Role::Cap => Part::Span,
        }
    }

    fn contains(&self, p: DVec2) -> bool {
        // Landings own both ends: shelf first at edge_z, ground at toe.
        // Within a flight the lower (south) tread owns a shared riser.
        self.footprint().contains(p) && (self.role != Role::Tread || p.y < self.max.z)
    }
}

pub struct Support<'a> {
    pub level: &'a str,
    pub elevation: f64,
    pub part: Option<Part>,
}

impl Support<'static> {
    pub(crate) fn relief(elevation: f64) -> Self {
        Self {
            elevation,
            level: GROUND,
            part: (elevation != 0.).then_some(Part::Relief),
        }
    }
}

impl World {
    pub fn water(&self, p: DVec2) -> Water {
        // A bank replaces the ground, unlike a deck over a passage.
        if let Some(f) = &self.relief
            && p.abs().max_element() <= f64::from(f.plan.half())
            && self.bank_at(p).is_none()
            && !f.fills.iter().any(|fill| fill.bounds().contains(p))
        {
            f.grid.map_water(i32::from(f.plan.side), p)
        } else {
            Water::dry(p, self.base_surface(p).0)
        }
    }

    // Outside complete stair links, a raised support is convex. On lower
    // ground intersect the swept square with the non-walkable regions in
    // the same time coordinates as the body sweep, not at a guessed height.
    pub(crate) fn supports_leg(
        &self,
        level: &str,
        cast: Cast,
        end: DVec3,
        stop: Option<&(f64, crate::Hit)>,
    ) -> bool {
        let a = cast.start.xz();
        let b = stop.map_or(end.xz(), |(_, hit)| hit.position.xz());
        let half = cast.half.x;
        let fits = |bounds: Bounds| {
            [a, b]
                .into_iter()
                .all(|p| (p - half).cmpge(bounds.min).all() && (p + half).cmple(bounds.max).all())
        };
        if level != GROUND {
            return fits(self.spans[level].bounds());
        }
        if let Some(bank) = self.bank_at(a) {
            return fits(bank.footprint());
        }
        let stop = stop.map(|(t, _)| *t);
        let cast = Cast {
            limit: stop.unwrap_or(cast.limit),
            ..cast
        };
        enum Obstacle {
            Solid(Slab),
            Stairs(Flight),
        }
        let overlaps = |obstacle: Obstacle| {
            let bounds = match &obstacle {
                Obstacle::Solid(s) => s.footprint(),
                Obstacle::Stairs(f) => f.bounds(0.),
            };
            let lo = DVec3::new(bounds.min.x, f64::NEG_INFINITY, bounds.min.y);
            let hi = DVec3::new(bounds.max.x, f64::INFINITY, bounds.max.y);
            let Some((enter, exit)) = cast.interval([lo, hi]) else {
                return false;
            };
            // The toe itself is ground (Slab::contains). Exclude a
            // parallel touch or an isolated contact on that south edge.
            if matches!(obstacle, Obstacle::Stairs(_)) {
                let south = bounds.max.y + half;
                if (cast.delta.z == 0. && a.y == south)
                    || (cast.delta.z != 0.
                        && enter == exit
                        && enter == (south - a.y) / cast.delta.z)
                {
                    return false;
                }
            }
            // Only tangency at the stop is legal, never an initial
            // penetration. Each touching obstacle must itself block the
            // body, regardless of which simultaneous hit was reported.
            let starts_inside =
                a.cmpgt(bounds.min - half).all() && a.cmplt(bounds.max + half).all();
            if Some(enter) != stop || starts_inside {
                return true;
            }
            let blocks = |s: Slab| cast.touches_at([s.min, s.max], enter);
            match obstacle {
                Obstacle::Solid(s) => !blocks(s),
                Obstacle::Stairs(f) => !f.treads().any(blocks),
            }
        };
        if let Some(t) = self.terrace {
            if a.y <= t.edge_z {
                return a.y.max(b.y) + half <= t.edge_z;
            }
            if overlaps(Obstacle::Solid(t.shelf())) || overlaps(Obstacle::Stairs(t.flight())) {
                return false;
            }
        }
        !self.spans.values().any(|span| {
            span.slabs()
                .into_iter()
                .any(|s| s.role == Role::Shoulder && overlaps(Obstacle::Solid(s)))
                || span.flight().is_some_and(|f| overlaps(Obstacle::Stairs(f)))
        }) && !self
            .spans
            .banks()
            .iter()
            .any(|&s| overlaps(Obstacle::Solid(s)))
    }

    fn span_solids(
        &self,
        include: impl Fn(&str, &Span) -> bool,
    ) -> impl Iterator<Item = (&str, &Span, Slab)> {
        self.spans
            .iter()
            .filter(move |(id, span)| include(id, span))
            .flat_map(|(id, span)| {
                span.slabs()
                    .into_iter()
                    .chain(span.flight().into_iter().flat_map(Flight::treads))
                    .map(move |s| (id.as_str(), span, s))
            })
    }

    // Surface, pick, hit and motion replies share the legacy omission rule.
    // The route graph always keeps its explicit owners.
    pub(crate) fn level_tag<'a>(&self, owner: &'a str) -> Option<&'a str> {
        (!self.spans.is_empty()).then_some(owner)
    }

    fn upper_at(&self, p: DVec2, requested: Option<&str>) -> Option<(&str, &Span, Slab)> {
        self.span_solids(|id, span| {
            requested.is_none_or(|name| name == id) && span.footprint().any(|b| b.contains(p))
        })
        .find(|(_, _, s)| s.contains(p))
    }

    fn outside_span(id: &str) -> String {
        format!("point outside span {id} or unknown level")
    }

    /// Resolve a walking surface, rejecting an unspecified ID at an overlap.
    pub fn surface_at(&self, p: DVec2, requested: Option<&str>) -> Result<Support<'_>, String> {
        let named = requested.filter(|&level| level != GROUND);
        // The deck owns the closed rim even beside an equal-height bank.
        // The strict opening, not the height, decides if ground is available.
        if let Some((level, span, slab)) = self.upper_at(p, named) {
            match (requested, span.over_passage(p)) {
                (None, true) => {
                    return Err(format!(
                        "ambiguous surface: specify level ground or {level}"
                    ));
                }
                (Some(GROUND), true) => {}
                (Some(GROUND), _) => {
                    return Err(format!("ground is inside solid rock or stairs of {level}"));
                }
                _ => {
                    return Ok(Support {
                        level,
                        elevation: slab.max.y,
                        part: Some(slab.part()),
                    });
                }
            }
        } else if let Some(id) = named {
            return Err(Self::outside_span(id));
        }
        let (elevation, part) = self.base_surface(p);
        Ok(Support {
            level: GROUND,
            elevation,
            part,
        })
    }

    /// Topmost support (e.g. for seating plots). Use surface_at for walking.
    pub fn surface(&self, p: DVec2) -> (f64, Option<Part>) {
        self.upper_at(p, None).map_or_else(
            || self.base_surface(p),
            |(_, _, slab)| (slab.max.y, Some(slab.part())),
        )
    }

    // Network points already have a validated owner. In particular a
    // tunnel vertex must not be lifted onto the deck above it.
    pub(crate) fn road_height(&self, p: DVec2, level: &str) -> f64 {
        if level == GROUND {
            self.base_surface(p).0
        } else {
            self.spans[level].top()
        }
    }

    pub(crate) fn bank_at(&self, p: DVec2) -> Option<&Slab> {
        self.spans.banks().iter().find(|s| s.contains(p))
    }

    fn base_surface(&self, p: DVec2) -> (f64, Option<Part>) {
        if let Some(bank) = self.bank_at(p) {
            return (bank.max.y, Some(bank.part()));
        }
        if let Some(field) = &self.relief {
            let support = Support::relief(field.height(p));
            return (support.elevation, support.part);
        }
        if let Some(t) = self.terrace {
            for s in t.slabs() {
                if s.contains(p) {
                    return (s.max.y, Some(s.part()));
                }
            }
        }
        (0., None)
    }

    pub(crate) fn land_hit(&self, cast: crate::geometry::Cast) -> Option<(f64, Part, &str)> {
        self.visible_land_hit(cast, None, None)
    }

    // A bank fills its box. The first entry can be the top or a vertical
    // face, including when a different span hides it from the eye.
    pub(crate) fn bank_hit(&self, cast: Cast) -> Option<(f64, Part, &str)> {
        self.spans
            .banks()
            .iter()
            .filter_map(|s| cast.entry([s.min, s.max]).map(|t| (t, s.part(), GROUND)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    fn visible_slabs(
        &self,
        cast: Cast,
        cutaway: Option<&str>,
    ) -> impl Iterator<Item = (&str, Slab)> {
        self.terrace
            .into_iter()
            .flat_map(Terrace::slabs)
            .map(|s| (GROUND, s))
            .chain(
                self.span_solids(move |_, span| cast.reaches(span.envelope()))
                    .map(|(id, _, slab)| (id, slab))
                    .filter(move |(id, s)| cutaway != Some(*id) || s.role != Role::Cap),
            )
    }

    // Subtracting a distant ray origin can give adjacent faces the same
    // entry time. Only at t=1 do we know the pixel's point independently.
    pub(crate) fn land_at_aim(
        &self,
        cast: Cast,
        aim: DVec3,
        cutaway: Option<&str>,
    ) -> Option<(DVec3, Option<Part>, &str)> {
        let Some((id, slab)) = self
            .visible_slabs(cast, cutaway)
            .chain(self.spans.banks().iter().map(|&s| (GROUND, s)))
            .filter(|(_, s)| cast.entry([s.min, s.max]) == Some(1.))
            // Prefer a containing footprint. Deck first at a shared rim
            // restates surface_at's order: span validation keeps BASE_GAP
            // between different spans, including their stairs and banks.
            .min_by_key(|(id, s)| (!s.contains(aim.xz()), *id == GROUND))
        else {
            // The same support as surface_at, including plain ground
            // (no relief part) when the lip is at zero.
            let fill = self.relief.as_ref()?.lip_at(aim)?;
            let support = Support::relief(fill.top);
            return Some((aim, support.part, support.level));
        };
        // At a lone edge even the only hit may exclude the rounded aim.
        // Keep it on that face, never on a hidden slab below or above it.
        let mut point = aim.clamp(slab.min, slab.max);
        if slab.max.y - cast.start.y == cast.delta.y {
            point.y = slab.max.y;
        }
        Some((point, Some(slab.part()), id))
    }

    // Carry the owner through the cast; a part kind cannot identify a span.
    pub(crate) fn visible_land_hit(
        &self,
        cast: crate::geometry::Cast,
        cutaway: Option<&str>,
        aim: Option<DVec3>,
    ) -> Option<(f64, Part, &str)> {
        let base = self
            .relief
            .as_ref()
            .and_then(|field| field.hit(cast, aim))
            .map(|t| (t, Part::Relief, GROUND));
        self.visible_slabs(cast, cutaway)
            .filter_map(|(id, s)| cast.entry([s.min, s.max]).map(|t| (t, s.part(), id)))
            // Deck first so it owns ties at the shared rim.
            .chain(self.bank_hit(cast))
            .chain(base)
            .min_by(|a, b| {
                a.0.total_cmp(&b.0).then_with(|| {
                    // Preserve the old order except at a declared shelf contact.
                    let flush = |id: &str| {
                        self.spans
                            .get(id)
                            .is_some_and(|s| s.north_terrace_x.is_some())
                    };
                    flush(b.2).cmp(&flush(a.2))
                })
            })
    }
}
