use crate::{
    Landmark, Role, Side, Site,
    basis::{Few, Stream},
};
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

pub(crate) mod dressing;
pub(crate) mod parts;
pub(crate) mod rubble;
pub(crate) mod vehicles;
pub(crate) mod villagers;

// A plan without wings keeps its earlier digest.
impl crate::fingerprint::Canonical for Construction {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        let Self {
            archetype,
            roof,
            eave_lip,
            crown_clearance,
            front_bay,
            side_bay,
            plaster,
            tile,
            wings,
        } = self;
        archetype.feed(out);
        roof.feed(out);
        eave_lip.feed(out);
        crown_clearance.feed(out);
        front_bay.feed(out);
        side_bay.feed(out);
        plaster.feed(out);
        tile.feed(out);
        for wing in wings.iter() {
            wing.feed(out);
        }
    }
}

impl crate::fingerprint::Canonical for Wing {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        // A joined wing keeps its earlier digest.
        let (side, offset, width, depth) = self.parts();
        [7u8, self.plan() as u8, side as u8].feed(out);
        [offset, width, depth].feed(out);
    }
}

crate::fingerprint::record!(Rotor: mount, radius_cm, paddles, dip_cm, rim_ratio, axle_cm, race);
crate::fingerprint::record!(Race: width_cm, depth_cm, bank, max_cut_cm, reach_m, roughness);

impl crate::fingerprint::Canonical for (&'static Rotor, glam::Vec3) {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        self.0.feed(out);
        self.1.as_dvec3().feed(out);
    }
}

crate::fingerprint::tags!(Mount { End = 0 });

impl crate::fingerprint::Canonical for Archetype {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        let kit = kit().expect("building kit validated at placement");
        match kit.building(*self).digest {
            Some(number) => number.feed(out),
            None => {
                u8::MAX.feed(out);
                self.id().feed(out);
            }
        }
    }
}

crate::fingerprint::tags!(Roof { Gable = 0, Hip = 1, Open = 2 });
crate::fingerprint::tags!(CrownClearance { Setback = 0, Model = 1 });
crate::fingerprint::tags!(Bay { Window = 0, Slit = 1, Solid = 2, Loading = 3 });
crate::fingerprint::tags!(Finish { Lime = 0, Ochre = 1, Sage = 2, Chalk = 3, Tile = 4, Clay = 5, Slate = 6,
    Timber = 7, Stone = 8, Oak = 9, Brass = 10, Plank = 11, Glass = 12, Ember = 13 });

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Bay {
    Window,
    Slit,
    Solid,
    /// Slit windows either side of a covered goods entrance.
    Loading,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Roof {
    Gable,
    Hip,
    Open,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Finish {
    Lime,
    Ochre,
    Sage,
    Chalk,
    Tile,
    Clay,
    Slate,
    Timber,
    Stone,
    Oak,
    Brass,
    Plank,
    Glass,
    Ember,
}

static SOURCE: LazyLock<Result<serde_json::Value, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/buildings.json")).map_err(|e| e.to_string())
});

static IDS: LazyLock<Vec<String>> = LazyLock::new(|| {
    #[derive(Deserialize)]
    struct Kit {
        shapes: Vec<Shape>,
    }
    #[derive(Deserialize)]
    struct Shape {
        id: String,
    }
    let kit = (SOURCE.as_ref().map_err(Clone::clone))
        .and_then(|source| Kit::deserialize(source).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| panic!("assets/buildings.json: {e}"));
    kit.shapes.into_iter().map(|shape| shape.id).collect()
});

/// The shape of a building, by its place in the kit: how it is built, never
/// what it does (see [`crate::Role`]). Written as its id. Selects future
/// rolls, independently of the current landmark. The first of them is what a
/// plain shell is.
#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(into = "String", try_from = "String")]
pub struct Archetype(u8);

crate::basis::catalog!(
    Archetype: String,
    Ok(&IDS[..]),
    id = |shape| shape.as_str(),
    |id| format!("there is no shape {id}")
);

impl Archetype {
    pub(crate) fn all() -> impl ExactSizeIterator<Item = Self> + Clone {
        (0..IDS.len() as u8).map(Self)
    }
}

#[cfg(test)]
pub(crate) fn shape(id: &str) -> Archetype {
    Archetype::try_from(id.to_owned()).unwrap()
}

impl std::fmt::Debug for Archetype {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

impl JsonSchema for Archetype {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Archetype".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "A shape from assets/buildings.json",
            "type": "string",
            "enum": *IDS,
        })
    }
}

/// Space reserved above the plot for trees and future attachments.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CrownClearance {
    #[default]
    Setback,
    Model,
}

/// Resolved choices. Wall height and rise stay on Site, in metres.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Construction {
    #[serde(default)]
    pub archetype: Archetype,
    /// Open only on a building that carries nothing, without a rise, eave lip
    /// or landmark.
    pub roof: Roof,
    /// Total projection from the wall in metres, including the plate.
    /// Without an override, use the chosen roof's standard overhang.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eave_lip: Option<f32>,
    #[serde(default)]
    pub crown_clearance: CrownClearance,
    /// Bays beside the entrance. The centre always holds the paired door.
    pub front_bay: Bay,
    /// Side and back bays, except the solid panel behind the hearth.
    pub side_bay: Bay,
    pub plaster: Finish,
    pub tile: Finish,
    /// Wings joined to the body's back and side walls, at most one each.
    #[serde(
        default,
        skip_serializing_if = "Few::is_empty",
        deserialize_with = "wings"
    )]
    #[schemars(with = "Vec<Wing>", length(max = 3))]
    pub wings: Few<Wing, 3>,
}

fn wings<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Few<Wing, 3>, D::Error> {
    Few::read(d, "a building has at most 3 wings")
}

/// The body wall a wing joins, seen looking out through the door.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Flank {
    #[default]
    Back,
    Left,
    Right,
}

impl Flank {
    pub(crate) fn normal(self, door: Side) -> DVec2 {
        let front = door.normal();
        let right = DVec2::new(-front.y, front.x);
        match self {
            Flank::Back => -front,
            Flank::Left => -right,
            Flank::Right => right,
        }
    }
}

/// A wing against one of the body's walls. The parcel keeps its size: the
/// body gives up a strip on that side as deep as the wing. `offset` moves
/// the wing along the wall from its centre, in metres, positive to the
/// right when facing the wall from outside. The default fills the unused
/// slots of a wing list and is never built.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Wing {
    pub(crate) plan: Plan,
    pub(crate) side: Flank,
    pub(crate) offset: f32,
    pub(crate) width: f32,
    pub(crate) depth: f32,
}

/// The plan of a wing: a gabled range or a round end.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Plan {
    /// A lower gabled range at right angles to the wall it joins. Its
    /// ridge stays under the body's roof, so its walls follow from the
    /// body's pitch.
    #[default]
    Joined,
    /// A round end: two straight walls run out from the body's wall and
    /// close in a half circle as wide as the wing, under a cone that
    /// carries the ridge on. Its walls and pitch follow the body's as a
    /// joined wing's do.
    Round,
}

impl Wing {
    pub(crate) fn new(plan: Plan, side: Flank, offset: f32, width: f32, depth: f32) -> Self {
        Self {
            plan,
            side,
            offset,
            width,
            depth,
        }
    }

    pub(crate) fn plan(self) -> Plan {
        self.plan
    }

    pub(crate) fn parts(self) -> (Flank, f32, f32, f32) {
        (self.side, self.offset, self.width, self.depth)
    }

    pub(crate) fn depth(self) -> f32 {
        self.depth
    }

    pub(crate) fn side(self) -> Flank {
        self.side
    }

    pub(crate) fn roof(self) -> Roof {
        Roof::Gable
    }

    pub(crate) fn walls(self, body: &Site) -> (f32, f32) {
        let width = self.width;
        let wall = body.wall_height.unwrap_or(3.);
        let depth = match body.door {
            Some(Side::East | Side::West) => body.size.x,
            _ => body.size.y,
        } as f32;
        let rise = body.rise() * width / depth;
        (wall - rise - 0.3, rise)
    }

    pub(crate) fn span(self) -> (f32, f32) {
        (self.width, self.offset)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Window {
    pub width: f32,
    pub sill: f32,
    pub head: f32,
    /// Shared part in assets/parts.json fitted to the opening.
    pub part: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Door {
    pub width: f32,
    pub head: f32,
    pub leaf: Finish,
    pub handle: Finish,
    /// Shared part in assets/parts.json: the frame, stop and step.
    pub part: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Gable {
    pub overhang: f32,
}

/// A paddle wheel that turns about a horizontal axle. Its paddles dip into
/// the flow below the hub, and its rim runs at a fixed fraction of the
/// current that meets them. A building kit names the rotor it carries.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rotor {
    pub mount: Mount,
    /// Largest radius to the paddle tips; the wall height may cap it.
    pub radius_cm: u16,
    /// Even, so that arms land on every other paddle.
    pub paddles: u32,
    /// Immersion at which the paddles take the full current.
    pub dip_cm: u16,
    /// Rim speed as a fraction of the current across the wheel.
    pub rim_ratio: f32,
    /// From the wall face out to the hub, along the axle.
    pub axle_cm: u16,
    /// The channel cut to bring river water under the paddles, if any.
    #[serde(default)]
    pub race: Option<Race>,
}

impl Rotor {
    pub(crate) const TIP: f64 = 0.3;

    pub(crate) fn reach(&self) -> f64 {
        f64::from(self.axle_cm) / 100. + Self::TIP + 0.01
    }
}

/// An open channel from an intake on the river, under a rotor, to an
/// outfall downstream. The fall between its ends drives its current.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Race {
    /// Width of the level bed.
    pub width_cm: u16,
    /// Water depth over the bed.
    pub depth_cm: u16,
    /// Cut banks as rise per run.
    pub bank: f32,
    /// Deepest cut below the natural ground.
    pub max_cut_cm: u16,
    /// Farthest the intake and the outfall may lie from the rotor.
    pub reach_m: u8,
    /// Manning roughness of the bed and banks, s/m^(1/3).
    pub roughness: f32,
}

/// Where a rotor's axle leaves the building.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mount {
    /// Square out of the end wall, from a bearing on the wall.
    End,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Hip {
    pub overhang: f32,
    pub ridge_fraction: f32,
}

/// A part a shape carries besides its walls, roof and door. What it needs of
/// the building that bears it holds whichever shape names it.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "part", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Fixture {
    /// A wheel from `rotors` on the end wall, with its landing. Generated
    /// where no water turns it, the building takes the shape `dry` instead.
    Wheel {
        rotor: String,
        #[serde(default)]
        dry: Option<Archetype>,
    },
    /// A gilt ear of wheat on the shutter over the door.
    Wheat,
    /// A coped ridge, and a vent under a hood in each braced gable.
    Gables,
    /// A stone flue up from the hearth, in place of the chimney.
    Flue,
    /// A hoist loft out over the door.
    Loft {
        /// Width of the loft and rise of its hood, in metres.
        #[serde(default)]
        size: Option<[f32; 2]>,
    },
    /// A brick stack in place of the chimney. `at` is its middle, to the
    /// right and towards the door from the middle of the roof, seen from
    /// before the door. It ends a metre over the ridge, or so much `taller`.
    Stack {
        at: [f32; 2],
        #[serde(default)]
        taller: f32,
        /// Width relative to the original 91 cm shaft.
        #[serde(default)]
        breadth: Option<f32>,
    },
}

impl Fixture {
    fn needs(&self) -> (f32, f32, bool) {
        match self {
            Self::Wheel { .. } => (4., 0., false),
            Self::Loft { .. } => (0., 1.5, true),
            Self::Gables | Self::Flue => (0., 0., true),
            Self::Wheat | Self::Stack { .. } => (0., 0., false),
        }
    }

    pub(crate) fn vents(&self) -> bool {
        matches!(self, Self::Flue | Self::Stack { .. })
    }
}

pub(crate) type Sides = [&'static str; 4];
pub(crate) const WALLS: Sides = ["wall_front", "wall_back", "wall_left", "wall_right"];
pub(crate) const ROOFS: Sides = ["roof_front", "roof_back", "roof_left", "roof_right"];
pub(crate) const WHEELS: Sides = ["wheel_front", "wheel_back", "wheel_left", "wheel_right"];
pub(crate) const WINGS: Sides = ["wing_front", "wing_back", "wing_left", "wing_right"];
pub(crate) const WING_ROOFS: Sides = [
    "wing_roof_front",
    "wing_roof_back",
    "wing_roof_left",
    "wing_roof_right",
];
pub(crate) const STACKS: Sides = ["stack_front", "stack_back", "stack_left", "stack_right"];
pub(crate) const TURRETS: [&str; 2] = ["turret", "turret_deep"];

pub(crate) fn building_parts() -> Vec<&'static str> {
    let sides = [WALLS, ROOFS, WHEELS, WINGS, WING_ROOFS, STACKS]
        .into_iter()
        .flatten();
    let rest = [
        "door_a", "door_b", "hearth", "chimney", "ridge", "loft", "post_a", "post_b", "canopy",
    ];
    sides.chain(rest).chain(TURRETS).collect()
}

pub(crate) fn bays(length: f32) -> u32 {
    ((length / 2.).round() as u32).clamp(1, 11) | 1
}

const LOADING_WALL: f32 = 3.75;

/// The entrance a shape gets when it is fitted for a role: another bay, and a
/// wall that much higher over it.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Entrance {
    bay: Bay,
    lift_cm: u16,
}

/// Joinery and roof courses, independent of the resolved plan and role.
/// Variation is drawn from already-resolved dimensions, never the world RNG.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoofCraft {
    /// Shared dimensioned member from assets/parts.json, not copied meshes.
    pub member: String,
    pub trim: Finish,
    pub edge: f32,
    pub ridge: f32,
    pub courses: [u8; 2],
}

/// One shape a building can have. Inclusive height intervals in centimetres.
/// Each list entry has one ticket in the draw; repeat an entry to increase
/// its weight.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Building {
    id: String,
    /// Its number in the digests of plans from before shapes were data. A
    /// shape without one is digested by its id.
    #[serde(default)]
    pub digest: Option<u8>,
    /// Width along the front and depth of a new one, in metres.
    #[serde(default = "plot")]
    size: [f64; 2],
    wall_cm: [u16; 2],
    rise_cm: [u16; 2],
    /// Generated buildings always have a roof: gable or hip only.
    roofs: Vec<Roof>,
    front_bays: Vec<Bay>,
    side_bays: Vec<Bay>,
    plaster: Vec<Finish>,
    tiles: Vec<Finish>,
    #[serde(default)]
    entrance: Option<Entrance>,
    /// What its roof bears when it is fitted for a role.
    #[serde(default)]
    pub landmark: Option<Landmark>,
    #[serde(default)]
    pub roof_craft: Option<RoofCraft>,
    /// Length, breadth, vent height and cap rise of a ridge lantern (metres).
    #[serde(default)]
    pub lantern_size: Option<[f32; 4]>,
    /// Optional canvas over the loading bay's existing timber bed.
    #[serde(default)]
    pub canopy_cover: Option<Carried>,
    /// Attached equipment and trade signs, not separate scenery or stock.
    #[serde(default)]
    pub wall_fittings: Vec<WallFitting>,
    /// The parts every building of this kind carries, in the order they are
    /// built.
    #[serde(default)]
    pub carries: Vec<Fixture>,
    /// The joined wings a generated building of this kind may grow; none
    /// when absent.
    #[serde(default)]
    wings: Vec<WingSize>,
    /// Props of assets/props.json set out round it. Each group stands side by
    /// side along one wall; groups take different walls, in order, while
    /// there is room.
    #[serde(default)]
    pub yard: Vec<Vec<String>>,
}

fn plot() -> [f64; 2] {
    [5.; 2]
}

impl Building {
    fn check(&self, kit: &BuildingKit) -> Result<(), String> {
        for mount in &self.wall_fittings {
            mount.fitting.check()?;
            if mount.walls.is_empty() || mount.walls.iter().any(|w| !WALLS.contains(&w.as_str())) {
                return Err("a wall fitting needs named building walls".into());
            }
            let [x, below, z] = mount.fitting.at;
            let library = parts::parts();
            let [lo, hi] = library.bounds(
                library.id(&mount.fitting.part),
                glam::Vec3::from(mount.fitting.size) * 0.5,
            );
            if !(-1.5..=1.5).contains(&x)
                || f32::from(self.wall_cm[0]) * 0.01 + below + lo.y < 0.
                || below + hi.y > 0.
                || z + lo.z < -0.15
                || z + hi.z > 0.75
                || hi.x - lo.x > 2.4
            {
                return Err(
                    "a wall fitting must fit below the eave and within its wall bay".into(),
                );
            }
            for paint in &mount.paints {
                paint.paint(crate::finish_code)?;
            }
        }
        if let Some(c) = &self.roof_craft
            && parts::parts().find(&c.member).is_none()
        {
            return Err(format!(
                "roof member {} is not in assets/parts.json",
                c.member
            ));
        }
        if let Some(c) = &self.roof_craft
            && (!(0.06..=0.24).contains(&c.edge)
                || !(0.12..=0.5).contains(&c.ridge)
                || c.courses[0] > c.courses[1]
                || c.courses[1] > 3)
        {
            return Err(
                "roof craft needs edge 0.06..0.24, ridge 0.12..0.5 and 0..3 ordered courses".into(),
            );
        }
        if let Some(size) = self.lantern_size
            && !size
                .into_iter()
                .zip([(1., 3.2), (1., 2.), (0.6, 1.8), (0.4, 1.2)])
                .all(|(m, (lo, hi))| (lo..=hi).contains(&m))
        {
            return Err("lantern dimensions exceed the roof seat".into());
        }
        for (field, [min, max], lo, hi) in [
            ("wall_cm", self.wall_cm, 260, 600),
            ("rise_cm", self.rise_cm, 50, 400),
        ] {
            if min < lo || max > hi || min > max {
                return Err(format!("{field} needs an ordered range in {lo}..{hi}"));
            }
        }
        for (field, count) in [
            ("roofs", self.roofs.len()),
            ("front_bays", self.front_bays.len()),
            ("side_bays", self.side_bays.len()),
            ("plaster", self.plaster.len()),
            ("tiles", self.tiles.len()),
        ] {
            if count == 0 {
                return Err(format!("{field} needs at least one choice"));
            }
        }
        if !self.size.iter().all(|m| (4.0..=6.).contains(m)) {
            return Err("size needs 4..6 m each way".into());
        }
        if (self.wings.iter()).any(|w| w.width < 2.5 || w.depth < 2. || w.depth > 3.) {
            return Err("wings need 2.5 m of width and 2..3 m of depth".into());
        }
        let metres = |cm: u16| f32::from(cm) / 100.;
        let (wall, rise) = (metres(self.wall_cm[0]), metres(self.rise_cm[0]));
        // Keep the original clearance envelope on the steepest 4 m
        // plot, even though the tile bed now lifts the soffit.
        for &form in &self.roofs {
            if form == Roof::Open {
                return Err("roofs cannot generate an open hall".into());
            }
            let lip = kit.lip(form).max(kit.town_eave_lip);
            if !kit.clears_door(lip, 4., wall, metres(self.rise_cm[1])) {
                return Err(format!(
                    "{form:?} eaves obstruct the doorway; reduce rise or overhang"
                ));
            }
            for &front in &self.front_bays {
                self.bears(form, [front, Bay::Solid], wall, rise, self.landmark)?;
            }
            for &side in &self.side_bays {
                self.bears(form, [Bay::Solid, side], wall, rise, self.landmark)?;
            }
            if let Some(Entrance { bay, lift_cm }) = self.entrance {
                let lifted = metres(self.wall_cm[0].saturating_add(lift_cm));
                self.bears(form, [bay, Bay::Solid], lifted, rise, self.landmark)?;
                if self.wall_cm[1].saturating_add(lift_cm) > 600 {
                    return Err("its entrance lifts the wall over 6 m".into());
                }
            }
        }
        for part in &self.carries {
            match part {
                Fixture::Wheel { rotor, .. } if !kit.rotors.contains_key(rotor) => {
                    return Err(format!("it carries an unknown rotor {rotor}"));
                }
                // Its foot stays inside the smallest body.
                Fixture::Stack {
                    at,
                    taller,
                    breadth,
                } if at.iter().any(|m| m.abs() > 1.4)
                    || at
                        .iter()
                        .any(|m| m.abs() + 0.58 * breadth.unwrap_or(1.) > 2.)
                    || !(-0.5..=2.).contains(taller)
                    || breadth.is_some_and(|b| !(1.0..=1.4).contains(&b)) =>
                {
                    return Err("a stack needs `at` within 1.4 m and `taller` -0.5..2".into());
                }
                Fixture::Loft {
                    size: Some([width, rise]),
                } if !(1.74..=2.8).contains(width) || !(0.7..=1.4).contains(rise) => {
                    return Err("a loft needs width 1.74..2.8 and hood rise 0.7..1.4".into());
                }
                _ => {}
            }
        }
        let shutter = self.wheel().is_some()
            || (self.front_bays.iter()).all(|&bay| bay == Bay::Loading)
            || (self.entrance.as_ref()).is_some_and(|e| e.bay == Bay::Loading);
        if !shutter && self.carries.iter().any(|p| matches!(p, Fixture::Wheat)) {
            return Err("wheat hangs on the shutter over a wheel's or a loading door".into());
        }
        let props = &dressing::DRESSING;
        match (self.yard.iter().flatten()).find(|name| props.prop(name).is_none()) {
            Some(name) => Err(format!("its yard lists an unknown prop {name}")),
            None if self.yard.iter().any(Vec::is_empty) => {
                Err("its yard has an empty group".into())
            }
            None => Ok(()),
        }
    }

    fn bears(
        &self,
        roof: Roof,
        [front, side]: [Bay; 2],
        wall: f32,
        rise: f32,
        landmark: Option<Landmark>,
    ) -> Result<(), String> {
        let loading = front == Bay::Loading;
        if side == Bay::Loading || (loading && wall < LOADING_WALL) {
            return Err("a loading bay needs the entrance and a 3.75 m wall".into());
        }
        if loading && self.wheel().is_some() {
            return Err("a wheel's landing leaves no room for a loading bay".into());
        }
        if roof == Roof::Open && (loading || landmark.is_some() || !self.carries.is_empty()) {
            return Err("an open roof bears nothing, and stands over no loading bay".into());
        }
        if landmark.is_some() && !self.carries.is_empty() {
            return Err("what the building carries leaves no room for a roof landmark".into());
        }
        for part in &self.carries {
            let (walls, rises, gable) = part.needs();
            if wall < walls || rise < rises || (gable && roof != Roof::Gable) {
                let on = if gable { "gable" } else { "roof" };
                return Err(format!(
                    "{part:?} needs a wall of {walls} m and a {on} that rises {rises} m"
                ));
            }
        }
        Ok(())
    }

    fn wheel(&self) -> Option<(&str, Option<Archetype>)> {
        self.carries.iter().find_map(|part| match part {
            Fixture::Wheel { rotor, dry } => Some((rotor.as_str(), *dry)),
            _ => None,
        })
    }
}

/// A wing's plan, its width along the body's wall and depth away from
/// it, in metres. A generated wing takes the whole number of its wall's
/// half bays nearest this width. A round end closes the body like an
/// apse, so the kit offers it on the back wall only.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WingSize {
    #[serde(default)]
    plan: Plan,
    width: f32,
    depth: f32,
}

/// A shared part of assets/parts.json in its own two paints, for a place on
/// a building that its builder fixes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Carried {
    pub part: String,
    pub paints: [crate::basis::Pigment; 2],
}

/// A physical fitting fixed to named walls, optionally repeated on clear
/// bays. Its frame is right, up, out from the wall; `at` is in metres
/// from the wall's centre at its eave (negative Y hangs below it).
/// It belongs to that wall for picking, support, damage and cutaway.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WallFitting {
    pub walls: Vec<String>,
    #[serde(default)]
    pub repeat: bool,
    pub fitting: parts::Fitting,
    pub paints: [crate::basis::Pigment; 2],
}

/// Shared part library in assets/buildings.json. Lengths in metres unless noted.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct BuildingKit {
    pub window: Window,
    pub slit: Window,
    pub door: Door,
    pub frame: Finish,
    pub foundation: Finish,
    pub floor: Finish,
    pub glass: Finish,
    /// Shared part in assets/parts.json for the chimney over the hearth.
    pub chimney: String,
    /// The pot on a flue, those on a stack, and the trim along the fascia of a
    /// loading canopy. Without one, nothing.
    #[serde(default)]
    pub flue_pot: Option<Carried>,
    #[serde(default)]
    pub oven_pot: Option<Carried>,
    #[serde(default)]
    pub canopy_trim: Option<Carried>,
    /// What a hearth holds, such as its fire. `at` is the middle of each,
    /// to its left, up and into the room from the middle of the hearth.
    #[serde(default)]
    pub hearth: Vec<parts::Fitting>,
    pub gable: Gable,
    pub hip: Hip,
    /// Full lip from the wall; town plots must fit the old planting line.
    pub town_eave_lip: f32,
    /// What holds up each part of a building, whatever its archetype.
    pub parts: crate::support::Parts,
    pub rubble: std::collections::BTreeMap<String, rubble::Rubble>,
    rotors: std::collections::BTreeMap<String, Rotor>,
    shapes: Vec<Building>,
    /// The roles along the street of a generated river valley, plot by plot,
    /// and the shapes in a ward of a generated town. The last of each stands
    /// on every plot after it.
    valley: Vec<Role>,
    ward: Vec<Archetype>,
}

static KIT: LazyLock<Result<BuildingKit, String>> = LazyLock::new(|| {
    let source = SOURCE.as_ref().map_err(Clone::clone)?;
    BuildingKit::checked(BuildingKit::deserialize(source).map_err(|e| e.to_string())?)
});

pub(crate) fn kit() -> Result<&'static BuildingKit, String> {
    KIT.as_ref()
        .map_err(|e| format!("assets/buildings.json: {e}"))
}

// Projecting plate beyond the parcel wall. Overhang is measured from here.
pub(crate) const PLATE: f32 = 0.03;

impl BuildingKit {
    pub(crate) fn lip(&self, form: Roof) -> f32 {
        PLATE
            + match form {
                Roof::Gable => self.gable.overhang,
                Roof::Hip => self.hip.overhang,
                Roof::Open => return 0.,
            }
    }

    pub(crate) fn eaves(&self, construction: Construction) -> f32 {
        construction
            .eave_lip
            .unwrap_or_else(|| self.lip(construction.roof))
    }

    fn clears_door(&self, lip: f32, span: f32, wall: f32, rise: f32) -> bool {
        wall - rise * lip / (span * 0.5) > self.door.head + 0.08
    }

    #[cfg(test)]
    pub(crate) fn load(json: &str) -> Result<Self, String> {
        Self::checked(serde_json::from_str(json).map_err(|e| e.to_string())?)
    }

    fn checked(kit: Self) -> Result<Self, String> {
        // A 4 m wall may fit three bays. Keep room for posts and both
        // jambs and the top beam. Two open braces take 7 cm each, leaving
        // at least 86 cm clear for an 80 cm load. The plate underside
        // on the lowest allowed wall is 2.60 - 0.14 - 0.08 - 0.10 m.
        if !(1.0..=1.04).contains(&kit.door.width) || !(2.1..=2.28).contains(&kit.door.head) {
            return Err("door needs width 1..1.04 m and head 2.1..2.28 m".into());
        }
        kit.parts.check(&building_parts())?;
        rubble::check_rubble(&kit.parts, &kit.rubble)?;
        for (name, bay) in [("window", &kit.window), ("slit", &kit.slit)] {
            if !(0.25..=0.95).contains(&bay.width)
                || !(0.4..=1.8).contains(&bay.sill)
                || !(bay.sill + 0.25..=2.28).contains(&bay.head)
            {
                return Err(format!(
                    "{name} needs width 0.25..0.95 m, sill 0.4..1.8 m and head at least 0.25 m above sill, up to 2.28 m"
                ));
            }
        }
        // Every part the kit places is named here and fits its opening, so
        // assembly never meets an unknown or ill-fitting part.
        let opening = |width: f32, sill: f32, head: f32| {
            Some(glam::Vec3::new(width * 0.5, (head - sill) * 0.5, 1.))
        };
        let door = &kit.door;
        for (name, part, half) in [
            (
                "window",
                &kit.window.part,
                opening(kit.window.width, kit.window.sill, kit.window.head),
            ),
            (
                "slit",
                &kit.slit.part,
                opening(kit.slit.width, kit.slit.sill, kit.slit.head),
            ),
            (
                "door",
                &door.part,
                opening(door.width, crate::basis::FLOOR, door.head),
            ),
            ("chimney", &kit.chimney, None),
        ] {
            match parts::parts().find(part) {
                None => return Err(format!("{name} part {part} is not in assets/parts.json")),
                Some(id) if half.is_some_and(|half| !parts::parts().fits(id, half)) => {
                    return Err(format!("{name} opening is too small for part {part}"));
                }
                Some(_) => {}
            }
        }
        for carried in [&kit.flue_pot, &kit.oven_pot, &kit.canopy_trim]
            .into_iter()
            .flatten()
            .chain(kit.shapes.iter().filter_map(|s| s.canopy_cover.as_ref()))
        {
            if parts::parts().find(&carried.part).is_none() {
                return Err(format!("{} is not in assets/parts.json", carried.part));
            }
            for p in &carried.paints {
                p.paint(crate::finish_code)?;
            }
        }
        for mount in &kit.hearth {
            mount.check().map_err(|e| format!("a hearth {e}"))?;
        }
        for (name, overhang) in [("gable", kit.gable.overhang), ("hip", kit.hip.overhang)] {
            // 3 cm plate + overhang + 17 cm wheel clearance + 21.5 cm cap
            // stay inside the 75 cm setback, even when sails are added later.
            if !(0.15..=0.32).contains(&overhang) {
                return Err(format!(
                    "{name} eaves overhang must be 0.15..0.32 m to fit sails"
                ));
            }
        }
        // The narrowest original town fascia projects 26 cm sideways.
        if !(0.18..0.26).contains(&kit.town_eave_lip) {
            return Err("town_eave_lip must be at least 0.18 m and below 0.26 m".into());
        }
        for (name, rotor) in &kit.rotors {
            if !(60..=160).contains(&rotor.radius_cm)
                || !(8..=40).contains(&rotor.paddles)
                || !rotor.paddles.is_multiple_of(2)
                || !(5..=60).contains(&rotor.dip_cm)
                || !(0.1..=0.9).contains(&rotor.rim_ratio)
                || !(44..=300).contains(&rotor.axle_cm)
            {
                return Err(format!(
                    "rotor {name} needs radius_cm 60..160, an even 8..40 paddles, dip_cm 5..60, rim_ratio 0.1..0.9 and axle_cm 44..300"
                ));
            }
            if let Some(race) = &rotor.race
                && (!(60..=300).contains(&race.width_cm)
                    || !(rotor.dip_cm..=100).contains(&race.depth_cm)
                    || !(0.5..=4.).contains(&race.bank)
                    || !(50..=400).contains(&race.max_cut_cm)
                    || !(4..=60).contains(&race.reach_m)
                    || !(0.01..=0.1).contains(&race.roughness))
            {
                return Err(format!(
                    "rotor {name} race needs width_cm 60..300, depth_cm from the dip to 100, bank 0.5..4, max_cut_cm 50..400, reach_m 4..60 and roughness 0.01..0.1"
                ));
            }
        }
        if !(0.2..=0.8).contains(&kit.hip.ridge_fraction) {
            return Err("hip ridge_fraction must be 0.2..0.8".into());
        }
        if kit.shapes.is_empty() || kit.shapes.len() > usize::from(u8::MAX) {
            return Err("it needs 1..255 shapes".into());
        }
        for (i, shape) in kit.shapes.iter().enumerate() {
            let id = &shape.id;
            crate::validate_id(id)?;
            let twice =
                |s: &Building| s.id == *id || s.digest.is_some_and(|n| Some(n) == shape.digest);
            if kit.shapes[..i].iter().any(twice) {
                return Err(format!("shape {id} or its digest is there twice"));
            }
            shape.check(&kit).map_err(|e| format!("shape {id}: {e}"))?;
        }
        if kit.valley.is_empty() || kit.ward.is_empty() {
            return Err("a valley and a ward need at least one building".into());
        }
        Ok(kit)
    }

    pub(crate) fn building(&self, archetype: Archetype) -> &Building {
        &self.shapes[usize::from(archetype.0)]
    }

    pub(crate) fn valley(&self, i: usize) -> Role {
        self.valley[i.min(self.valley.len() - 1)]
    }

    pub(crate) fn ward(&self, i: usize) -> Archetype {
        self.ward[i.min(self.ward.len() - 1)]
    }

    pub(crate) fn plot(&self, archetype: Archetype, door: Side) -> [f64; 2] {
        let [width, depth] = self.building(archetype).size;
        match door {
            Side::North | Side::South => [width, depth],
            Side::East | Side::West => [depth, width],
        }
    }

    pub(crate) fn wings(&self, archetype: Archetype) -> &[WingSize] {
        &self.building(archetype).wings
    }

    pub(crate) fn grown(&self, plot: &Site, longest: f64, roll: &mut Stream) -> Vec<Site> {
        let Some(c) = plot.construction else {
            return Vec::new();
        };
        let sizes = self.wings(c.archetype);
        if !c.wings.is_empty() || sizes.is_empty() {
            return Vec::new();
        }
        let mut sides = vec![Flank::Left, Flank::Right, Flank::Back];
        let mut out = Vec::new();
        while !sides.is_empty() {
            let side = sides.remove(roll.pick(sides.len() as u32) as usize);
            let fits: Vec<_> = (sizes.iter())
                .filter(|s| s.plan == Plan::Joined || side == Flank::Back)
                .collect();
            if fits.is_empty() {
                continue;
            }
            let size = *fits[roll.pick(fits.len() as u32) as usize];
            out.extend(winged(plot, size, side).filter(|g| g.size.max_element() <= longest));
        }
        out
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn variants(
        &self,
        archetype: Archetype,
        door: Side,
    ) -> Result<Vec<(crate::basis::Variant, Site)>, String> {
        let b = self.building(archetype);
        let kind = archetype.id().replace('_', " ");
        let kind = kind[..1].to_uppercase() + &kind[1..];
        let metres = |[low, high]: [u16; 2]| {
            let [low, high] = [low, high].map(|cm| f32::from(cm) / 100.);
            format!("{low:.2}–{high:.2} m")
        };
        let mut roofs: Vec<Roof> = Vec::new();
        for &roof in &b.roofs {
            if !roofs.contains(&roof) {
                roofs.push(roof);
            }
        }
        let mut out: Vec<(crate::basis::Variant, Site)> = Vec::new();
        for &roof in &roofs {
            let body = match roofs.len() {
                1 => kind.clone(),
                _ => format!("{roof:?} {}", kind.to_lowercase()),
            };
            for size in std::iter::once(None).chain(b.wings.iter().map(Some)) {
                let name = match size {
                    None => body.clone(),
                    Some(s) if s.plan == Plan::Round => format!("{body}, {} m round end", s.width),
                    Some(s) => format!("{body}, {} m wing", s.width),
                };
                let used = |finish: Finish| {
                    let mine = out.iter().filter_map(|(_, s)| s.construction);
                    mine.filter(|c| c.plaster == finish || c.tile == finish)
                        .count()
                };
                let site = (0..256)
                    .filter_map(|seed| {
                        let mut site = Site::new([0.; 2], self.plot(archetype, door), Some(door));
                        self.roll(&mut site, archetype, seed);
                        site.door_angle = Some(90.);
                        site.disconnected = true;
                        let c = site.construction?;
                        let sides = [Flank::Right, Flank::Left, Flank::Back];
                        let fits = |s: &Site| crate::validate_site(s).is_ok();
                        let site = match size {
                            None => Some(site).filter(fits),
                            Some(&s) => (sides.into_iter())
                                .filter(|&f| s.plan == Plan::Joined || f == Flank::Back)
                                .find_map(|f| winged(&site, s, f).filter(fits)),
                        }?;
                        (c.roof == roof).then(|| (used(c.plaster) + used(c.tile), site))
                    })
                    .min_by_key(|(repeats, _)| *repeats)
                    .map(|(_, site)| site)
                    .ok_or_else(|| format!("no roll builds {name}"))?;
                let facts = vec![
                    (
                        "Footprint",
                        format!("{:.1} × {:.1} m", site.size.x, site.size.y),
                    ),
                    ("Wall height", metres(b.wall_cm)),
                    ("Roof rise", metres(b.rise_cm)),
                ];
                out.push((crate::basis::Variant { name, facts }, site));
            }
        }
        Ok(out)
    }

    pub(crate) fn rotor(&self, archetype: Archetype) -> Option<&Rotor> {
        let (name, _) = self.building(archetype).wheel()?;
        Some(&self.rotors[name])
    }

    pub(crate) fn dry(&self, archetype: Archetype) -> Option<Archetype> {
        self.building(archetype).wheel()?.1
    }

    pub(crate) fn roll(&self, site: &mut Site, archetype: Archetype, seed: u32) {
        fn height([low, high]: [u16; 2], roll: &mut Stream) -> f32 {
            (u32::from(low) + roll.pick(u32::from(high - low) + 1)) as f32 / 100.
        }
        fn choose<T: Copy>(values: &[T], roll: &mut Stream) -> T {
            values[roll.pick(values.len() as u32) as usize]
        }
        let b = self.building(archetype);
        let roll = &mut Stream::new(seed, 0);
        site.asset_seed = Some(seed);
        site.wall_height = Some(height(b.wall_cm, roll));
        site.roof_rise = Some(height(b.rise_cm, roll));
        site.construction = Some(Construction {
            archetype,
            eave_lip: site.construction.and_then(|c| c.eave_lip),
            crown_clearance: site
                .construction
                .map_or(CrownClearance::default(), |c| c.crown_clearance),
            roof: choose(&b.roofs, roll),
            front_bay: choose(&b.front_bays, roll),
            side_bay: choose(&b.side_bays, roll),
            plaster: choose(&b.plaster, roll),
            tile: choose(&b.tiles, roll),
            wings: site.construction.map(|c| c.wings).unwrap_or_default(),
        });
    }

    /// Roll a building with the entrance its shape is fitted with. A covered
    /// one needs a taller lintel course. Old streets and towns only roll:
    /// their buildings keep their original bays, eaves and ground footprint.
    pub(crate) fn roll_fitted(&self, site: &mut Site, archetype: Archetype, seed: u32) {
        self.roll(site, archetype, seed);
        if let Some(Entrance { bay, lift_cm }) = self.building(archetype).entrance {
            site.construction.as_mut().unwrap().front_bay = bay;
            site.wall_height = (site.wall_height).map(|h| h + f32::from(lift_cm) / 100.);
        }
    }

    pub(crate) fn fit(&self, site: &mut Site, role: Role, seed: u32) {
        let shape = role.entry().shape;
        self.roll_fitted(site, shape, seed);
        site.landmark = self.building(shape).landmark;
        // A plan names only a role that its shape's id does not tell.
        site.role = Some(role).filter(|role| role.id() != shape.id());
    }

    pub(crate) fn validate_plan(
        &self,
        site: &Site,
        door: Side,
        c: Construction,
    ) -> Result<(), String> {
        // The body's own rules apply to the parcel less its wings.
        let mut parcel = site.clone();
        parcel.door = Some(door);
        parcel.construction = Some(c);
        let body = parcel.body();
        let site = &*body;
        for (i, &wing) in c.wings.iter().enumerate() {
            if c.wings[..i].iter().any(|w| w.side() == wing.side()) {
                return Err("a building has at most one wing on each wall".into());
            }
            Self::validate_wing(site, door, c, wing)?;
        }
        if site.size.min_element() < 4. {
            return Err(if c.wings.is_empty() {
                "kit buildings need at least 4 m of width and depth"
            } else {
                "the body beside a building's wings needs at least 4 m of width and depth"
            }
            .into());
        }
        if c.eave_lip.is_some_and(|lip| !(0.18..=0.35).contains(&lip)) {
            return Err("eave_lip must be 0.18..0.35 m including the plate".into());
        }
        // Saved plans name parts, not entries in a generation distribution.
        let wall = site.wall_height.ok_or("kit requires wall_height")?;
        let rise = site.roof_rise.unwrap_or_default();
        let bays = [c.front_bay, c.side_bay];
        (self.building(c.archetype)).bears(c.roof, bays, wall, rise, site.landmark)?;
        let depth = match door {
            Side::North | Side::South => site.size.y,
            Side::East | Side::West => site.size.x,
        };
        let span = match c.roof {
            Roof::Gable => depth,
            Roof::Hip => site.size.min_element(),
            Roof::Open => {
                if site.roof_rise.is_some() || c.eave_lip.is_some() {
                    return Err("open roof cannot have roof_rise or eave_lip".into());
                }
                return Ok(());
            }
        };
        let rise = site.roof_rise.ok_or("kit requires roof_rise")?;
        if !self.clears_door(self.eaves(c), span as f32, wall, rise) {
            return Err("eaves obstruct the doorway; raise wall_height or lower roof_rise".into());
        }
        Ok(())
    }

    fn validate_wing(body: &Site, door: Side, c: Construction, wing: Wing) -> Result<(), String> {
        if c.roof == Roof::Open {
            return Err("a wing joins a roofed body".into());
        }
        // The body's wall the wing joins runs across its normal.
        let along = wing.side().normal(door).perp().abs().dot(body.size) as f32;
        let (width, offset) = wing.span();
        // A wing snapped to the wall's bays may reach its corner to within
        // rounding.
        if offset.abs() + width * 0.5 > along * 0.5 + 1e-4 {
            return Err("a wing must stand within the wall it joins".into());
        }
        let (wall, _) = wing.walls(body);
        let Wing { width, depth, .. } = wing;
        if width < WING_WIDTH - 1e-4 || depth < 2. {
            return Err("a wing needs 2.5 m of width and 2 m of depth".into());
        }
        if wing.plan == Plan::Round && depth < width * 0.5 + ROUND_NECK {
            return Err("a round wing needs 0.5 m of straight wall before its half circle".into());
        }
        if wall < 2.6 {
            return Err("a wing under these eaves would be lower than 2.6 m".into());
        }
        Ok(())
    }
}

fn winged(plot: &Site, WingSize { plan, width, depth }: WingSize, side: Flank) -> Option<Site> {
    let door = plot.door?;
    let n = side.normal(door);
    let along = DVec2::new(n.y, -n.x);
    let wall = n.perp().abs().dot(plot.size) as f32;
    let back = along.dot(-door.normal()) > 0.;
    let (width, offset) = on_bays(wall, width, side, back);
    Some(joined(plot, Wing::new(plan, side, offset, width, depth), n))
}

fn joined(site: &Site, wing: Wing, n: DVec2) -> Site {
    let mut grown = site.clone();
    grown.center += site.frame().turn(n * f64::from(wing.depth() * 0.5));
    grown.size += n.abs() * f64::from(wing.depth());
    let c = grown.construction.as_mut().expect("a fitted building");
    let wings: Vec<_> = c.wings.iter().copied().chain([wing]).collect();
    c.wings = wings[..].try_into().expect("one wing per wall");
    grown
}

pub(crate) fn rejoin(site: &Site, wing: Wing, n: DVec2, snap: bool) -> Option<Site> {
    let door = site.door?;
    let side = [Flank::Back, Flank::Left, Flank::Right]
        .into_iter()
        .find(|f| f.normal(door) == n)?;
    let Wing {
        mut offset,
        mut width,
        ..
    } = wing;
    if snap {
        let wall = n.perp().abs().dot(site.body().size) as f32;
        let back = DVec2::new(n.y, -n.x).dot(-door.normal()) > 0.;
        (width, offset) = on_bays(wall, width, side, back);
    }
    let wing = Wing {
        side,
        offset,
        width,
        ..wing
    };
    let grown = joined(site, wing, n);
    (crate::validate_site(&grown).is_ok() && grown.size.max_element() <= crate::MAX_BAKED_PARCEL)
        .then_some(grown)
}

const WING_WIDTH: f32 = 2.5;
pub(crate) const ROUND_NECK: f32 = 0.5;

fn on_bays(wall: f32, width: f32, side: Flank, back: bool) -> (f32, f32) {
    let halves = 2 * bays(wall);
    let half = wall / halves as f32;
    let mut m = ((width / half).round() as u32).clamp(1, halves);
    while (m as f32) * half < WING_WIDTH - 1e-4 && m < halves {
        m += 1;
    }
    let first = match side {
        Flank::Back => (halves - m) / 2,
        _ if back => halves - m,
        _ => 0,
    };
    let edge = |k: u32| k as f32 * half - wall * 0.5;
    let (lo, hi) = (edge(first), edge(first + m));
    (hi - lo, (lo + hi) * 0.5)
}

#[cfg(test)]
mod tests;
