use super::{Deserialize, LazyLock, Stream};
use crate::traffic::Schedule;
use schemars::JsonSchema;
use serde::Serialize;
use std::{collections::BTreeMap, fmt, num::NonZeroU32, str::FromStr};

pub(crate) type Dye = [u8; 3];
crate::state::state!(plain Kind);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VillagerKit {
    #[serde(deserialize_with = "named")]
    kinds: Vec<Entry>,
    pub gaits: Gaits,
    pub sleeve: Block,
    pub hand: Block,
    pub holds: BTreeMap<String, Vec<Part>>,
    pub leg: Block,
    pub harness: Vec<Part>,
    pub loads: BTreeMap<String, Recipe>,
    pub unknown: Recipe,
}

fn named<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<Entry>, D::Error> {
    let kinds = Vec::<serde_json::Value>::deserialize(from)?;
    let kind = |kind: serde_json::Value| {
        let name = kind["name"]
            .as_str()
            .unwrap_or("a kind without a name")
            .to_owned();
        let entry = serde_json::from_value(kind);
        entry.map_err(|e| serde::de::Error::custom(format!("{name}: {e}")))
    };
    kinds.into_iter().map(kind).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    many: String,
    mark: Mark,
    can: Can,
    takes: NonZeroU32,
    heals: Option<Heals>,
    needs: Vec<Needs>,
    gait: Gait,
    tunics: Vec<Dye>,
    caps: Vec<Dye>,
    outfit: Vec<Part>,
    cap: Vec<Part>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Mark {
    pub color: Dye,
    pub corners: u8,
    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    pub shows: Shows,
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Shows {
    UnderOrders,
    Always,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Can {
    carry: bool,
    work: bool,
    home: bool,
    strike: Option<Strike>,
    see: bool,
    tell: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Strike {
    pub reach: f64,
    pub force: NonZeroU32,
    pub ticks: NonZeroU32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Needs {
    pub good: String,
    pub units: NonZeroU32,
    pub ticks: NonZeroU32,
    pub ahead: NonZeroU32,
}

impl Needs {
    pub(crate) fn schedule(&self) -> Schedule {
        Schedule {
            units: self.units.get(),
            ticks: self.ticks.get(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Heals {
    pub harm: NonZeroU32,
    pub ticks: NonZeroU32,
    pub when: When,
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum When {
    Always,
    OffTheJob,
}

impl Heals {
    pub(crate) fn on(&self, tick: u64, off_the_job: bool) -> u32 {
        let due = tick.is_multiple_of(self.ticks.get().into());
        let fits = self.when == When::Always || off_the_job;
        if due && fits { self.harm.get() } else { 0 }
    }

    pub(crate) fn next(&self, tick: u64) -> u64 {
        let every = u64::from(self.ticks.get());
        (tick / every + 1) * every
    }
}

/// What someone is: an entry of the kit, known by its name.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String")]
pub struct Kind(u8);

crate::basis::catalog!(
    Kind: Entry,
    Ok(&VILLAGERS.kinds[..]),
    name = |kind| kind.name.as_str(),
    |name| {
        let known: Vec<_> = Kind::all().map(Kind::name).collect();
        format!("there is no kind {name}, only {}", known.join(", "))
    }
);

impl Kind {
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        (0..VILLAGERS.kinds.len() as u8).map(Self)
    }

    pub(crate) fn is_first(&self) -> bool {
        self.0 == 0
    }

    pub(crate) fn index(self) -> usize {
        self.0.into()
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn called(self, n: usize) -> &'static str {
        let entry = self.entry();
        if n == 1 { &entry.name } else { &entry.many }
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn mark(self) -> Mark {
        self.entry().mark
    }

    pub(crate) fn carries(self) -> bool {
        self.entry().can.carry
    }

    pub(crate) fn works(self) -> bool {
        self.entry().can.work
    }

    pub(crate) fn sees(self) -> bool {
        self.entry().can.see
    }

    pub(crate) fn tells(self) -> bool {
        self.entry().can.tell
    }

    pub(crate) fn lives_in_houses(self) -> bool {
        self.entry().can.home
    }

    pub(crate) fn strike(self) -> Option<&'static Strike> {
        self.entry().can.strike.as_ref()
    }

    pub(crate) fn takes(self) -> NonZeroU32 {
        self.entry().takes
    }

    pub(crate) fn heals(self) -> Option<&'static Heals> {
        self.entry().heals.as_ref()
    }

    pub(crate) fn needs(self) -> &'static [Needs] {
        &self.entry().needs
    }

    pub(crate) fn gait(self) -> &'static Gait {
        &self.entry().gait
    }

    pub(crate) fn clothes(self) -> [&'static [Part]; 2] {
        let entry = self.entry();
        [&entry.outfit, &entry.cap]
    }

    // Two RGB555 dyes and a two-bit brim cut fit beside the foot contacts.
    pub(crate) fn roll_outfit(self, id: usize) -> u32 {
        let Entry { tunics, caps, .. } = self.entry();
        let mut roll = Stream::new(id as u32, 0);
        let mut pick = |dyes: &[Dye]| packed(dyes[roll.pick(dyes.len() as u32) as usize]);
        pick(tunics) | pick(caps) << 15 | roll.pick(4) << 30
    }
}

fn packed(dye: Dye) -> u32 {
    let [r, g, b] = dye.map(|c| u32::from(c) >> 3);
    r | g << 5 | b << 10
}

pub(crate) fn bandaged(outfit: u32) -> u32 {
    packed([150, 28, 24]) | packed([248, 244, 232]) << 15 | (outfit >> 30) << 30
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Kind {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        Self::named(name)
    }
}

impl crate::fingerprint::Canonical for Kind {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        self.name().feed(out);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Gaits {
    pub crew: Gait,
    pub laden: Gait,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Gait {
    pub wide: f64,
    pub slope: f64,
    pub open: Option<f64>,
    pub steps: f64,
}

impl Gait {
    fn check(&self) -> Result<(), String> {
        // On anything steeper the ground meets a corner of the body, however
        // the slope lies.
        let rise = self.slope * self.wide * std::f64::consts::FRAC_1_SQRT_2;
        if !(0. ..crate::basis::BODY_CLEARANCE).contains(&rise) {
            return Err("nobody can stand on ground that steep".into());
        }
        (self.steps >= 1. && self.open.is_none_or(|price| price > 0.))
            .then_some(())
            .ok_or_else(|| "no stretch of ground is free".into())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recipe {
    pub arms: Arms,
    pub parts: Vec<Part>,
    #[serde(default)]
    pub lie: bool,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(from = "String")]
pub(crate) enum Arms {
    Swing,
    Hold(String),
}

impl From<String> for Arms {
    fn from(name: String) -> Self {
        if name == "swing" {
            Self::Swing
        } else {
            Self::Hold(name)
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Part {
    Block(Block),
    Turned(Turned),
    Beam(Beam),
    Wheel(Wheel),
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Beam {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub size: [f32; 2],
    pub paint: Swatch,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Wheel {
    pub hub: [f32; 3],
    pub width: f32,
    pub rim: f32,
    pub spokes: u8,
    pub paint: Swatch,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Block {
    pub at: [f64; 3],
    pub size: [f32; 3],
    pub paint: Swatch,
    #[serde(default)]
    pub hangs: bool,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Turned {
    pub rings: Vec<[f32; 5]>,
    pub paint: Swatch,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Swatch {
    Tunic,
    Cap,
    Leather,
    Linen,
    Plain(Dye),
    Wash(Dye),
    Timber(Dye),
    Oak(Dye),
}

pub(crate) static VILLAGERS: LazyLock<VillagerKit> = LazyLock::new(|| {
    VillagerKit::parse(include_str!("../../assets/villagers.json"))
        .unwrap_or_else(|e| panic!("assets/villagers.json: {e}"))
});

impl VillagerKit {
    pub(crate) fn parse(json: &str) -> Result<Self, String> {
        let kit: Self = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let first = kit.kinds.first().ok_or("somebody has to be here")?;
        if !(first.can.carry && first.can.work && first.can.home) {
            return Err("houses and crews are filled with the first kind".into());
        }
        for (i, kind) in kit.kinds.iter().enumerate() {
            crate::validate_id(&kind.name)?;
            if i > 255 || kit.kinds[..i].iter().any(|k| k.name == kind.name) {
                return Err(format!("{} is there twice", kind.name));
            }
            kind.check().map_err(|e| format!("{}: {e}", kind.name))?;
            let mut others = kit.kinds[..i].iter();
            if let Some(k) = others.find(|k| k.mark.corners == kind.mark.corners) {
                return Err(format!("{} has the mark of {}", kind.name, k.name));
            }
        }
        let Gaits { crew, laden } = &kit.gaits;
        crew.check().and(laden.check())?;
        // Every leg is swept with one of these two bodies.
        if [crew.wide, laden.wide] != [crate::basis::WIDTH, crate::basis::LOADED_WIDTH] {
            return Err("a crew is as wide on open ground as on a road".into());
        }
        let holds = kit.holds.iter().map(|(name, parts)| (name.as_str(), parts));
        let loads = kit.recipes().map(|(good, r)| (good, &r.parts));
        let harness = std::iter::once(("harness", &kit.harness));
        for (name, parts) in harness.chain(holds).chain(loads) {
            check_parts(name, parts)?;
        }
        for (good, recipe) in kit.recipes() {
            kit.check_arms(good, &recipe.arms)?;
        }
        Ok(kit)
    }

    pub(crate) fn check_arms(&self, user: &str, arms: &Arms) -> Result<(), String> {
        match arms {
            Arms::Hold(hold) if !self.holds.contains_key(hold) => {
                Err(format!("{user} uses an unknown hold {hold}"))
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn recipes(&self) -> impl Iterator<Item = (&str, &Recipe)> {
        std::iter::once(("unknown", &self.unknown))
            .chain(self.loads.iter().map(|(good, r)| (good.as_str(), r)))
    }
}

impl Entry {
    fn check(&self) -> Result<(), String> {
        if self.tunics.is_empty() || self.caps.is_empty() {
            return Err("tunics and caps need at least one dye".into());
        }
        let Mark { color, corners, .. } = self.mark;
        if !(3..=6).contains(&corners) || color.iter().all(|c| *c < 128) || self.many.is_empty() {
            return Err(
                "a mark needs 3 to 6 corners and a light color, and a kind a plural".into(),
            );
        }
        self.gait.check()?;
        for (i, need) in self.needs.iter().enumerate() {
            crate::roles::good(&need.good)?;
            if self.needs[..i].iter().any(|n| n.good == need.good) {
                return Err(format!("it needs {} twice", need.good));
            }
        }
        let near = crate::traffic::walk::PAST;
        if (self.can.strike.as_ref()).is_some_and(|s| !(near..=16.).contains(&s.reach)) {
            return Err("a strike has to reach past the bodies, and no farther than 16 m".into());
        }
        check_parts("outfit", &self.outfit)?;
        check_parts("cap", &self.cap)
    }
}

pub(crate) fn check_parts(name: &str, parts: &[Part]) -> Result<(), String> {
    if parts.is_empty() {
        return Err(format!("{name} has no parts"));
    }
    for part in parts {
        match part {
            Part::Turned(t) if t.rings.len() < 2 => {
                return Err(format!(
                    "{name} has a turned part with fewer than two rings"
                ));
            }
            Part::Wheel(w) if w.spokes < 3 || w.rim <= 0. || w.rim >= w.hub[1] => {
                return Err(format!(
                    "{name} has a wheel without spokes or a rim inside its hub"
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

#[test]
fn whoever_is_hurt_gets_better_as_fast_as_their_entry_says() {
    let mut json: serde_json::Value =
        serde_json::from_str(include_str!("../../assets/villagers.json")).unwrap();
    let mut whole_after = |heals: serde_json::Value| {
        json["kinds"][0]["heals"] = heals;
        let kit = VillagerKit::parse(&json.to_string()).unwrap();
        let heals = kit.kinds[0].heals.as_ref()?;
        let mut hurt = 40u32;
        let mut tick = 0;
        while hurt > 0 {
            tick = heals.next(tick);
            assert!(heals.when == When::Always || heals.on(tick, false) == 0);
            hurt = hurt.saturating_sub(heals.on(tick, true));
        }
        Some(tick)
    };
    let slow = whole_after(serde_json::json!({"harm": 1, "ticks": 90, "when": "off_the_job"}));
    let fast = whole_after(serde_json::json!({"harm": 4, "ticks": 90, "when": "always"}));
    assert!(fast.is_some() && fast < slow, "{fast:?} {slow:?}");
    assert_eq!(whole_after(serde_json::Value::Null), None);
}
