//! The embedded kit describes choices, not a save format. A placed building
//! needs only its Site and the shared part definitions, never a random stream.
use crate::{
    Side, Site,
    generate::{Few, Stream},
};
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

pub(crate) mod dressing;
pub(crate) mod parts;
pub(crate) mod vehicles;
pub(crate) mod villagers;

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

/// Selects future rolls, independently of the current landmark.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Archetype {
    #[default]
    House,
    Mill,
    Watermill,
    Store,
    Bakery,
}

impl Archetype {
    pub(crate) const ALL: [Self; 5] = [
        Self::House,
        Self::Mill,
        Self::Watermill,
        Self::Store,
        Self::Bakery,
    ];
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
    /// Open is a saved plain house only, without a rise, eave lip or landmark.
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
    /// The outward normal of this wall on the ground plane, as (x, z).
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
/// right when facing the wall from outside.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "plan", rename_all = "snake_case", deny_unknown_fields)]
pub enum Wing {
    /// A lower gabled range at right angles to the wall it joins. Its
    /// ridge stays under the body's roof, so its walls follow from the
    /// body's pitch.
    Joined {
        side: Flank,
        offset: f32,
        width: f32,
        depth: f32,
    },
    /// A round end: two straight walls run out from the body's wall and
    /// close in a half circle as wide as the wing, under a cone that
    /// carries the ridge on. Its walls and pitch follow the body's as a
    /// joined wing's do.
    Round {
        side: Flank,
        offset: f32,
        width: f32,
        depth: f32,
    },
}

/// The plan of a wing: a gabled range or a round end.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Plan {
    #[default]
    Joined,
    Round,
}

/// Fills the unused slots of a wing list; never built.
impl Default for Wing {
    fn default() -> Self {
        Wing::Joined {
            side: Flank::Back,
            offset: 0.,
            width: 0.,
            depth: 0.,
        }
    }
}

impl Wing {
    /// A wing of `plan` on `side`.
    pub(crate) fn new(plan: Plan, side: Flank, offset: f32, width: f32, depth: f32) -> Self {
        match plan {
            Plan::Joined => Wing::Joined {
                side,
                offset,
                width,
                depth,
            },
            Plan::Round => Wing::Round {
                side,
                offset,
                width,
                depth,
            },
        }
    }

    pub(crate) fn plan(self) -> Plan {
        match self {
            Wing::Joined { .. } => Plan::Joined,
            Wing::Round { .. } => Plan::Round,
        }
    }

    /// Its side, offset, width and depth, whatever its plan.
    pub(crate) fn parts(self) -> (Flank, f32, f32, f32) {
        match self {
            Wing::Joined {
                side,
                offset,
                width,
                depth,
            }
            | Wing::Round {
                side,
                offset,
                width,
                depth,
            } => (side, offset, width, depth),
        }
    }

    /// How far the wing reaches out from the body, in metres.
    pub(crate) fn depth(self) -> f32 {
        self.parts().3
    }

    pub(crate) fn side(self) -> Flank {
        self.parts().0
    }

    /// The form whose eave lip the wing's roof takes, whatever the body's
    /// roll. A round end's cone carries a gable's lip.
    pub(crate) fn roof(self) -> Roof {
        Roof::Gable
    }

    /// Wall height and roof rise for a wing joined to `body`. A wing
    /// takes the body's pitch across its own width and sets its ridge
    /// 0.3 m under the body's eaves. Validation measures the built roofs.
    pub(crate) fn walls(self, body: &Site) -> (f32, f32) {
        let (_, _, width, _) = self.parts();
        let wall = body.wall_height.unwrap_or(3.);
        let depth = match body.door {
            Some(Side::East | Side::West) => body.size.x,
            _ => body.size.y,
        } as f32;
        let rise = body.rise() * width / depth;
        (wall - rise - 0.3, rise)
    }

    /// Width along its wall and offset from the wall's centre.
    pub(crate) fn span(self) -> (f32, f32) {
        let (_, offset, width, _) = self.parts();
        (width, offset)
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
    /// How far the axle runs on beyond the hub.
    pub(crate) const TIP: f64 = 0.3;

    /// Reach out from the wall to the axle tip, rounded out.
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

/// Inclusive height intervals in centimetres. Each list entry has one
/// ticket in the draw; repeat an entry to increase its weight.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Building {
    wall_cm: [u16; 2],
    rise_cm: [u16; 2],
    /// Generated buildings always have a roof: gable or hip only.
    roofs: Vec<Roof>,
    front_bays: Vec<Bay>,
    side_bays: Vec<Bay>,
    plaster: Vec<Finish>,
    tiles: Vec<Finish>,
    /// A rotor from `rotors` that every building of this kind carries.
    #[serde(default)]
    rotor: Option<String>,
    /// The joined wings a generated building of this kind may grow; none
    /// when absent.
    #[serde(default)]
    wings: Vec<WingSize>,
    /// Fewest and most people who live in one; nobody when absent.
    #[serde(default)]
    household: Option<[u16; 2]>,
    /// Whoever comes here tells what they have seen.
    #[serde(default)]
    reports: bool,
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
    pub paints: [crate::barrier::Pigment; 2],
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
    /// The pot on a mill's flue, those on a bakery's oven stacks, and the
    /// trim along the fascia of a loading canopy. Without one, nothing.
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
    pub rubble: std::collections::BTreeMap<String, crate::barrier::Rubble>,
    rotors: std::collections::BTreeMap<String, Rotor>,
    house: Building,
    mill: Building,
    watermill: Building,
    bakery: Building,
    store: Building,
}

static KIT: LazyLock<Result<BuildingKit, String>> =
    LazyLock::new(|| BuildingKit::load(include_str!("../assets/buildings.json")));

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

    pub(crate) fn load(json: &str) -> Result<Self, String> {
        let kit: Self = serde_json::from_str(json).map_err(|e| e.to_string())?;
        // A 4 m wall may fit three bays. Keep room for posts and both
        // jambs and the top beam. Two open braces take 7 cm each, leaving
        // at least 86 cm clear for an 80 cm load. The plate underside
        // on the lowest allowed wall is 2.60 - 0.14 - 0.08 - 0.10 m.
        if !(1.0..=1.04).contains(&kit.door.width) || !(2.1..=2.28).contains(&kit.door.head) {
            return Err("door needs width 1..1.04 m and head 2.1..2.28 m".into());
        }
        kit.parts.check(&crate::geometry::building_parts())?;
        crate::barrier::check_rubble(&kit.parts, &kit.rubble)?;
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
                opening(door.width, crate::geometry::FLOOR, door.head),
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
        {
            if parts::parts().find(&carried.part).is_none() {
                return Err(format!("{} is not in assets/parts.json", carried.part));
            }
            carried.paints.iter().try_for_each(|p| p.check())?;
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
        for archetype in Archetype::ALL {
            if let Some(name) = &kit.building(archetype).rotor
                && !kit.rotors.contains_key(name)
            {
                return Err(format!("{archetype:?} names an unknown rotor {name}"));
            }
        }
        if !(0.2..=0.8).contains(&kit.hip.ridge_fraction) {
            return Err("hip ridge_fraction must be 0.2..0.8".into());
        }
        for (name, b) in [
            ("house", &kit.house),
            ("mill", &kit.mill),
            ("watermill", &kit.watermill),
            ("bakery", &kit.bakery),
            ("store", &kit.store),
        ] {
            for (field, [min, max], lo, hi) in [
                ("wall_cm", b.wall_cm, 260, 600),
                ("rise_cm", b.rise_cm, 50, 400),
            ] {
                if min < lo || max > hi || min > max {
                    return Err(format!(
                        "{name}.{field} needs an ordered range in {lo}..{hi}"
                    ));
                }
            }
            for (field, count) in [
                ("roofs", b.roofs.len()),
                ("front_bays", b.front_bays.len()),
                ("side_bays", b.side_bays.len()),
                ("plaster", b.plaster.len()),
                ("tiles", b.tiles.len()),
            ] {
                if count == 0 {
                    return Err(format!("{name}.{field} needs at least one choice"));
                }
            }
            if (b.household).is_some_and(|[min, max]| min < 1 || max > 12 || min > max) {
                return Err(format!("{name}.household needs an ordered range in 1..12"));
            }
            if (b.wings.iter()).any(|w| w.width < 2.5 || w.depth < 2. || w.depth > 3.) {
                return Err(format!(
                    "{name}.wings need 2.5 m of width and 2..3 m of depth"
                ));
            }
            // Keep the original clearance envelope on the steepest 4 m
            // plot, even though the tile bed now lifts the soffit.
            for &form in &b.roofs {
                if form == Roof::Open {
                    return Err(format!("{name}.roofs cannot generate an open hall"));
                }
                if !kit.clears_door(
                    kit.lip(form).max(kit.town_eave_lip),
                    4.,
                    f32::from(b.wall_cm[0]) / 100.,
                    f32::from(b.rise_cm[1]) / 100.,
                ) {
                    return Err(format!(
                        "{name} {form:?} eaves obstruct the doorway; reduce rise or overhang"
                    ));
                }
            }
        }
        if kit.watermill.wall_cm[0] < 400
            || kit.watermill.rise_cm[0] < 150
            || kit.watermill.roofs.iter().any(|r| *r != Roof::Gable)
        {
            return Err("watermill needs a 4 m wall and a 1.5 m gable".into());
        }
        Ok(kit)
    }

    fn building(&self, archetype: Archetype) -> &Building {
        match archetype {
            Archetype::House => &self.house,
            Archetype::Mill => &self.mill,
            Archetype::Watermill => &self.watermill,
            Archetype::Bakery => &self.bakery,
            Archetype::Store => &self.store,
        }
    }

    /// Whether news is handed in at the door of such a building.
    pub(crate) fn takes_reports(&self, archetype: Archetype) -> bool {
        self.building(archetype).reports
    }

    /// How many people live in the building `id` of this kind in a valley of
    /// this seed. On a stream of its own, so that it moves no other roll.
    pub(crate) fn household(&self, archetype: Archetype, seed: u32, id: &str) -> u16 {
        let Some([min, max]) = self.building(archetype).household else {
            return 0;
        };
        min + Stream::named(seed, id).pick(u32::from(max - min) + 1) as u16
    }

    /// The wings a generated building of this kind may grow.
    pub(crate) fn wings(&self, archetype: Archetype) -> &[WingSize] {
        &self.building(archetype).wings
    }

    /// A wingless `plot` grown by one wing of its kind on each side, in a
    /// seeded order of sides and with a seeded size, snapped to the bays
    /// of the wall it joins (see [`on_bays`]). The parcel grows
    /// out on the wing's side, so its body stays the plot and its door
    /// stays put. A side wing stands flush with the back wall. Candidates longer
    /// than `longest` are left out; placement decides which of the others
    /// has room.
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

    /// Every body a generated building of this kind can have: each roof,
    /// plain and with each wing. Heights and finishes are a seed's own roll,
    /// the first that builds the body and repeats the fewest finishes.
    #[cfg(feature = "viewer")]
    pub(crate) fn variants(
        &self,
        archetype: Archetype,
        door: Side,
    ) -> Result<Vec<(crate::showcase::Variant, Site)>, String> {
        let b = self.building(archetype);
        let kind = format!("{archetype:?}");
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
        let mut out: Vec<(crate::showcase::Variant, Site)> = Vec::new();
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
                        let mut site = Site::new([0.; 2], [5.; 2], Some(door));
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
                out.push((crate::showcase::Variant { name, facts }, site));
            }
        }
        Ok(out)
    }

    /// The rotor every building of this kind carries, if any.
    pub(crate) fn rotor(&self, archetype: Archetype) -> Option<&Rotor> {
        let name = self.building(archetype).rotor.as_ref()?;
        Some(&self.rotors[name])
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

    // The covered entrance needs a taller lintel course. Old street and
    // town stores keep their original bays, eaves and ground footprint.
    pub(crate) fn loading_store(&self, site: &mut Site, seed: u32) {
        self.roll(site, Archetype::Store, seed);
        site.construction.as_mut().unwrap().front_bay = Bay::Loading;
        site.wall_height = site.wall_height.map(|h| h + 0.9);
    }

    pub(crate) fn validate(&self, site: &Site, door: Side, c: Construction) -> Result<(), String> {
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
        if c.side_bay == Bay::Loading
            || (c.front_bay == Bay::Loading && (c.archetype != Archetype::Store || wall < 3.75))
        {
            return Err("a loading bay needs a store entrance and a 3.75 m wall".into());
        }
        let depth = match door {
            Side::North | Side::South => site.size.y,
            Side::East | Side::West => site.size.x,
        };
        let span = match c.roof {
            Roof::Gable => depth,
            Roof::Hip => site.size.min_element(),
            Roof::Open => {
                if c.archetype != Archetype::House || site.landmark.is_some() {
                    return Err("open roof requires a plain house without a landmark".into());
                }
                if site.roof_rise.is_some() || c.eave_lip.is_some() {
                    return Err("open roof cannot have roof_rise or eave_lip".into());
                }
                return Ok(());
            }
        };
        let rise = site.roof_rise.ok_or("kit requires roof_rise")?;
        if c.archetype == Archetype::Bakery && site.landmark.is_some() {
            return Err("bakery stacks already occupy the roof".into());
        }
        if c.archetype == Archetype::Watermill
            && (wall < 4. || rise < 1.5 || c.roof != Roof::Gable || site.landmark.is_some())
        {
            return Err(
                "watermill needs a 4 m wall and a 1.5 m gable without a roof landmark".into(),
            );
        }
        if !self.clears_door(self.eaves(c), span as f32, wall, rise) {
            return Err("eaves obstruct the doorway; raise wall_height or lower roof_rise".into());
        }
        if !c.wings.is_empty() && !crate::geometry::wing_clears(&parcel, self) {
            return Err("a wing's roof must stay under the body's eaves".into());
        }
        if !c.wings.is_empty() && !crate::geometry::wing_room(&parcel, self) {
            return Err("a wing may not stand on what the building builds outside its body".into());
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
        let (_, _, width, depth) = wing.parts();
        if width < WING_WIDTH - 1e-4 || depth < 2. {
            return Err("a wing needs 2.5 m of width and 2 m of depth".into());
        }
        if wing.plan() == Plan::Round && depth < width * 0.5 + ROUND_NECK {
            return Err("a round wing needs 0.5 m of straight wall before its half circle".into());
        }
        if wall < 2.6 {
            return Err("a wing under these eaves would be lower than 2.6 m".into());
        }
        Ok(())
    }
}

/// `plot` grown by one wing of this size on `side`, on that wall's bays.
/// None without a door.
fn winged(plot: &Site, WingSize { plan, width, depth }: WingSize, side: Flank) -> Option<Site> {
    let door = plot.door?;
    let n = side.normal(door);
    // The direction a positive offset moves the wing along its wall.
    let along = DVec2::new(n.y, -n.x);
    let wall = n.perp().abs().dot(plot.size) as f32;
    let back = along.dot(-door.normal()) > 0.;
    let (width, offset) = on_bays(wall, width, side, back);
    Some(joined(plot, Wing::new(plan, side, offset, width, depth), n))
}

/// `site` with `wing` joined outside its body on the wall facing `n`: the
/// parcel grows out on that side by the wing's depth.
fn joined(site: &Site, wing: Wing, n: DVec2) -> Site {
    let mut grown = site.clone();
    grown.center += site.frame().turn(n * f64::from(wing.depth() * 0.5));
    grown.size += n.abs() * f64::from(wing.depth());
    let c = grown.construction.as_mut().expect("a fitted building");
    let wings: Vec<_> = c.wings.iter().copied().chain([wing]).collect();
    c.wings = wings[..].try_into().expect("one wing per wall");
    grown
}

/// A refitted `site` with `wing`, which stood on the wall facing `n`, on
/// that same wall: its side follows the new door, its place along the wall
/// stays. With `snap`, the wall may have changed length, and the wing
/// takes its generated place on the wall's bays again. None when that wall
/// now holds the door or the wing no longer fits.
pub(crate) fn rejoin(site: &Site, wing: Wing, n: DVec2, snap: bool) -> Option<Site> {
    let door = site.door?;
    let side = [Flank::Back, Flank::Left, Flank::Right]
        .into_iter()
        .find(|f| f.normal(door) == n)?;
    let (_, mut offset, mut width, depth) = wing.parts();
    if snap {
        let wall = n.perp().abs().dot(site.body().size) as f32;
        let back = DVec2::new(n.y, -n.x).dot(-door.normal()) > 0.;
        (width, offset) = on_bays(wall, width, side, back);
    }
    let wing = Wing::new(wing.plan(), side, offset, width, depth);
    let grown = joined(site, wing, n);
    (crate::validate_site(&grown).is_ok() && grown.size.max_element() <= crate::MAX_BAKED_PARCEL)
        .then_some(grown)
}

/// The narrowest wing, along its wall.
const WING_WIDTH: f32 = 2.5;

/// The shortest straight walls between the body and a round end.
pub(crate) const ROUND_NECK: f32 = 0.5;

/// A generated wing's width and offset along a body wall of length `wall`,
/// snapped so each of its edges falls on a post or the middle of one of
/// that wall's bays. Any bay it reaches it covers at least to the middle,
/// where the opening is, so it never takes a window it only grazes. It
/// takes the whole number of half bays nearest `width`, and at least
/// [`WING_WIDTH`]. A back wing stands as near the
/// wall's middle as that allows; a side wing stands flush with the back
/// wall, at the wall's positive end if `back`.
fn on_bays(wall: f32, width: f32, side: Flank, back: bool) -> (f32, f32) {
    let halves = 2 * crate::geometry::bays(wall);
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
