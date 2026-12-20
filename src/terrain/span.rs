//! Authored walkable spans. The plan's map key is the persistent surface
//! identity, independent of its shape, height or order in the map.
//! Unpadded f64 base rectangles must be more than 0.5 m apart on at
//! least one axis. Exactly 0.5 m is rejected, including at corners.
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

impl Span {
    pub(crate) const MIN_HEIGHT: f64 = 3.5;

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
        Bounds {
            min: c - half,
            max: c + half,
        }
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
        let grade = |bank: Option<End>, rim: f64, outward: f64| {
            let mut at = DVec2::ZERO;
            at[along] = rim;
            at[across] = bank?.link?;
            let d = DVec2::AXES[along] * (outward * crate::routes::ROAD_RADIUS);
            Some([at + d, at - d])
        };
        let [first, last] = self.ends();
        let low = grade(first, deck.min[along], -1.);
        let high = grade(last, deck.max[along], 1.);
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

    // The network can merge almost-coincident endpoints. Match them as
    // for flights, but never let that tolerance enlarge the solid ground.
    pub(crate) fn grade_rim(self, bank: DVec2, deck: DVec2, half: f64) -> Option<DVec2> {
        let [g, d] = self
            .links()
            .grades()
            .find(|[g, d]| g.distance(bank) < 1e-7 && d.distance(deck) < 1e-7)?;
        let base = self.extent();
        if [bank, deck]
            .into_iter()
            .any(|p| p.cmplt(base.min + half).any() || p.cmpgt(base.max - half).any())
        {
            return None;
        }
        let b = self.bounds();
        let [along, _] = self.axes();
        let mut rim = g;
        rim[along] = if g[along] < d[along] {
            b.min[along]
        } else {
            b.max[along]
        };
        Some(rim)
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
            max: DVec3::new(max.x, self.height, max.y),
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
            DVec3::new(b.max.x, self.height, south),
        ]
    }

    pub(crate) fn footprint(self) -> impl Iterator<Item = Bounds> {
        std::iter::once(self.bounds()).chain(self.flight().map(|f| f.bounds(0.)))
    }

    // The ground ribbons and their round end caps also require flat land.
    fn base(self) -> impl Iterator<Item = Bounds> {
        let links = self.links();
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

    fn validate(self) -> Result<(), String> {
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
                && self.clear_height <= self.height - 0.25)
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
            if !(self.height - 1e-6..=self.height + 1e-6).contains(&bank.height) {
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
        let links = self.links();
        if ![base.min, base.max]
            .into_iter()
            .chain(links.ground)
            .chain(links.stairs.into_iter().flatten())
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

impl World {
    // Reserve the same ungraded bands as roads and rigid plots. A flat
    // patch inside a band would leave the span's approaches unusable.
    pub(crate) fn check_span_relief(&self, field: &super::Field) -> Result<(), String> {
        let bands = field.plan.bands(0.);
        for (id, span) in self.spans.iter() {
            if span
                .base()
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
}

crate::fingerprint::record!(Spans: by_id; skip banks);

impl std::ops::Deref for Spans {
    type Target = BTreeMap<String, Span>;

    fn deref(&self) -> &Self::Target {
        &self.by_id
    }
}

impl Spans {
    pub(crate) fn new(
        by_id: BTreeMap<String, Span>,
        terrace: Option<Terrace>,
    ) -> Result<Self, String> {
        Self::check(&by_id, terrace)?;
        let banks = by_id.values().flat_map(|s| s.banks()).collect();
        Ok(Self { by_id, banks })
    }

    pub(crate) fn banks(&self) -> &[Slab] {
        &self.banks
    }

    pub(crate) fn check(
        spans: &BTreeMap<String, Span>,
        terrace: Option<Terrace>,
    ) -> Result<(), String> {
        if spans.len() > 16 {
            return Err("at most 16 spans per resident map".into());
        }
        let terrace_base = terrace.map(|t| {
            let shelf = t.slabs().next().unwrap();
            [
                crate::routes::projection([shelf.min, shelf.max]),
                t.flight().bounds(0.),
                landing(t.landings()[1]),
            ]
        });
        let mut occupied = Vec::new();
        for (id, span) in spans {
            crate::validate_id(id)?;
            if id == GROUND {
                return Err("ground is reserved for the base surface".into());
            }
            span.validate().map_err(|e| format!("span {id}: {e}"))?;
            for b in span.base() {
                if occupied.iter().any(|&a| !separated(a, b)) {
                    return Err(format!(
                        "span {id} overlaps another span's base or its {BASE_GAP} m clearance"
                    ));
                }
                if terrace_base.iter().flatten().any(|&a| !separated(a, b)) {
                    return Err(format!(
                        "span {id} overlaps raised terrace, stairs, landing or their {BASE_GAP} m clearance"
                    ));
                }
            }
            occupied.extend(span.base());
        }
        Ok(())
    }
}

#[test]
fn half_metre_clearance_is_independent_of_span_ids() {
    let check = |axis: usize, left: f64, right: f64| {
        let span = |at| {
            let mut center = [0.; 2];
            center[axis] = at;
            Span {
                center,
                size: [16., 8.],
                height: 3.5,
                clear_height: 3.25,
                opening_width: 3.,
                stair_x: None,
                west_bank: None,
                east_bank: None,
                north_bank: None,
                south_bank: None,
                orientation: SpanOrientation::EastWest,
            }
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
