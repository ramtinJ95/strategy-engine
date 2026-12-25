//! What a plan lays out: sites, their sides and parts, and the rules a
//! single site must meet wherever it stands.
use crate::{
    Archetype, Barrier, Bench, Construction, Cover, Environment, Fill, Hydrology, Piece, Relief,
    Road, Role, Roof, Span, Terrace, Top, barrier,
    fingerprint::{Canonical, Section},
    kit,
};
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    North,
    East,
    South,
    West,
}

impl Side {
    /// The side whose outward normal is the axis vector `n`.
    pub(crate) fn facing(n: DVec2) -> Self {
        ([Side::North, Side::East, Side::South, Side::West].into_iter())
            .find(|s| s.normal() == n)
            .expect("an axis normal")
    }

    /// Outward unit normal on the ground plane, as (x, z).
    pub(crate) fn normal(self) -> DVec2 {
        match self {
            Side::North => DVec2::new(0., -1.),
            Side::East => DVec2::new(1., 0.),
            Side::South => DVec2::new(0., 1.),
            Side::West => DVec2::new(-1., 0.),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Floor,
    Wall,
    Roof,
    Door,
    Interior,
    Basin,
    Trunk,
    Foliage,
    Rock,
    /// What a broken part left on the ground.
    Rubble,
    /// A stall, a barrel, a trade sign: whatever stands beside a building.
    Prop,
    Relief,
    Terrace,
    Span,
    Stairs,
}

/// Architectural kit, independent of the site's name or simulation role.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Landmark {
    Sails,
    TwinStacks,
    Lantern,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Prop {
    Oak,
    Fir,
    Boulder,
    /// One set out beside a building or a street by its kit. It is worked
    /// out from the plan around it, and never part of one.
    #[serde(skip)]
    Kit(kit::dressing::KitProp),
}

/// No site is narrower than this on either side.
pub(crate) const MIN_SITE: f64 = 1.0;
/// No baked site is longer than this on either side: a streamed region
/// reads back only plots this small. A 5 m plot with a 2 m wing fits;
/// half of it more and the view's reach would leave its two prefetch rings.
pub(crate) const MAX_BAKED_PARCEL: f64 = 7.;

#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    /// Dry span support: ground or a span ID for boulders; ground for a house inside an opening.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[schemars(with = "[f64; 2]")]
    pub center: DVec2,
    #[schemars(with = "[f64; 2]")]
    pub size: DVec2,
    pub door: Option<Side>,
    /// Degrees a whole building stands turned about its centre, clockwise
    /// from above: a north door at 30 faces 30 east of north. The door,
    /// size and wings keep their walls. In -180..180.
    #[serde(default, skip_serializing_if = "upright")]
    pub turn: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disconnected: bool,
    /// Wall height in metres (2.6..6); defaults to 3.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wall_height: Option<f32>,
    /// Ridge height above the walls (0.5..4 m); defaults to fitting the depth.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roof_rise: Option<f32>,
    /// Hinge angle (0 closed, 90 fully open). Paired leaves swing inward;
    /// the original single leaf swings outward.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub door_angle: Option<f32>,
    /// Optional roof kit, for buildings at least 4 m on both sides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub landmark: Option<Landmark>,
    /// Resolved street kit. Requires a door, wall height and a 4 m minimum side.
    /// Supply roof_rise unless the roof is open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub construction: Option<Construction>,
    /// What the building does, from assets/roles.json. Without one it does
    /// what its shape is made for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// Outdoor assembly instead of a basin. Incompatible with a door.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prop: Option<Prop>,
    /// One piece of a defensive line. Incompatible with a door or prop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub barrier: Option<Barrier>,
    /// The parts a break command took out, by the names its kit gives
    /// them. What rested on them is lost too, and is worked out, not kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub broken: Vec<String>,
    /// Raise the branches over traffic and reserve only the trunk at ground level.
    /// Omit for the original full-parcel oak or fir.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub high_crown: bool,
    /// Local variation, independent of placement and other assets.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset_seed: Option<u32>,
}

pub(crate) fn upright(turn: &f64) -> bool {
    *turn == 0.
}

// Read every site through one shim so plans saved before barrier kits
// open as stone lines. Only the current form is ever written.
impl<'de> Deserialize<'de> for Site {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> serde::de::Visitor<'de> for Fields {
            type Value = serde_json::Value;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a site")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut fields = serde_json::Map::new();
                while let Some((key, value)) = map.next_entry()? {
                    fields.insert(key, value);
                }
                Ok(fields.into())
            }
        }
        // Name the fields so a site flattened into a command claims them.
        const FIELDS: &[&str] = &[
            "level",
            "center",
            "size",
            "door",
            "turn",
            "disconnected",
            "wall_height",
            "roof_rise",
            "door_angle",
            "landmark",
            "construction",
            "role",
            "prop",
            "barrier",
            "broken",
            "high_crown",
            "asset_seed",
            "gate_closed",
        ];
        let mut value = d.deserialize_struct("Site", FIELDS, Fields)?;
        barrier::upgrade_site(&mut value);
        SiteFields::deserialize(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Deserialize)]
#[serde(remote = "Site", deny_unknown_fields)]
struct SiteFields {
    level: Option<String>,
    center: DVec2,
    size: DVec2,
    door: Option<Side>,
    #[serde(default)]
    turn: f64,
    #[serde(default)]
    disconnected: bool,
    wall_height: Option<f32>,
    roof_rise: Option<f32>,
    door_angle: Option<f32>,
    landmark: Option<Landmark>,
    construction: Option<Construction>,
    #[serde(default)]
    role: Option<Role>,
    prop: Option<Prop>,
    barrier: Option<Barrier>,
    #[serde(default)]
    broken: Vec<String>,
    #[serde(default)]
    high_crown: bool,
    asset_seed: Option<u32>,
}

crate::state::state!(plain Side, Site);

impl Site {
    pub fn new(center: [f64; 2], size: [f64; 2], door: Option<Side>) -> Self {
        Self {
            level: None,
            center: center.into(),
            size: size.into(),
            door,
            turn: 0.,
            disconnected: false,
            wall_height: None,
            roof_rise: None,
            door_angle: None,
            landmark: None,
            construction: None,
            role: None,
            prop: None,
            barrier: None,
            broken: Vec::new(),
            high_crown: false,
            asset_seed: None,
        }
    }

    pub(crate) fn supports_cutaway(&self) -> bool {
        self.door.is_some()
            || self
                .barrier
                .as_ref()
                .is_some_and(|b| b.piece == Piece::Tower)
    }

    /// An open hall and an open fighting top have no roof to lift.
    pub(crate) fn open_roof(&self) -> bool {
        self.construction.is_some_and(|c| c.roof == Roof::Open)
            || self
                .barrier
                .as_ref()
                .is_some_and(|b| b.piece == Piece::Tower && b.top() == Top::Crenellated)
    }

    /// What the building is built as; a plain shell is the first shape.
    pub(crate) fn shape(&self) -> Archetype {
        self.construction.map(|c| c.archetype).unwrap_or_default()
    }

    /// What the building does.
    pub(crate) fn role(&self) -> Role {
        self.role.unwrap_or_else(|| Role::of(self.shape()))
    }

    /// The main body of a building with wings: the parcel less the strip
    /// each wing stands on, without the wings. The front stays on the
    /// parcel's front; a side wing moves the door along it. Everything
    /// that finds the door reads it here. Otherwise the parcel itself.
    pub(crate) fn body(&self) -> std::borrow::Cow<'_, Site> {
        let wings = self.construction.map(|c| c.wings).unwrap_or_default();
        let Some(door) = self.door.filter(|_| !wings.is_empty()) else {
            return std::borrow::Cow::Borrowed(self);
        };
        let mut body = self.clone();
        let frame = self.frame();
        for wing in wings.iter() {
            let strip = f64::from(wing.depth());
            let out = wing.side().normal(door);
            body.center -= frame.turn(out * (strip * 0.5));
            body.size -= out.abs() * strip;
        }
        if let Some(c) = body.construction.as_mut() {
            c.wings = Default::default();
        }
        std::borrow::Cow::Owned(body)
    }

    pub fn rise(&self) -> f32 {
        if self.open_roof() {
            return 0.;
        }
        // A landmark's ridge follows the facade through a quarter turn.
        let depth = match (self.landmark, self.door) {
            (Some(_), Some(Side::East | Side::West)) => self.size.x,
            _ => self.size.y,
        };
        self.roof_rise
            .unwrap_or_else(|| (depth as f32 * 0.42).clamp(0.65, 3.))
    }
}

/// Unvalidated input. Never contains the generated network or walking paths.
#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    #[serde(default)]
    pub environment: Environment,
    #[serde(default)]
    pub spans: BTreeMap<String, Span>,
    pub terrace: Option<Terrace>,
    pub relief: Option<Relief>,
    /// A dry, level building terrace cut after drainage.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bench: Option<Bench>,
    /// Retained dry approaches on native relief. At most 16 non-touching rectangles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub fills: Vec<Fill>,
    pub hydrology: Option<Hydrology>,
    #[serde(default)]
    pub auto_roads: bool,
    #[serde(default)]
    pub roads: BTreeMap<String, Road>,
    pub sites: BTreeMap<String, Site>,
    /// The broken parts of what is set out beside buildings and streets, by
    /// its id there. Its place follows from the rest of the plan.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, Vec<String>>,
    /// Generated trees and rocks, re-derived after land and water edits.
    /// Sites not owned here are authored and never regenerated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<Box<Cover>>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SiteSupport {
    pub level: String,
    pub elevation: f64,
    /// Ordered span slot for eye-only removal with the supporting cap.
    #[serde(skip)]
    pub(crate) cap: Option<usize>,
}

/// One rule for every scene: only a building or tower with a closed roof can lift it.
pub(crate) fn check_roof_lift(id: &str, site: Option<&Site>) -> Result<(), String> {
    let Some(site) = site.filter(|s| s.supports_cutaway()) else {
        return Err(format!("cutaway requires a building: {id}"));
    };
    if site.open_roof() {
        return Err(format!("no roof to lift: {id}"));
    }
    Ok(())
}

pub(crate) const MAX_ID_LEN: usize = 64;

pub(crate) fn validate_id(id: &str) -> Result<(), &'static str> {
    if id.is_empty()
        || id.len() > MAX_ID_LEN
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err("id must be 1..64 ASCII letters, digits, underscores or hyphens");
    }
    Ok(())
}

pub(crate) fn in_bounds(point: DVec2) -> bool {
    point.is_finite() && point.abs().max_element() <= 10_000.0
}

pub(crate) fn validate_site(site: &Site) -> Result<(), String> {
    if site.defence() {
        site.validate_defence()?;
        site.validate_damage()?;
    }
    if site.high_crown && !matches!(site.prop, Some(Prop::Oak | Prop::Fir)) {
        return Err("high_crown requires an oak or fir".into());
    }
    if site.prop.is_some() && site.door.is_some() {
        return Err("outdoor props cannot have a door".into());
    }
    if site.barrier.is_some() && (site.prop.is_some() || site.door.is_some()) {
        return Err("a barrier piece cannot also be a prop or have a door".into());
    }
    if site.asset_seed.is_some() && site.prop.is_none() && site.door.is_none() {
        return Err("asset_seed requires a building or outdoor prop".into());
    }
    if site.door.is_none()
        && (site.disconnected
            || site.landmark.is_some()
            || site.construction.is_some()
            || site.role.is_some()
            || site.wall_height.is_some()
            || site.roof_rise.is_some()
            || site.door_angle.is_some())
    {
        return Err("building settings require a door".into());
    }
    if site.landmark.is_some() && site.size.min_element() < 4. {
        return Err("roof landmarks need at least 4 m of width and depth".into());
    }
    if site
        .door_angle
        .is_some_and(|angle| !(0.0..=90.0).contains(&angle))
    {
        return Err("door angle must be 0..90 degrees".into());
    }
    if site.wall_height.is_some_and(|h| !(2.6..=6.).contains(&h))
        || site.roof_rise.is_some_and(|h| !(0.5..=4.).contains(&h))
    {
        return Err("wall height must be 2.6..6 m and roof rise 0.5..4 m".into());
    }
    if !in_bounds(site.center) || !in_bounds(site.size) || site.size.min_element() < MIN_SITE {
        return Err("site center must be within +/-10000 m and dimensions in 1..10000 m".into());
    }
    if !(-180.0..180.).contains(&site.turn) || (site.turn != 0. && site.door.is_none()) {
        return Err("only a building turns, by -180..180 degrees".into());
    }
    if let Some(door) = site.door {
        let kit = kit::kit()?;
        if let Some(construction) = site.construction {
            kit.validate(site, door, construction)?;
        }
    }
    Ok(())
}

// A resolved input hashes like its assembled world: the wrappers for spans,
// relief and placed sites feed only their authored fields. Cover ownership
// steers later editor rebuilds; the placed sites already hash every prop.
crate::fingerprint::record!(Plan: environment, spans, relief, fills, hydrology, terrace, auto_roads, roads, sites; skip props, bench, cover);

// Explicit levels, turns and roles are a sparse suffix of the plan section (see
// Section::plan).
impl Canonical for Site {
    fn feed(&self, out: &mut Section) {
        let Self {
            level: _,
            center,
            size,
            door,
            turn: _,
            disconnected,
            wall_height,
            roof_rise,
            door_angle,
            landmark,
            construction,
            role: _,
            prop,
            barrier,
            broken: _,
            high_crown,
            asset_seed,
        } = self;
        center.feed(out);
        size.feed(out);
        door.feed(out);
        disconnected.feed(out);
        wall_height.feed(out);
        roof_rise.feed(out);
        door_angle.feed(out);
        landmark.feed(out);
        construction.feed(out);
        // A barrier piece takes the prop slot that once held it. Its pose
        // is a sparse suffix of the plan section (see Section::plan).
        (prop.is_some() || barrier.is_some()).feed(out);
        if let Some(prop) = prop {
            prop.feed(out);
        } else if let Some(barrier) = barrier {
            barrier.feed(out);
        }
        high_crown.feed(out);
        asset_seed.feed(out);
    }
}

crate::fingerprint::tags!(Side { North = 0, East = 1, South = 2, West = 3 });
crate::fingerprint::tags!(Landmark { Sails = 0, TwinStacks = 1, Lantern = 2 });
impl Canonical for Prop {
    fn feed(&self, out: &mut Section) {
        match self {
            Self::Oak => 0u8.feed(out),
            Self::Fir => 1u8.feed(out),
            Self::Boulder => 2u8.feed(out),
            Self::Kit(prop) => {
                3u8.feed(out);
                prop.kit().name.feed(out);
            }
        }
    }
}
crate::fingerprint::tags!(Part { Floor = 0, Wall = 1, Roof = 2, Door = 3, Interior = 4, Basin = 5, Trunk = 6,
    Foliage = 7, Rock = 8, Relief = 9, Terrace = 10, Span = 11, Stairs = 12,
    Rubble = 13, Prop = 14 });
