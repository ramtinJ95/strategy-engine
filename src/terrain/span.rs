//! Authored walkable spans. The plan's map key is the persistent surface
//! identity, independent of its shape, height or order in the map.
//! Unpadded f64 base rectangles must be more than 0.5 m apart on at
//! least one axis, except at a declared flush north face on the shelf.
use super::{Flight, HALF_WIDTH, RISE, Role, Slab, Terrace};
use crate::{World, spatial::Bounds};
use glam::{DVec2, DVec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const GROUND: &str = "ground";

/// A flat ground terrace adjoining the full depth of one end of a span.
/// The terrace remains in place even when the crossing is closed.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Bank {
    /// Metres outward from the rim.
    pub length: f64,
    /// Within 1 µm of deck height; snapped to the deck for all geometry.
    pub height: f64,
    /// World Z of the two-metre-wide crossing. Omit for a closed rim.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_z: Option<f64>,
}

/// A separate wire type keeps the wrong transverse coordinate out of
/// the plan, even when both keys are present or one is null.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NorthSouthBank {
    pub length: f64,
    pub height: f64,
    /// World X of the two-metre-wide crossing. Omit for a closed rim.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_x: Option<f64>,
}

struct End {
    name: &'static str,
    length: f64,
    height: f64,
    link: Option<f64>,
}

// Keep disconnected bases visibly separate even after rounding to f32:
// half a metre spans about ten pixels in the default 44 m view.
const BASE_GAP: f64 = 0.5;

fn separated(a: Bounds, b: Bounds) -> bool {
    // Measure the gap directly. Padding either box can round across
    // a power of two and make the result depend on iteration order.
    (a.min - b.max).max(b.min - a.max).max_element() > BASE_GAP
}

fn landing(p: DVec2) -> Bounds {
    let r = crate::routes::ROAD_RADIUS;
    Bounds {
        min: p - r,
        max: p + r,
    }
}

/// The axis of the upper road. Both crossings run from low to high
/// coordinates, so a quarter turn only interchanges the two axes.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanOrientation {
    #[default]
    EastWest,
    NorthSouth,
}

impl SpanOrientation {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    // Serde also accepts {"north_south": null} for a unit variant.
    // The plan and its schema allow only the string spelling.
    fn from_name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::IntoDeserializer;
        Self::deserialize(String::deserialize(d)?.into_deserializer())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub center: [f64; 2],
    /// Full length along the deck and depth along the passage, in metres.
    pub size: [f64; 2],
    pub height: f64,
    pub clear_height: f64,
    pub opening_width: f64,
    /// Optional flight descending from the south rim, at this world X.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stair_x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub west_bank: Option<Bank>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub east_bank: Option<Bank>,
    /// Defaults to east_west. Only east_west supports stairs.
    #[serde(
        default,
        deserialize_with = "SpanOrientation::from_name",
        skip_serializing_if = "SpanOrientation::is_default"
    )]
    pub orientation: SpanOrientation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub north_bank: Option<NorthSouthBank>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub south_bank: Option<NorthSouthBank>,
    /// World X of a level link from the plan terrace to the north rim.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub north_terrace_x: Option<f64>,
    // Resolved from the authored dimensions and terrace, never from the wire.
    #[serde(skip)]
    pub(crate) resolved_north_z: Option<f64>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Crossing {
    pub ground: [DVec2; 2],
    pub upper: [DVec2; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stairs: Option<[DVec2; 2]>,
    /// Grade links run from a ground landing to a deck landing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub west: Option<[DVec2; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub east: Option<[DVec2; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub north: Option<[DVec2; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub south: Option<[DVec2; 2]>,
}

impl Crossing {
    pub(crate) fn grades(&self) -> impl Iterator<Item = [DVec2; 2]> {
        self.west
            .into_iter()
            .chain(self.east)
            .chain(self.north)
            .chain(self.south)
    }
}

// Immutable geometry shared by the graph, paint and movement. A flight
// edit can obstruct a link but cannot change the shelf's edge or height.
#[derive(Clone, Debug)]
pub(crate) struct Resolved {
    links: Crossing,
    grades: Vec<Grade>,
}

#[derive(Clone, Debug)]
struct Grade {
    pair: [DVec2; 2],
    rim: DVec2,
    deck: Bounds,
    support: Bounds,
}

impl Grade {
    // Both slabs are level, meet exactly, and span the whole common
    // transverse interval. Inset this convex strip by the body radius:
    // fitting the endpoints and rim proves both sweeps including caps.
    fn fits(&self, ground: DVec2, deck: DVec2, half: f64) -> bool {
        [ground, self.rim, deck].into_iter().all(|p| {
            p.cmpge(self.support.min + half).all() && p.cmple(self.support.max - half).all()
        })
    }
}

impl Span {
    pub(crate) const MIN_HEIGHT: f64 = 3.5;

    /// An east-west span with no stairs, banks or links. Map loading
    /// validates the resulting plan and resolves any attached terrace.
    pub fn new(
        center: [f64; 2],
        size: [f64; 2],
        height: f64,
        clear_height: f64,
        opening_width: f64,
    ) -> Self {
        Self {
            center,
            size,
            height,
            clear_height,
            opening_width,
            stair_x: None,
            west_bank: None,
            east_bank: None,
            orientation: SpanOrientation::EastWest,
            north_bank: None,
            south_bank: None,
            north_terrace_x: None,
            resolved_north_z: None,
        }
    }

    fn resolve_north_face(&mut self, terrace: Option<Terrace>) {
        self.resolved_north_z = None;
        let Some(t) = terrace else { return };
        if self.north_terrace_x.is_none()
            || self.orientation != SpanOrientation::NorthSouth
            || self.bounds().min.y == t.edge_z
        {
            return;
        }
        // Subtract in centimetres only if BOTH inputs round-trip exactly.
        // Rounding the result instead would admit real gaps of up to 5 mm.
        let z = (self.center[1] * 100.).round();
        let length = (self.size[0] * 100.).round();
        if z / 100. == self.center[1]
            && length / 100. == self.size[0]
            && (z - length * 0.5) / 100. == t.edge_z
        {
            self.resolved_north_z = Some(t.edge_z);
        }
    }

    // Preserve the saved decimal height, but use the shelf's exact
    // tread arithmetic for every physical face of a validated attachment.
    pub(crate) fn top(self) -> f64 {
        if self.north_terrace_x.is_some() {
            (self.height / RISE).round() * RISE
        } else {
            self.height
        }
    }

    /// Indices into world [x, z], in [deck, passage] order.
    pub(crate) fn axes(self) -> [usize; 2] {
        match self.orientation {
            SpanOrientation::EastWest => [0, 1],
            SpanOrientation::NorthSouth => [1, 0],
        }
    }

    pub(crate) fn world_size(self) -> [f64; 2] {
        self.axes().map(|i| self.size[i])
    }

    pub(crate) fn bounds(self) -> Bounds {
        let c = DVec2::from(self.center);
        let half = DVec2::from(self.world_size()) * 0.5;
        let mut min = c - half;
        if let Some(z) = self.resolved_north_z {
            min.y = z;
        }
        Bounds { min, max: c + half }
    }

    // Low then high along the deck. Never reinterpret a named bank
    // or a world-space link coordinate when the orientation changes.
    fn ends(self) -> [Option<End>; 2] {
        let ew = |name, b: Bank| End {
            name,
            length: b.length,
            height: b.height,
            link: b.link_z,
        };
        let ns = |name, b: NorthSouthBank| End {
            name,
            length: b.length,
            height: b.height,
            link: b.link_x,
        };
        match self.orientation {
            SpanOrientation::EastWest => [
                self.west_bank.map(|b| ew("west", b)),
                self.east_bank.map(|b| ew("east", b)),
            ],
            SpanOrientation::NorthSouth => [
                self.north_bank.map(|b| ns("north", b)),
                self.south_bank.map(|b| ns("south", b)),
            ],
        }
    }

    pub(crate) fn extent(self) -> Bounds {
        let mut b = self.bounds();
        let [along, _] = self.axes();
        let [first, last] = self.ends();
        b.min[along] -= first.map_or(0., |bank| bank.length);
        b.max[along] += last.map_or(0., |bank| bank.length);
        b
    }

    pub(crate) fn banks(self) -> impl Iterator<Item = Slab> {
        let deck = self.bounds();
        let base = self.extent();
        let [along, _] = self.axes();
        let [first, last] = self.ends();
        let shelf = |start, end| self.slab(deck, start, end, 0., Role::Shelf);
        first
            .map(|_| shelf(base.min[along], deck.min[along]))
            .into_iter()
            .chain(last.map(|_| shelf(deck.max[along], base.max[along])))
    }

    pub(crate) fn opening(self) -> Bounds {
        let [along, _] = self.axes();
        let mut b = self.bounds();
        b.min[along] = self.center[along] - self.opening_width * 0.5;
        b.max[along] = self.center[along] + self.opening_width * 0.5;
        b
    }

    // Called only under a span. The shoulders own both jambs.
    pub(super) fn over_passage(self, p: DVec2) -> bool {
        let [along, _] = self.axes();
        let gap = self.opening();
        gap.min[along] < p[along] && p[along] < gap.max[along]
    }

    pub(crate) fn covers(self, p: DVec2) -> bool {
        self.bounds().contains(p)
    }

    pub(crate) fn flight(self) -> Option<Flight> {
        let steps = (self.height / RISE).ceil() as u32;
        Some(Flight {
            stair_x: self.stair_x?,
            edge_z: self.bounds().max.y,
            steps,
            height: self.height,
            rise: self.height / f64::from(steps),
        })
    }

    pub(crate) fn links(&self) -> Crossing {
        let b = self.opening();
        let [along, across] = self.axes();
        let crossing = |axis: usize| {
            [b.min[axis] - 1., b.max[axis] + 1.].map(|v| {
                let mut p = DVec2::from(self.center);
                p[axis] = v;
                p
            })
        };
        let deck = self.bounds();
        let grade = |link: Option<f64>, rim: f64, outward: f64| {
            let mut at = DVec2::ZERO;
            at[along] = rim;
            at[across] = link?;
            let d = DVec2::AXES[along] * (outward * crate::routes::ROAD_RADIUS);
            Some([at + d, at - d])
        };
        let [first, last] = self.ends();
        let low = grade(
            self.north_terrace_x.or(first.and_then(|b| b.link)),
            deck.min[along],
            -1.,
        );
        let high = grade(last.and_then(|b| b.link), deck.max[along], 1.);
        let [west, east, north, south] = match self.orientation {
            SpanOrientation::EastWest => [low, high, None, None],
            SpanOrientation::NorthSouth => [None, None, low, high],
        };
        Crossing {
            ground: crossing(across),
            upper: crossing(along),
            stairs: self.flight().map(Flight::landings),
            west,
            east,
            north,
            south,
        }
    }

    fn resolve(self, terrace: Option<Terrace>) -> Result<Resolved, String> {
        let links = self.links();
        self.validate(terrace, &links)?;
        let deck = self.bounds();
        let [along, across] = self.axes();
        let mut grades = Vec::new();
        for pair @ [g, d] in links.grades() {
            let low = g[along] < d[along];
            let ground = if low && self.north_terrace_x.is_some() {
                terrace.ok_or("missing north shelf")?.shelf()
            } else {
                self.banks()
                    .find(|s| s.contains(g))
                    .ok_or("grade landing outside its bank")?
            };
            let mut rim = g;
            let mut support = deck;
            let base = ground.footprint();
            support.min[across] = deck.min[across].max(base.min[across]);
            support.max[across] = deck.max[across].min(base.max[across]);
            if low {
                rim[along] = deck.min[along];
                support.min[along] = base.min[along];
            } else {
                rim[along] = deck.max[along];
                support.max[along] = base.max[along];
            }
            grades.push(Grade {
                pair,
                rim,
                deck,
                support,
            });
        }
        Ok(Resolved { links, grades })
    }

    // Shoulders and removable cap. Both the renderer and all physical
    // casts use these solids and the same Flight::treads iterator.
    pub(crate) fn slabs(self) -> [Slab; 3] {
        self.slabs_over(self.bounds())
    }

    fn slab(self, b: Bounds, start: f64, end: f64, bottom: f64, role: Role) -> Slab {
        let [along, _] = self.axes();
        let Bounds { mut min, mut max } = b;
        min[along] = start;
        max[along] = end;
        Slab {
            min: DVec3::new(min.x, bottom, min.y),
            max: DVec3::new(max.x, self.top(), max.y),
            role,
        }
    }

    // The mesh merges adjoining banks into the shoulders to omit buried walls.
    pub(crate) fn slabs_over(self, b: Bounds) -> [Slab; 3] {
        let [along, _] = self.axes();
        let gap = self.opening();
        let slab = |start, end, bottom, role| self.slab(b, start, end, bottom, role);
        [
            slab(b.min[along], gap.min[along], 0., Role::Shoulder),
            slab(gap.max[along], b.max[along], 0., Role::Shoulder),
            slab(gap.min[along], gap.max[along], self.clear_height, Role::Cap),
        ]
    }

    // The flight fits between the shoulders' outer edges and extends south.
    pub(crate) fn envelope(self) -> [DVec3; 2] {
        let b = self.extent();
        let south = self.flight().map_or(b.max.y, Flight::toe);
        [
            DVec3::new(b.min.x, 0., b.min.y),
            DVec3::new(b.max.x, self.top(), south),
        ]
    }

    /// The ground it builds solid: both shoulders, jambs included, and the
    /// flight. The passage between the jambs stays open.
    pub(crate) fn solid(self) -> impl Iterator<Item = Bounds> {
        let [first, last, _] = self.slabs_over(self.extent());
        [first, last]
            .into_iter()
            .map(|s| s.footprint())
            .chain(self.flight().map(|f| f.bounds(0.)))
    }

    pub(crate) fn footprint(self) -> impl Iterator<Item = Bounds> {
        std::iter::once(self.bounds()).chain(self.flight().map(|f| f.bounds(0.)))
    }

    // The ground ribbons and their round end caps also require flat land.
    pub(super) fn base(self, links: Crossing) -> impl Iterator<Item = Bounds> {
        self.footprint()
            .chain(self.banks().map(|s| s.footprint()))
            .chain(
                links
                    .ground
                    .into_iter()
                    .chain(links.stairs.map(|[_, toe]| toe))
                    .map(landing),
            )
    }

    fn validate(self, terrace: Option<Terrace>, links: &Crossing) -> Result<(), String> {
        if let Some(x) = self.north_terrace_x {
            if self.orientation != SpanOrientation::NorthSouth
                || self.north_bank.is_some()
                || self.stair_x.is_some()
            {
                return Err(
                    "north terrace link requires a north_south span without north_bank or stairs"
                        .into(),
                );
            }
            let t = terrace.ok_or("north terrace link requires a terrace")?;
            let deck = self.bounds();
            if deck.min.y != t.edge_z {
                return Err("north rim must meet the terrace edge exactly".into());
            }
            if self.height != t.rise() && self.height != (t.rise() * 100.).round() / 100. {
                return Err("north rim height must equal the terrace height".into());
            }
            let r = crate::routes::ROAD_RADIUS;
            if !(deck.min.x + r..=deck.max.x - r).contains(&x) {
                return Err("north terrace link requires 2 m of full-width support".into());
            }
        }
        if self.orientation == SpanOrientation::NorthSouth
            && (self.stair_x.is_some() || self.west_bank.is_some() || self.east_bank.is_some())
        {
            return Err(
                "north_south spans do not support stairs or banks on the west or east ends".into(),
            );
        }
        if self.orientation == SpanOrientation::EastWest
            && (self.north_bank.is_some() || self.south_bank.is_some())
        {
            return Err("east_west spans do not support north_bank or south_bank".into());
        }
        let b = self.bounds();
        if !(16.0..=256.).contains(&self.size[0])
            || !(6.0..=64.).contains(&self.size[1])
            || !(2.5..=self.size[0] - 8.).contains(&self.opening_width)
            || !(Self::MIN_HEIGHT..=8.).contains(&self.height)
            || !(self.clear_height
                > crate::geometry::BODY_CLEARANCE + crate::geometry::MAX_BODY_HEIGHT
                && self.clear_height <= self.top() - 0.25)
        {
            return Err("span requires size [16..256,6..64], opening width >=2.5 with 4 m shoulders, height 3.5..8, clearance above a 3 m body and at least 0.25 m of cap".into());
        }
        // A bank is a single solid slab, not point samples: both landing
        // discs and the full strip between them must have flat support.
        let r = crate::routes::ROAD_RADIUS;
        let [_, across] = self.axes();
        let key = ["link_x", "link_z"][across];
        for bank in self.ends().into_iter().flatten() {
            let end = bank.name;
            if !(2. * r..=256.).contains(&bank.length) {
                return Err(format!(
                    "{end} bank length requires 2..256 m of solid ground"
                ));
            }
            if !(self.top() - 1e-6..=self.top() + 1e-6).contains(&bank.height) {
                return Err(format!(
                    "{end} bank height must match deck height within 0.000001 m"
                ));
            }
            if bank
                .link
                .is_some_and(|v| !(b.min[across] + r..=b.max[across] - r).contains(&v))
            {
                return Err(format!(
                    "{end} bank {key} must leave 2 m of flat ground across the full width"
                ));
            }
        }
        let base = self.extent();
        if ![base.min, base.max]
            .into_iter()
            .chain(links.ground)
            .chain(links.stairs.into_iter().flatten())
            .chain(links.grades().flatten())
            .all(crate::in_bounds)
        {
            return Err("span and landings must lie within +/-10000 m".into());
        }
        if let Some(x) = self.stair_x {
            let offset = (x - self.center[0]).abs();
            if !(self.opening_width * 0.5 + HALF_WIDTH..=self.size[0] * 0.5 - HALF_WIDTH)
                .contains(&offset)
            {
                return Err("stairs must fit on a solid shoulder".into());
            }
        }
        Ok(())
    }
}

// A leg is either on one support or follows a complete declared pair.
// The terrace changes elevation but stays on ground; a grade changes
// owner even when both supports are at the same elevation.
pub(crate) enum Transition {
    Stairs { flight: Flight, up: bool },
    Grade { rim: DVec2, deck: Bounds },
}

impl World {
    pub(crate) fn transition(
        &self,
        [from, to]: [&str; 2],
        [a, b]: [DVec2; 2],
        half: f64,
    ) -> Result<Option<Transition>, String> {
        // Keep the existing landing tolerance, not the graph's join radius.
        let matches =
            |[p, q]: [DVec2; 2], x: DVec2, y: DVec2| x.distance(p) < 1e-7 && y.distance(q) < 1e-7;
        if from == to {
            if from == GROUND
                && let Some(t) = self.terrace
            {
                let flight = t.flight();
                let pair = flight.landings();
                let up = matches(pair, b, a);
                if up || matches(pair, a, b) {
                    return Ok(Some(Transition::Stairs { flight, up }));
                }
            }
            return Ok(None);
        }

        // Look up just the named crossing, in the same resolved plan used
        // by the network. A different span's landing can never authorize it.
        let up = from == GROUND;
        let (id, ground, deck) = if up { (to, a, b) } else { (from, b, a) };
        let span = self.spans.get(id).ok_or_else(|| Self::outside_span(id))?;
        if up || to == GROUND {
            let crossing = &self.spans.resolved[id];
            if let Some(pair) = crossing.links.stairs
                && matches(pair, deck, ground)
            {
                return Ok(Some(Transition::Stairs {
                    flight: span.flight().expect("resolved stair link has a flight"),
                    up,
                }));
            }
            if let Some(g) = crossing
                .grades
                .iter()
                .find(|g| matches(g.pair, ground, deck))
                && g.fits(ground, deck, half)
            {
                return Ok(Some(Transition::Grade {
                    rim: g.rim,
                    deck: g.deck,
                }));
            }
        } else if !self.spans.contains_key(to) {
            // A deck-to-deck leg has no direct link. Distinguish an
            // unknown destination from a missing connection.
            return Err(Self::outside_span(to));
        }
        let hint = if span.north_terrace_x.is_some() || span.banks().next().is_some() {
            "stair or grade"
        } else {
            "stair"
        };
        Err(format!(
            "no connection between {from} and {to} on this leg; use both {hint} landings"
        ))
    }

    // Reserve the same ungraded bands as roads and rigid plots. A flat
    // patch inside a band would leave the span's approaches unusable.
    pub(crate) fn check_span_relief(&self, field: &super::Field) -> Result<(), String> {
        let bands = field.plan.bands(0.);
        for (id, span) in self.spans.iter() {
            if span
                .base(self.spans.links(id))
                .any(|b| bands.iter().any(|&band| b.crowds(band)))
            {
                return Err(format!(
                    "span {id} overlaps raised relief or its ungraded relief band"
                ));
            }
        }
        Ok(())
    }
}

// Replace the authored spans and their ground index as a unit. Read-only
// map access keeps both edits and cloned worlds from invalidating the index.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(transparent)]
pub(crate) struct Spans {
    by_id: BTreeMap<String, Span>,
    #[serde(skip)]
    banks: Vec<Slab>,
    #[serde(skip)]
    resolved: BTreeMap<String, Resolved>,
}

// Both indexes are rebuilt from the hashed spans and terrace.
crate::fingerprint::record!(Spans: by_id; skip banks, resolved);

impl std::ops::Deref for Spans {
    type Target = BTreeMap<String, Span>;

    fn deref(&self) -> &Self::Target {
        &self.by_id
    }
}

impl Spans {
    pub(crate) fn new(
        mut by_id: BTreeMap<String, Span>,
        terrace: Option<Terrace>,
    ) -> Result<Self, String> {
        if by_id.len() > 16 {
            return Err("at most 16 spans per resident map".into());
        }
        for span in by_id.values_mut() {
            span.resolve_north_face(terrace);
        }
        let resolved = Self::check(&by_id, terrace)?;
        let banks = by_id.values().flat_map(|s| s.banks()).collect();
        Ok(Self {
            by_id,
            banks,
            resolved,
        })
    }

    pub(crate) fn banks(&self) -> &[Slab] {
        &self.banks
    }

    pub(crate) fn links(&self, id: &str) -> Crossing {
        self.resolved[id].links
    }

    pub(crate) fn check(
        spans: &BTreeMap<String, Span>,
        terrace: Option<Terrace>,
    ) -> Result<BTreeMap<String, Resolved>, String> {
        let terrace_base = terrace.map(|t| {
            let shelf = t.slabs().next().unwrap();
            [
                crate::routes::projection([shelf.min, shelf.max]),
                t.flight().bounds(0.),
                landing(t.landings()[1]),
            ]
        });
        let mut occupied = Vec::new();
        let mut resolved = BTreeMap::new();
        for (id, span) in spans {
            crate::validate_id(id)?;
            if id == GROUND {
                return Err("ground is reserved for the base surface".into());
            }
            let crossing = span
                .resolve(terrace)
                .map_err(|e| format!("span {id}: {e}"))?;
            for b in span.base(crossing.links) {
                if occupied.iter().any(|&a| !separated(a, b)) {
                    return Err(format!(
                        "span {id} overlaps another span's base or its {BASE_GAP} m clearance"
                    ));
                }
                if terrace_base.is_some_and(|[shelf, flight, toe]| {
                    let flush = span.north_terrace_x.is_some() && b == span.bounds();
                    (!flush && !separated(shelf, b)) || !separated(flight, b) || !separated(toe, b)
                }) {
                    return Err(format!(
                        "span {id} overlaps raised terrace, stairs, landing or their {BASE_GAP} m clearance"
                    ));
                }
            }
            occupied.extend(span.base(crossing.links));
            resolved.insert(id.clone(), crossing);
        }
        Ok(resolved)
    }
}

#[test]
fn stairs_require_their_own_pair_of_levels() {
    let span = |x| {
        let mut span = Span::new([x, 0.], [36., 12.], 5., 3.25, 5.);
        span.stair_x = Some(x - 7.);
        span
    };
    let world = |spans, terrace| World {
        spans: Spans::new(spans, terrace).unwrap(),
        terrace,
        ..World::default()
    };
    let two = world(
        [("a".into(), span(0.)), ("b".into(), span(48.))].into(),
        None,
    );
    // South edge z=6, 28 half-metre treads, a metre beyond each end.
    let a = [DVec2::new(-7., 21.), DVec2::new(-7., 5.)];
    let b = [DVec2::new(41., 21.), DVec2::new(41., 5.)];
    for level in [GROUND, "a", "b"] {
        assert!(
            matches!(two.transition([level, level], a, 0.3), Ok(None)),
            "{level}"
        );
    }
    for (levels, pair, up) in [
        ([GROUND, "a"], a, true),
        (["a", GROUND], [a[1], a[0]], false),
        ([GROUND, "b"], b, true),
    ] {
        assert!(
            matches!(
                two.transition(levels, pair, 0.3),
                Ok(Some(Transition::Stairs { up: direction, .. })) if direction == up
            ),
            "{levels:?}"
        );
    }
    for (levels, pair) in [
        ([GROUND, "a"], b),
        (["a", GROUND], [b[1], b[0]]),
        // The right landings for descending a cannot transfer directly to b.
        (["a", "b"], [a[1], a[0]]),
    ] {
        assert!(
            matches!(
                two.transition(levels, pair, 0.3),
                Err(e) if e.contains("no connection")
            ),
            "{levels:?}"
        );
    }

    for from in ["a", GROUND] {
        assert_eq!(
            two.transition([from, "missing"], a, 0.3).err().as_deref(),
            Some("point outside span missing or unknown level"),
            "from {from}"
        );
    }

    let shelf = world(
        [("a".into(), span(0.))].into(),
        Some(Terrace {
            edge_z: -30.,
            stair_x: 0.,
            steps: 10,
        }),
    );
    let climb = [DVec2::new(0., -24.), DVec2::new(0., -31.)];
    assert!(matches!(
        shelf.transition([GROUND, GROUND], climb, 0.3),
        Ok(Some(Transition::Stairs { up: true, .. }))
    ));
    assert!(matches!(
        shelf.transition([GROUND, "a"], climb, 0.3),
        Err(e) if e.contains("no connection")
    ));
}

#[test]
fn decimal_terrace_rim_is_resolved_only_for_the_current_plan() {
    let mut span = Span::new([0., 0.2], [16.2, 12.], 3.6, 3.25, 5.);
    span.orientation = SpanOrientation::NorthSouth;
    span.north_terrace_x = Some(1.);
    assert_eq!(span.bounds().min.y, (-7.9_f64).next_up());
    let terrace = Terrace {
        edge_z: -7.9,
        stair_x: -12.,
        steps: 20,
    };
    let resolve = |s| Spans::new([("pass".into(), s)].into(), Some(terrace));
    let mut edited = resolve(span).unwrap()["pass"];
    assert_eq!(edited.bounds().min.y, -7.9);
    assert_eq!(edited.bounds().max.y, 8.3_f64.next_down());

    // Detaching the link must clear the resolved face, even when the
    // terrace is still present.
    let mut free = edited;
    free.north_terrace_x = None;
    free.resolve_north_face(Some(terrace));
    assert_eq!(free.bounds().min.y, (-7.9_f64).next_up());
    assert_eq!(free.bounds().max.y, 8.3_f64.next_down());

    edited.center[1] = 0.204;
    assert!(
        resolve(edited)
            .unwrap_err()
            .contains("meet the terrace edge exactly")
    );
}

#[test]
fn unattached_east_west_span_does_not_inherit_the_terrace_edge() {
    // A square makes the face match in centimetres even if the resolver
    // looks at deck length instead of the north-south depth.
    let mut span = Span::new([0., 0.2], [16.2; 2], 3.6, 3.25, 5.);
    let terrace = Terrace {
        edge_z: -7.9,
        stair_x: -12.,
        steps: 20,
    };
    span.resolve_north_face(Some(terrace));
    assert_eq!(span.bounds().min.y, (-7.9_f64).next_up());
    let error = Spans::new([("free".into(), span)].into(), Some(terrace)).unwrap_err();
    assert!(error.contains("overlaps raised terrace"), "{error}");
}

#[test]
fn terrace_rim_grades_run_north_then_south() {
    let scene = include_str!("../../scenes/terrace-rim.jsonl");
    let crate::Command::Map { plan } = serde_json::from_str(scene.lines().next().unwrap()).unwrap()
    else {
        unreachable!()
    };
    for (center, length, north, south) in [
        (0., 16., -8., 8.),
        // The terrace owns the north edge; the free south end is binary.
        (0.2, 16.2, -7.9, 0.2 + 16.2 * 0.5),
    ] {
        let mut spans = plan.spans.clone();
        let pass = spans.get_mut("pass").unwrap();
        pass.center[1] = center;
        pass.size[0] = length;
        let mut terrace = plan.terrace.unwrap();
        terrace.edge_z = north;
        let spans = Spans::new(spans, Some(terrace)).unwrap();
        assert_eq!(
            spans.links("pass").grades().collect::<Vec<_>>(),
            [
                [DVec2::new(1., north - 1.), DVec2::new(1., north + 1.)],
                [DVec2::new(1., south + 1.), DVec2::new(1., south - 1.)],
            ]
        );
    }
}

#[test]
fn half_metre_clearance_is_independent_of_span_ids() {
    let check = |axis: usize, left: f64, right: f64| {
        let span = |at| {
            let mut center = [0.; 2];
            center[axis] = at;
            Span::new(center, [16., 8.], 3.5, 3.25, 3.)
        };
        let valid = |id: &str| {
            let spans = [(id.into(), span(left)), ("b".into(), span(right))].into();
            Spans::check(&spans, None).is_ok()
        };
        let applied = valid("a");
        assert_eq!(applied, valid("z"), "axis {axis}: {left} vs {right}");
        applied
    };
    assert!(check(0, 7.500000000000005, 24.000000000000007));
    let unit = 2_f64.powi(-40);
    assert!(check(0, 8183.5 + 3. * unit, 8200. + 4. * unit));

    // Straddle powers of two where adding a buffer can lose one bit.
    // In Z the two landing caps, not the rock faces, determine the gap.
    let mut rng = crate::generate::Stream::new(73, 4);
    for exponent in 4..=13 {
        let edge = 2_f64.powi(exponent);
        let ulp = edge - edge.next_down();
        let mut jitter = || (f64::from(rng.pick(17)) - 8.) * ulp;
        for (axis, radius) in [(0, 8.), (1, 6.)] {
            for _ in 0..100 {
                let a = edge - radius - 0.5 + jitter();
                let b = edge + radius + jitter();
                let clear = (b - radius) - (a + radius) > 0.5;
                assert_eq!(check(axis, a, b), clear);
                assert_eq!(check(axis, -b, -a), clear);
            }
        }
    }
}
