//! Saved inputs only. Time changes by command or accepted ticks, never by drawing.
use crate::fingerprint::{Canonical, Section};
use glam::{Vec2, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use std::{collections::BTreeMap, f32::consts::TAU, num::NonZeroU16, sync::LazyLock};

#[cfg(test)]
mod progression;

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Environment {
    /// Civil minute since midnight. Omit the environment for fixed noon.
    #[schemars(range(min = 0, max = 1439))]
    #[serde(deserialize_with = "read_minute")]
    minute: u16,
    /// Omit to keep the minute fixed, even during playback.
    #[serde(skip_serializing_if = "Option::is_none")]
    progression: Option<Progression>,
    /// Opt in to weather. Omit for a dry, clear plan.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_weather"
    )]
    #[schemars(with = "Weather")]
    pub(crate) weather: Option<Weather>,
    /// Quantities held at a value, by name. The rest follow the clock.
    #[serde(skip_serializing_if = "Held::is_empty")]
    held: Held,
    /// How wet open ground is, in thousandths, as the running clock left it.
    /// Omitted, it is what a day of this weather leaves by this minute.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_soaked"
    )]
    #[schemars(range(min = 0, max = 1000))]
    soaked: Option<u16>,
    /// How far the rain that soaked it leaned: metres east and south per
    /// thousand of fall. Only beside `soaked`.
    #[serde(
        default,
        skip_serializing_if = "upright",
        deserialize_with = "read_lean"
    )]
    #[schemars(inner(range(min = -2000, max = 2000)))]
    lean: [i16; 2],
}

/// One part of the light or the air that follows the clock until it is
/// held. Most values are percentages; 100 is noon's own light, and the
/// authored haze and mist.
#[derive(Clone, Copy, Debug, Eq, Hash, JsonSchema, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Quantity {
    Sun,
    Sky,
    Lamps,
    Exposure,
    Mist,
    Haze,
    Cloud,
    Rain,
    Wet,
    Wind,
    WindFrom,
    Gusts,
    River,
}

impl Quantity {
    /// The name in commands and saved plans.
    fn id(self) -> String {
        let id = serde_json::to_value(self).expect("a plain name");
        id.as_str().expect("a plain name").to_owned()
    }
}

struct Row {
    quantity: Quantity,
    name: &'static str,
    hint: &'static str,
    unit: &'static str,
    range: [u16; 2],
}

/// Every quantity, in the order of `Quantity`. A row here is all the panel,
/// the commands and the saved plan need to know about a new one.
const QUANTITIES: [Row; 13] = [
    Row {
        quantity: Quantity::Sun,
        name: "Sun and moon",
        hint: "Direct light, and the shadows it casts",
        unit: "%",
        range: [0, 150],
    },
    Row {
        quantity: Quantity::Sky,
        name: "Sky light",
        hint: "Light from the whole sky, which fills the shadows",
        unit: "%",
        range: [0, 150],
    },
    Row {
        quantity: Quantity::Lamps,
        name: "Lamps",
        hint: "How many kinds of light burn: lanterns by night, windows until bedtime, hearths by day too",
        unit: "%",
        range: [0, 200],
    },
    Row {
        quantity: Quantity::Exposure,
        name: "Exposure",
        hint: "How far the picture is brightened",
        unit: "%",
        range: [50, 250],
    },
    Row {
        quantity: Quantity::Mist,
        name: "Mist",
        hint: "Mist over the lowest ground, by the river first",
        unit: "%",
        range: [0, 600],
    },
    Row {
        quantity: Quantity::Haze,
        name: "Haze",
        hint: "Haze that thickens with distance; the wider the view, the more it hides",
        unit: "%",
        range: [0, 2000],
    },
    Row {
        quantity: Quantity::Cloud,
        name: "Clouds",
        hint: "How much of the sky is covered, which dims and greys the light",
        unit: "%",
        range: [0, 100],
    },
    Row {
        quantity: Quantity::Rain,
        name: "Rain",
        hint: "How hard it rains",
        unit: "%",
        range: [0, 100],
    },
    Row {
        quantity: Quantity::Wet,
        name: "Wet ground",
        hint: "How wet the ground under the open sky is; rain soaks it and it dries after",
        unit: "%",
        range: [0, 100],
    },
    Row {
        quantity: Quantity::Wind,
        name: "Wind",
        hint: "How hard it blows; 100 is as much as the valley gets in a gale",
        unit: "%",
        range: [0, 150],
    },
    Row {
        quantity: Quantity::WindFrom,
        name: "Wind from",
        hint: "Where it blows from: 0 is north, 90 east, 180 south, 270 west",
        unit: "°",
        range: [0, 359],
    },
    Row {
        quantity: Quantity::Gusts,
        name: "Gusts",
        hint: "How much it swells and drops as gusts cross the valley",
        unit: "%",
        range: [0, 100],
    },
    Row {
        quantity: Quantity::River,
        name: "River sound",
        hint: "How loud the river is, against what its own water makes",
        unit: "%",
        range: [0, 200],
    },
];

impl<'de> Deserialize<'de> for Quantity {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let name = String::deserialize(input)?;
        let known = QUANTITIES.map(|row| (row.quantity, row.quantity.id()));
        let found = known.iter().find(|(_, id)| *id == name);
        found.map(|(quantity, _)| *quantity).ok_or_else(|| {
            let ids = known.map(|(_, id)| id).join(", ");
            D::Error::custom(format!("there is no {name:?} to hold; choose from {ids}"))
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Held([Option<u16>; QUANTITIES.len()]);

impl Held {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn named(self) -> impl Iterator<Item = (Quantity, u16)> {
        let rows = QUANTITIES.iter().zip(self.0);
        rows.filter_map(|(row, value)| Some((row.quantity, value?)))
    }

    fn set(&mut self, quantity: Quantity, value: Option<u16>) -> Result<(), String> {
        let row = &QUANTITIES[quantity as usize];
        if value.is_some_and(|v| !(row.range[0]..=row.range[1]).contains(&v)) {
            return Err(takes(row.name, row.range, row.unit));
        }
        self.0[quantity as usize] = value;
        Ok(())
    }
}

impl Serialize for Held {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        out.collect_map(self.named())
    }
}

impl<'de> Deserialize<'de> for Held {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let mut held = Self::default();
        for (quantity, value) in BTreeMap::deserialize(input)? {
            held.set(quantity, Some(value)).map_err(D::Error::custom)?;
        }
        Ok(held)
    }
}

impl JsonSchema for Held {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Held".into()
    }
    fn json_schema(out: &mut schemars::SchemaGenerator) -> schemars::Schema {
        BTreeMap::<Quantity, u16>::json_schema(out)
    }
}

fn takes(name: &str, [least, most]: [u16; 2], unit: &str) -> String {
    format!("{name} takes {least} to {most} {unit}")
}

/// A civil minute as a clock shows it.
pub(crate) fn hour(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// What a dial sets.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Key {
    Time,
    DayLength,
    Quantity(Quantity),
}

/// One adjustable part of the environment as the player reads it. The panel
/// draws a list of these and knows nothing else about them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Dial {
    pub key: Key,
    pub name: &'static str,
    pub hint: &'static str,
    pub unit: &'static str,
    pub range: [u16; 2],
    pub value: u16,
    /// Whether it is held rather than following the clock.
    pub held: bool,
    /// The word on the switch that holds it, if it has one.
    pub hold: Option<&'static str>,
    /// Named values to go straight to.
    pub marks: &'static [(&'static str, u16)],
}

impl Dial {
    /// The nearest value this dial can take.
    pub fn snap(&self, value: u16) -> u16 {
        match self.key {
            Key::DayLength => Environment::nearest_day(value),
            _ => value.clamp(self.range[0], self.range[1]),
        }
    }

    /// The setting that holds it where it stands, or lets it go again. A
    /// stopped clock is a held one, and runs again at the length it had.
    pub fn switched(&self) -> Option<u16> {
        let running = self.key == Key::DayLength;
        (self.held == running).then_some(self.value)
    }

    /// The value as the player reads it.
    pub fn text(&self) -> String {
        match self.key {
            Key::Time => hour(self.value),
            Key::Quantity(Quantity::WindFrom) => format!("{}{}", self.value, self.unit),
            _ => format!("{} {}", self.value, self.unit),
        }
    }

    /// The value a player typed, with or without the unit. Whether the dial
    /// takes it is for its command to say.
    pub fn read(&self, text: &str) -> Result<u16, String> {
        let text = text.trim().trim_end_matches(self.unit).trim();
        let value = if self.key == Key::Time {
            // A bare number is an hour.
            let (hour, minute) = text.split_once(':').unwrap_or((text, "0"));
            let part = |text: &str, end: u16| text.parse::<u16>().ok().filter(|n| *n < end);
            part(hour, 24)
                .zip(part(minute, 60))
                .map(|(hour, minute)| 60 * hour + minute)
        } else {
            text.parse().ok()
        };
        value.ok_or_else(|| match self.key {
            Key::Time => RANGE_ERROR.to_owned(),
            Key::DayLength => Environment::day_lengths(),
            Key::Quantity(_) => takes(self.name, self.range, self.unit),
        })
    }
}

/// The clock, and each quantity's value now, for a reply.
#[cfg(feature = "viewer")]
#[derive(Serialize)]
pub(crate) struct Report {
    minute: u16,
    /// Minutes a day lasts at normal speed; null while the clock stands.
    day_length: Option<u16>,
    quantities: BTreeMap<Quantity, Now>,
}

#[cfg(feature = "viewer")]
#[derive(Serialize)]
struct Now {
    value: u16,
    held: bool,
}

/// Saved inputs of the weather.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Weather {
    /// Reserved for later variation.
    #[schemars(range(max = 4294967295_u32))]
    seed: u32,
    /// East and south components, centimetres per second, of a wind that
    /// blows all day. A course's own adds to it.
    #[serde(deserialize_with = "read_wind")]
    #[schemars(inner(range(min = -800, max = 800)))]
    wind_cm_s: [i16; 2],
    #[serde(deserialize_with = "read_rain")]
    #[schemars(range(min = 0, max = 1000))]
    rain_permille: u16,
    /// The day of assets/weather.json that clouds, rain and wind follow by
    /// the clock, where `rain_permille` is how hard its showers get. Omitted, it
    /// rains that hard all day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    course: Option<Course>,
}

/// The weather at a minute of the day, in percent: how much of the sky is
/// covered, how hard it rains and blows, and how much gusts make of that.
#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Spell {
    minute: u16,
    cloud: u16,
    rain: u16,
    #[serde(default)]
    wind: u16,
    /// Where the wind blows from, in degrees from north by east.
    #[serde(default)]
    wind_from: u16,
    #[serde(default)]
    gusts: u16,
}

/// How the weather goes over a day, by name. Between two spells it runs
/// evenly from one to the next, and the last leads to the first of the next
/// day. Without any the sky stays clear and the air still.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Course {
    name: &'static str,
    spells: &'static [Spell],
}

static COURSES: LazyLock<BTreeMap<String, Vec<Spell>>> = LazyLock::new(|| {
    courses(include_str!("../assets/weather.json"))
        .unwrap_or_else(|e| panic!("assets/weather.json: {e}"))
});

fn courses(json: &str) -> Result<BTreeMap<String, Vec<Spell>>, String> {
    let courses: BTreeMap<String, Vec<Spell>> =
        serde_json::from_str(json).map_err(|e| e.to_string())?;
    for (name, spells) in &courses {
        if !spells.is_sorted_by(|a, b| a.minute < b.minute)
            || spells.iter().any(|s| s.minute > Environment::LAST)
        {
            return Err(format!(
                "{name}: minutes of one day, each later than the last"
            ));
        }
        if spells.iter().any(|s| {
            [s.cloud, s.rain, s.wind, s.gusts].iter().any(|&v| v > 100) || s.wind_from > 359
        }) {
            return Err(format!(
                "{name}: a share is 0 to 100 %, a direction 0 to 359 degrees"
            ));
        }
    }
    Ok(courses)
}

impl Course {
    fn find(courses: &'static BTreeMap<String, Vec<Spell>>, name: &str) -> Result<Self, String> {
        let found = courses.get_key_value(name);
        found
            .map(|(name, spells)| Self { name, spells })
            .ok_or_else(|| {
                let names: Vec<_> = courses.keys().map(String::as_str).collect();
                format!(
                    "no weather is named {name:?}; choose from {}",
                    names.join(", ")
                )
            })
    }

    fn at(self, time: f32) -> Hour {
        let Some(last) = self.spells.len().checked_sub(1) else {
            return Hour::default();
        };
        let next = self.spells.iter().position(|s| time < f32::from(s.minute));
        let next = next.unwrap_or(0);
        let from = &self.spells[next.checked_sub(1).unwrap_or(last)];
        let to = &self.spells[next];
        let since = |end: f32| (end - f32::from(from.minute)).rem_euclid(1440.);
        // One spell alone lasts all day.
        let t = since(time) / since(f32::from(to.minute)).max(1.);
        let mix = |a: u16, b: u16| (f32::from(a) + (f32::from(b) - f32::from(a)) * t) / 100.;
        // The wind turns the short way round.
        let bearing = f32::from(from.wind_from);
        let turn = (f32::from(to.wind_from) - bearing + 180.).rem_euclid(360.) - 180.;
        Hour {
            cloud: mix(from.cloud, to.cloud),
            rain: mix(from.rain, to.rain),
            wind: Wind {
                velocity: Wind::blowing(mix(from.wind, to.wind), bearing + turn * t),
                gusts: mix(from.gusts, to.gusts),
            },
        }
    }
}

/// The weather at one time: shares of the sky covered and of the hardest
/// rain, and the wind.
#[derive(Clone, Copy, Default)]
struct Hour {
    cloud: f32,
    rain: f32,
    wind: Wind,
}

/// The wind over the whole valley. What a gust makes of it at one place is
/// the renderer's to work out (`wind_at` in settlement.wgsl).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Wind {
    /// Where it goes, east and south, in metres a second.
    pub velocity: Vec2,
    /// The share of that by which gusts strengthen and lulls weaken it.
    pub gusts: f32,
}

impl Wind {
    /// Metres a second at 100 %.
    const FULL: f32 = 8.;
    /// Where it comes from when it starts out of still air, in degrees.
    const PREVAILING: f32 = 240.;

    fn blowing(share: f32, from: f32) -> Vec2 {
        let (x, z) = from.to_radians().sin_cos();
        Vec2::new(-x, z) * (share * Self::FULL)
    }

    fn share(self) -> f32 {
        self.velocity.length() / Self::FULL
    }

    fn from(self) -> f32 {
        if self.velocity == Vec2::ZERO {
            return Self::PREVAILING;
        }
        let from = (-self.velocity.x).atan2(self.velocity.y);
        from.to_degrees().rem_euclid(360.)
    }
}

impl Serialize for Course {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        out.serialize_str(self.name)
    }
}

impl<'de> Deserialize<'de> for Course {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        Self::find(&COURSES, &String::deserialize(input)?).map_err(D::Error::custom)
    }
}

impl Weather {
    /// Weather that follows a course, its showers at their hardest.
    #[cfg(feature = "viewer")]
    pub(crate) fn following(course: &str) -> Result<Self, String> {
        Ok(Self {
            seed: 0,
            wind_cm_s: [0; 2],
            rain_permille: 1000,
            course: Some(Course::find(&COURSES, course)?),
        })
    }

    fn at(self, time: f32) -> Hour {
        let height = f32::from(self.rain_permille) / 1000.;
        let steady = Vec2::from_array(self.wind_cm_s.map(|v| f32::from(v) / 100.));
        let mut hour = self.course.map_or(
            Hour {
                // It takes a covered sky to rain.
                cloud: (2. * height).min(1.),
                rain: 1.,
                wind: Wind {
                    velocity: Vec2::ZERO,
                    gusts: 0.4,
                },
            },
            |course| course.at(time),
        );
        hour.rain *= height;
        hour.wind.velocity += steady;
        hour
    }
}

fn upright(lean: &[i16; 2]) -> bool {
    *lean == [0; 2]
}

fn read_lean<'de, D: Deserializer<'de>>(input: D) -> Result<[i16; 2], D::Error> {
    let lean = <[i16; 2]>::deserialize(input)?;
    if lean.iter().any(|v| !(-2000..=2000).contains(v)) {
        return Err(D::Error::custom("lean components must be in -2000..=2000"));
    }
    Ok(lean)
}

fn read_soaked<'de, D: Deserializer<'de>>(input: D) -> Result<Option<u16>, D::Error> {
    let soaked = u16::deserialize(input)?;
    if soaked > 1000 {
        return Err(D::Error::custom("soaked must be in 0..=1000"));
    }
    Ok(Some(soaked))
}

fn present_weather<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Weather>, D::Error> {
    read_weather(input).map(Some)
}

// Derived struct decoding also accepts positional arrays. Both plan and
// setter require named inputs, without buffering away duplicate keys.
pub(crate) fn read_weather<'de, D: Deserializer<'de>>(input: D) -> Result<Weather, D::Error> {
    use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
    struct Preset;
    impl<'de> Visitor<'de> for Preset {
        type Value = Weather;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a weather object")
        }
        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Weather, A::Error> {
            Weather::deserialize(MapAccessDeserializer::new(map))
        }
    }
    input.deserialize_map(Preset)
}

fn read_wind<'de, D: Deserializer<'de>>(input: D) -> Result<[i16; 2], D::Error> {
    let wind = <[i16; 2]>::deserialize(input)?;
    if wind.iter().any(|v| !(-800..=800).contains(v)) {
        return Err(D::Error::custom(
            "wind_cm_s components must be in -800..=800",
        ));
    }
    Ok(wind)
}

fn read_rain<'de, D: Deserializer<'de>>(input: D) -> Result<u16, D::Error> {
    let rain = u16::deserialize(input)?;
    if rain > 1000 {
        return Err(D::Error::custom("rain_permille must be in 0..=1000"));
    }
    Ok(rain)
}

impl Canonical for Weather {
    fn feed(&self, out: &mut Section) {
        let Self {
            seed,
            wind_cm_s: [x, z],
            rain_permille,
            course,
        } = self;
        seed.feed(out);
        x.feed(out);
        z.feed(out);
        // An impossible height tags weather that follows a course, which goes
        // in whole: a name whose day was rewritten is other weather.
        (rain_permille + 2000 * u16::from(course.is_some())).feed(out);
        if let Some(Course { name, spells }) = course {
            name.feed(out);
            spells.len().feed(out);
            for s in *spells {
                [s.minute, s.cloud, s.rain, s.wind, s.wind_from, s.gusts].feed(out);
            }
        }
    }
}

const MINUTE: u64 = 60 * crate::TICK_HZ as u64;

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Progression {
    /// Civil seconds per simulated second (1 = real time).
    rate: NonZeroU16,
    /// Elapsed sixtieths of a civil second in this minute.
    #[serde(default, deserialize_with = "read_remainder")]
    #[schemars(range(min = 0, max = 3599))]
    remainder: u16,
    /// Stands still, and keeps its rate for when it runs again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    stopped: bool,
}

fn read_remainder<'de, D: Deserializer<'de>>(input: D) -> Result<u16, D::Error> {
    let n = u16::deserialize(input)?;
    if u64::from(n) >= MINUTE {
        return Err(D::Error::custom("remainder must be in 0..=3599"));
    }
    Ok(n)
}

impl Canonical for Environment {
    fn feed(&self, out: &mut Section) {
        let Self {
            minute,
            progression,
            weather: _, // Framed separately at the end of Section::plan_with_sites.
            held,
            soaked,
            lean,
        } = self;
        if let Some(soaked) = soaked {
            (u16::MAX - 3).feed(out);
            soaked.feed(out);
        }
        if !upright(lean) {
            (u16::MAX - 20).feed(out);
            lean.feed(out);
        }
        // Quantities newer than the first saves are fed only when held.
        let (first, newer) = held.0.split_at(6);
        for (i, value) in (0_u16..).zip(newer) {
            if let Some(value) = value {
                (u16::MAX - 4 - i).feed(out);
                value.feed(out);
            }
        }
        if first.iter().any(Option::is_some) {
            // Another impossible minute, then each quantity or a gap.
            (u16::MAX - 1).feed(out);
            for value in first {
                value.unwrap_or(u16::MAX).feed(out);
            }
        }
        if let Some(Progression {
            rate,
            remainder,
            stopped,
        }) = progression
        {
            // An impossible minute tags the extension. Fixed plans still
            // feed just the original two bytes, including at midnight.
            (u16::MAX - 2 * u16::from(*stopped)).feed(out);
            rate.get().feed(out);
            remainder.feed(out);
        }
        minute.feed(out);
    }
}

// Metres a second.
const RAIN_FALL: f32 = 16.;

/// How the ground lies after some weather: how wet it is in the open, in
/// thousandths, and how the rain that last fell on it leaned.
#[derive(Clone, Copy, Default, PartialEq)]
struct Ground {
    wet: u16,
    lean: [i16; 2],
}

/// How the lamps burn now: each through its own hours, or all at one level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lamps {
    time: f32,
    held: Option<f32>,
}

impl Lamps {
    /// Minutes over which a town lights up, one lamp after another, and
    /// those a single lamp takes to reach full strength.
    const SPREAD: f32 = 40.;
    const KINDLE: f32 = 4.;

    /// Strength of a lamp lit from one civil minute until another, where 1
    /// is full. Its `lead` in 0..1 places it among those of the same hours.
    pub fn level(self, [from, until]: [u16; 2], lead: f32) -> f32 {
        self.held.unwrap_or_else(|| self.burns([from, until], lead))
    }

    /// The same by its hours alone, however bright the lamps are held.
    pub fn burns(self, [from, until]: [u16; 2], lead: f32) -> f32 {
        let day = |minutes: f32| minutes.rem_euclid(1440.);
        let since = day(self.time - f32::from(from) - lead * Self::SPREAD);
        let left = day(f32::from(until) - f32::from(from)) - since;
        (since.min(left) / Self::KINDLE).clamp(0., 1.)
    }
}

/// Derived inputs for one instant, independent of any camera or renderer.
#[derive(Clone, Copy)]
pub(crate) struct Snapshot {
    pub light: Light,
    /// Linear scale of the whole picture.
    pub exposure: f32,
    pub air: Air,
    pub lamps: Lamps,
    pub sky: Sky,
    pub wind: Wind,
}

/// What of an instant lengthens or shortens sight. The air's own numbers are
/// the renderer's, so what is lost in mist on the picture is lost here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Seeing {
    /// Of the sky and the sun or moon together, on open ground.
    pub light: f64,
    /// Extinction per metre, and that of the mist at the lowest ground.
    haze: f64,
    mist: f64,
    /// The level the mist lies on.
    pub lowest: f64,
    pub lamps: Lamps,
}

impl Seeing {
    /// Optical depth of the air between two points.
    pub fn depth(&self, a: glam::DVec3, b: glam::DVec3) -> f64 {
        // Mist thins evenly to nothing at twice its scale height, which holds
        // as much as the renderer's exponential and needs no `exp`.
        let end = 2. * f64::from(Air::VALLEY.mist_height);
        let under = |y: f64| {
            let h = (y - self.lowest).min(end);
            h - h.max(0.) * h.max(0.) / (2. * end)
        };
        let share = if (b.y - a.y).abs() < 1e-3 {
            (1. - (a.y - self.lowest).max(0.) / end).max(0.)
        } else {
            (under(b.y) - under(a.y)) / (b.y - a.y)
        };
        a.distance(b) * (self.haze + self.mist * share)
    }
}

/// What the weather does now, each from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Sky {
    /// How hard it rains.
    pub rain: f32,
    /// How wet the ground is that the rain reaches.
    pub wet: f32,
    /// How the rain leans that falls, or that wet the ground last: metres
    /// east and south per metre of fall.
    pub lean: Vec2,
}

/// Instantaneous exposure at a point, not accumulated surface water.
#[derive(Debug, Serialize)]
pub struct RainSample {
    pub at: [f64; 3],
    pub raining: bool,
    pub cover: Option<crate::Hit>,
    pub wet: bool,
}

impl crate::World {
    /// Whether the rain falling now reaches a point.
    pub fn rain_sample(&self, at: [f64; 3]) -> Result<RainSample, String> {
        let now = self.environment.sample();
        let raining = now.sky.rain > 0.;
        let drift = (now.wind.velocity / RAIN_FALL).as_dvec2();
        let cover = self.shelter(at, drift.into())?;
        Ok(RainSample {
            at,
            raining,
            wet: raining && cover.is_none(),
            cover,
        })
    }
}

impl Environment {
    pub const FIRST: u16 = 0;
    pub const NOON: u16 = 720;
    pub const LAST: u16 = 1439;
    /// A day of this many minutes at normal speed, unless a player picks
    /// another.
    pub(crate) const DAY_LENGTH: u16 = 24;
    /// Shortest and longest day, in minutes at normal speed.
    const DAY_LENGTHS: [u16; 2] = [4, 240];

    /// The hours worth going straight to.
    const HOURS: [(&str, u16); 6] = [
        ("Dawn", 400),
        ("Morning", 540),
        ("Noon", Self::NOON),
        ("Afternoon", 930),
        ("Dusk", 1050),
        ("Night", 1320),
    ];

    pub fn new(minute: u16) -> Result<Self, &'static str> {
        let mut environment = Self::default();
        environment.set_minute(minute)?;
        Ok(environment)
    }

    pub(crate) fn set_minute(&mut self, minute: u16) -> Result<(), &'static str> {
        self.minute = checked_minute(minute)?;
        if let Some(p) = &mut self.progression {
            p.remainder = 0;
        }
        self.lay(None);
        Ok(())
    }

    /// Turn the weather on, off or to another kind.
    pub(crate) fn set_weather(&mut self, weather: Option<Weather>) {
        self.change_weather(|e| e.weather = weather);
    }

    /// Under a running clock the ground keeps what it has and goes on from
    /// there, tracked only while that is not what the new weather leaves. A
    /// standing clock has no later, so the ground is that at once.
    fn change_weather(&mut self, change: impl FnOnce(&mut Self)) {
        let ground = self.ground();
        change(self);
        self.lay(None);
        if self.progresses() && self.ground() != ground {
            self.lay(Some(ground));
        }
    }

    /// Track the ground from here, or leave it to its weather.
    fn lay(&mut self, ground: Option<Ground>) {
        self.soaked = ground.map(|g| g.wet);
        self.lean = ground.unwrap_or_default().lean;
    }

    /// The open ground at this whole minute.
    fn ground(self) -> Ground {
        if let Some(wet) = self.soaked {
            let lean = self.lean;
            return Ground { wet, lean };
        }
        if self.weather.is_none() && self.held.0[Quantity::Rain as usize].is_none() {
            return Ground::default();
        }
        let day = (0..1440).map(|m| (self.minute + m) % 1440);
        day.fold(Ground::default(), |ground, minute| {
            self.soak(ground, minute)
        })
    }

    /// The ground a minute later. A downpour soaks it in twenty minutes; it
    /// dries in four hours of sun, or twice that without.
    fn soak(self, ground: Ground, minute: u16) -> Ground {
        let hour = self.weather_at(f32::from(minute));
        if hour.rain > 0. {
            return Ground {
                wet: (ground.wet + (hour.rain * 50.).ceil() as u16).min(1000),
                lean: Self::lean(hour.wind),
            };
        }
        let sunny = (420..1080).contains(&minute) && hour.cloud < 0.5;
        match ground.wet.saturating_sub(if sunny { 4 } else { 2 }) {
            0 => Ground::default(),
            wet => Ground { wet, ..ground },
        }
    }

    /// How rain leans in a wind, in steps too small to see: what stands dry
    /// behind things is drawn anew for each.
    fn lean(wind: Wind) -> [i16; 2] {
        let steps = wind.velocity / RAIN_FALL * 50.;
        steps.to_array().map(|v| v.round() as i16 * 20)
    }

    /// The weather, with what is held.
    fn weather_at(self, time: f32) -> Hour {
        let mut hour = self.weather.map_or(Hour::default(), |w| w.at(time));
        let held = |q: Quantity| self.held.0[q as usize].map(f32::from);
        let share = |q| held(q).map(|v| v / 100.);
        hour.cloud = share(Quantity::Cloud).unwrap_or(hour.cloud);
        hour.rain = share(Quantity::Rain).unwrap_or(hour.rain);
        let wind = &mut hour.wind;
        wind.gusts = share(Quantity::Gusts).unwrap_or(wind.gusts);
        let [strength, from] = [share(Quantity::Wind), held(Quantity::WindFrom)];
        if strength.or(from).is_some() {
            wind.velocity = Wind::blowing(
                strength.unwrap_or_else(|| wind.share()),
                from.unwrap_or_else(|| wind.from()),
            );
        }
        hour
    }

    /// Whole minutes a day may last, so the clock runs a whole number of
    /// civil seconds each second and never drifts.
    fn even_day(minutes: u16) -> bool {
        let [shortest, longest] = Self::DAY_LENGTHS;
        (shortest..=longest).contains(&minutes) && 1440 % minutes == 0
    }

    /// The lengths a player can pick, in words.
    fn day_lengths() -> String {
        let [shortest, longest] = Self::DAY_LENGTHS;
        format!("a day lasts {shortest} to {longest} minutes that divide 1440 evenly")
    }

    /// The day length nearest to `minutes` that the clock can keep.
    pub(crate) fn nearest_day(minutes: u16) -> u16 {
        let lengths = (0..=Self::DAY_LENGTHS[1]).filter(|&m| Self::even_day(m));
        lengths.min_by_key(|m| m.abs_diff(minutes)).expect("24")
    }

    /// Minutes a day lasts at normal speed, now or once the clock runs again.
    /// A saved rate need not fit whole minutes, so this rounds.
    fn day_length(self) -> u16 {
        let length = |p: Progression| (1440 + p.rate.get() / 2) / p.rate;
        self.progression.map_or(Self::DAY_LENGTH, length)
    }

    pub(crate) fn set_day_length(&mut self, minutes: Option<u16>) -> Result<(), String> {
        let Some(m) = minutes else {
            if let Some(p) = &mut self.progression {
                p.stopped = true;
            }
            return Ok(());
        };
        // Running on keeps the exact rate, which a saved plan may have
        // outside the lengths a player can pick.
        let length = self.day_length();
        if let Some(p) = self.progression.as_mut().filter(|_| m == length) {
            p.stopped = false;
            return Ok(());
        }
        if !Self::even_day(m) {
            return Err(format!(
                "{}; the nearest to {m} is {}",
                Self::day_lengths(),
                Self::nearest_day(m)
            ));
        }
        self.progression = Some(Progression {
            rate: NonZeroU16::new(1440 / m).expect("at least 6"),
            remainder: self.progression.map_or(0, |p| p.remainder),
            stopped: false,
        });
        Ok(())
    }

    /// Hold one quantity at a value, or let it follow the clock again.
    pub(crate) fn hold(&mut self, quantity: Quantity, value: Option<u16>) -> Result<(), String> {
        let mut held = self.held;
        held.set(quantity, value)?;
        let wets = [
            Quantity::Cloud,
            Quantity::Rain,
            Quantity::Wind,
            Quantity::WindFrom,
        ];
        if wets.contains(&quantity) {
            self.change_weather(|e| e.held = held);
        } else {
            self.held = held;
        }
        Ok(())
    }

    /// Everything a player can adjust, with its value now.
    pub(crate) fn dials(self) -> impl Iterator<Item = Dial> {
        let clock = [
            Dial {
                key: Key::Time,
                name: "Time",
                hint: "Drag to any time of day",
                unit: "",
                range: [Self::FIRST, Self::LAST],
                value: self.minute,
                held: !self.progresses(),
                hold: None,
                marks: &Self::HOURS,
            },
            Dial {
                key: Key::DayLength,
                name: "Day length",
                hint: "Minutes from one noon to the next, at normal speed",
                unit: "min",
                range: Self::DAY_LENGTHS,
                value: self.day_length(),
                held: !self.progresses(),
                hold: Some("Stop"),
                marks: &[],
            },
        ];
        let clock_values = self.follow();
        let rows = QUANTITIES.iter().zip(self.held.0).zip(clock_values);
        clock
            .into_iter()
            .chain(rows.map(|((row, held), follows)| Dial {
                key: Key::Quantity(row.quantity),
                name: row.name,
                hint: row.hint,
                unit: row.unit,
                range: row.range,
                value: held.unwrap_or(follows),
                held: held.is_some(),
                hold: Some("Hold"),
                marks: &[],
            }))
    }

    /// What no longer follows a running clock, in a few words. The clock also
    /// stands where nothing `advances` it.
    #[cfg(feature = "viewer")]
    pub(crate) fn aside(self, advances: bool) -> Option<String> {
        let held: Vec<_> = QUANTITIES
            .iter()
            .zip(self.held.0)
            .filter_map(|(row, held)| held.map(|_| row.name))
            .collect();
        let held = match held[..] {
            [] => None,
            [one] => Some(format!("{one} held")),
            _ => Some(format!("{} held", held.len())),
        };
        let stopped = (!(advances && self.progresses())).then(|| "Clock stopped".to_owned());
        match (stopped, held) {
            (Some(stopped), Some(held)) => Some(format!("{stopped} · {held}")),
            (stopped, held) => stopped.or(held),
        }
    }

    /// The state for a reply: the clock, and each quantity's value now.
    #[cfg(feature = "viewer")]
    pub(crate) fn report(self) -> Report {
        let quantities = self.dials().filter_map(|dial| match dial.key {
            Key::Quantity(q) => Some((
                q,
                Now {
                    value: dial.value,
                    held: dial.held,
                },
            )),
            _ => None,
        });
        Report {
            minute: self.minute,
            day_length: self.progresses().then(|| self.day_length()),
            quantities: quantities.collect(),
        }
    }

    pub(crate) fn advance(&mut self, accepted: u32) {
        let Some(p) = self.progression.as_mut().filter(|p| !p.stopped) else {
            return;
        };
        let phase = u64::from(p.remainder) + u64::from(accepted) * u64::from(p.rate.get());
        p.remainder = (phase % MINUTE) as u16;
        let passed = phase / MINUTE;
        // Ground whose wetness is still its weather's own stays that.
        if self.soaked.is_some() {
            let mut ground = self.ground();
            // A day of weather leaves the same ground whatever it was before.
            let steps = passed.min(1440 + passed % 1440);
            for m in passed - steps..passed {
                ground = self.soak(ground, ((u64::from(self.minute) + m) % 1440) as u16);
            }
            self.lay(Some(ground));
        }
        self.minute = ((u64::from(self.minute) + passed) % 1440) as u16;
    }

    /// Civil seconds that a second of play lasts, or would if the clock ran.
    pub(crate) fn rate(self) -> u64 {
        let whole = 1440 / Self::DAY_LENGTH;
        self.progression.map_or(whole, |p| p.rate.get()).into()
    }

    pub(crate) fn progresses(self) -> bool {
        self.progression.is_some_and(|p| !p.stopped)
    }

    pub fn minute(self) -> u16 {
        self.minute
    }

    pub(crate) fn has_progression(self) -> bool {
        self.progression.is_some()
    }

    pub(crate) fn sample(self) -> Snapshot {
        let clock = self.scheduled_light();
        let Hour { rain, wind, .. } = self.weather_at(self.time());
        let ground = self.ground();
        let lean = if rain > 0. {
            Self::lean(wind)
        } else {
            ground.lean
        };
        // Each held quantity replaces its own part. What the others follow
        // is the clock's light, never the light that is left.
        let share = |q: Quantity| self.held.0[q as usize].map(|v| f32::from(v) / 100.);
        let mut light = clock;
        if let Some(sun) = share(Quantity::Sun) {
            light.direct *= luminance(Light::NOON.direct) * sun / luminance(clock.direct);
        }
        if let Some(sky) = share(Quantity::Sky) {
            light.ambient *= luminance(Light::NOON.ambient) * sky / luminance(clock.ambient);
        }
        Snapshot {
            light,
            exposure: share(Quantity::Exposure).unwrap_or_else(|| clock.exposure()),
            air: Air {
                haze: Air::VALLEY.haze * share(Quantity::Haze).unwrap_or(Air::veil(rain)),
                mist: Air::VALLEY.mist * share(Quantity::Mist).unwrap_or_else(|| clock.mist()),
                ..Air::VALLEY
            },
            lamps: Lamps {
                time: self.time(),
                held: share(Quantity::Lamps),
            },
            sky: Sky {
                rain,
                wet: share(Quantity::Wet).unwrap_or_else(|| self.wetness(ground)),
                lean: Vec2::from_array(lean.map(|v| f32::from(v) / 1000.)),
            },
            wind,
        }
    }

    /// What sight takes from this instant, in whole hundredths as the dials
    /// show them. `lowest` is the level its mist lies on.
    pub(crate) fn seeing(self, lowest: f64) -> Seeing {
        let now = self.sample();
        let share = |of: f32, full: f32| f64::from((of / full * 100.).round()) / 100.;
        let light = luminance(now.light.ambient) + luminance(now.light.direct);
        Seeing {
            light: share(light, 1.),
            haze: share(now.air.haze, Air::VALLEY.haze) * f64::from(Air::VALLEY.haze),
            mist: share(now.air.mist, Air::VALLEY.mist) * f64::from(Air::VALLEY.mist),
            lowest,
            lamps: now.lamps,
        }
    }

    /// The river's loudness as a share of what its water makes.
    #[cfg(feature = "viewer")]
    pub(crate) fn river(self) -> f32 {
        self.held.0[Quantity::River as usize].map_or(1., |v| f32::from(v) / 100.)
    }

    /// What each quantity stands at by the clock alone, in table order.
    fn follow(self) -> [u16; QUANTITIES.len()] {
        let light = self.scheduled_light();
        let Hour { cloud, rain, wind } = self.weather_at(self.time());
        QUANTITIES.map(|row| {
            let share = match row.quantity {
                Quantity::Sun => luminance(light.direct) / luminance(Light::NOON.direct),
                Quantity::Sky => luminance(light.ambient) / luminance(Light::NOON.ambient),
                // How many kinds of light burn, as each keeps its hours.
                Quantity::Lamps => {
                    let now = Lamps {
                        time: self.time(),
                        held: None,
                    };
                    let kinds = || crate::kit::parts::parts().kinds_of_light();
                    let burn: f32 = kinds().map(|l| now.level(l.hours, 0.5)).sum();
                    burn / kinds().count().max(1) as f32
                }
                Quantity::Exposure => light.exposure(),
                Quantity::Mist => light.mist(),
                Quantity::Haze => Air::veil(rain),
                Quantity::Cloud => cloud,
                Quantity::Rain => rain,
                Quantity::Wet => self.wetness(self.ground()),
                Quantity::Wind => wind.share(),
                Quantity::WindFrom => wind.from().round() % 360. / 100.,
                Quantity::Gusts => wind.gusts,
                Quantity::River => 1.,
            };
            (share * 100.).round() as u16
        })
    }

    /// How wet open ground is, with the part of the running minute.
    fn wetness(self, ground: Ground) -> f32 {
        let next = f32::from(self.soak(ground, self.minute).wet);
        let now = f32::from(ground.wet);
        (now + (next - now) * self.time().fract()) / 1000.
    }

    /// The clock in minutes, with the part of the running minute.
    fn time(self) -> f32 {
        let part = self.progression.map_or(0, |p| p.remainder);
        f32::from(self.minute) + f32::from(part) / MINUTE as f32
    }

    #[cfg(test)]
    pub(crate) fn light(self) -> Light {
        self.sample().light
    }

    /// The clock's light through the clouds. They take most of the direct
    /// light, and the shadows with it, and leave a dimmer, greyer sky.
    fn scheduled_light(self) -> Light {
        let Hour { cloud, .. } = self.weather_at(self.time());
        let clear = self.clear_light();
        let grey = Vec3::splat(luminance(clear.ambient));
        Light {
            direct: clear.direct * (1. - 0.85 * cloud),
            ambient: clear.ambient.lerp(grey, 0.5 * cloud) * (1. - 0.1 * cloud),
            ..clear
        }
    }

    /// The light by the clock alone, one continuous day. Between 10:00 and
    /// 14:00 it runs through the authored keys. Outside them `FADE` dims it
    /// into the night and back, while its source goes on round the land at a
    /// steady pace: the sun until it is low, then the moon from there.
    fn clear_light(self) -> Light {
        const DAY: f32 = 1440.;
        let time = self.time();
        let from_noon = (time - f32::from(Self::NOON)).abs();
        let half = if time < f32::from(Self::NOON) {
            Light::MORNING
        } else {
            Light::AFTERNOON
        };
        if from_noon <= Light::ARC {
            return Light::NOON.mix(half, from_noon / Light::ARC);
        }
        let heading = |light: Light| light.direction.x.atan2(light.direction.z);
        let [start, end] = [heading(Light::AFTERNOON), heading(Light::MORNING)];
        let since = (time - f32::from(Self::NOON) - Light::ARC).rem_euclid(DAY);
        let turned = since / (DAY - 2. * Light::ARC);
        let bearing = start + (end - TAU - start) * turned;
        let edge = Fade {
            from_noon: Light::ARC,
            direct: half.direct,
            ambient: half.ambient,
            elevation: half.direction.normalize().y.asin().to_degrees(),
        };
        let next = FADE.iter().position(|key| from_noon <= key.from_noon);
        let next = next.expect("the last key is midnight");
        let (a, b) = (next.checked_sub(1).map_or(&edge, |i| &FADE[i]), &FADE[next]);
        let t = (from_noon - a.from_noon) / (b.from_noon - a.from_noon);
        let elevation = a.elevation + (b.elevation - a.elevation) * t;
        let (x, z) = bearing.sin_cos();
        Light {
            direction: Vec3::Y + Vec3::new(x, 0., z) / elevation.to_radians().tan(),
            direct: a.direct.lerp(b.direct, t),
            ambient: a.ambient.lerp(b.ambient, t),
        }
    }

    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            minute: Self::NOON,
            progression: None,
            weather: None,
            held: Held::default(),
            soaked: None,
            lean: [0; 2],
        }
    }
}

/// The direction points towards the source. Keep its original scale: both
/// projections and the shader normalize independently, just as at noon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Light {
    pub direction: Vec3,
    pub direct: Vec3,
    pub ambient: Vec3,
}

impl Default for Light {
    fn default() -> Self {
        Self::NOON
    }
}

/// The light some minutes before and after noon.
struct Fade {
    from_noon: f32,
    direct: Vec3,
    ambient: Vec3,
    /// Of the source over the horizon, in degrees. Kept at 15 or more, so
    /// no shadow reaches further than the land loaded around the picture.
    elevation: f32,
}

const fn fade(from_noon: f32, direct: [f32; 3], ambient: [f32; 3], elevation: f32) -> Fade {
    Fade {
        from_noon,
        direct: Vec3::from_array(direct),
        ambient: Vec3::from_array(ambient),
        elevation,
    }
}

/// From mid-afternoon to midnight, and backwards to mid-morning. Open level
/// ground gets darker from every key to the next. The sky takes over from a
/// low sun; the sun hands over to the moon at its lowest and dimmest.
const FADE: [Fade; 7] = [
    fade(240., [0.80, 0.58, 0.32], [0.35, 0.38, 0.47], 28.),
    fade(300., [0.66, 0.46, 0.27], [0.28, 0.30, 0.41], 19.),
    fade(345., [0.52, 0.22, 0.07], [0.22, 0.22, 0.31], 15.),
    fade(390., [0.26, 0.155, 0.12], [0.16, 0.17, 0.26], 15.),
    fade(435., [0.125, 0.15, 0.20], [0.135, 0.15, 0.22], 20.),
    fade(540., [0.14, 0.165, 0.21], [0.078, 0.092, 0.13], 36.),
    fade(720., [0.135, 0.16, 0.205], [0.052, 0.062, 0.092], 50.),
];

// Provisional linear colours. Not an astronomical model.
impl Light {
    /// Minutes either side of noon between the authored keys.
    const ARC: f32 = 120.;
    const MORNING: Self = Self {
        direction: Vec3::new(-0.56, 1., 0.96),
        direct: Vec3::new(0.86, 0.73, 0.53),
        ambient: Vec3::new(0.40, 0.46, 0.58),
    };
    pub const NOON: Self = Self {
        direction: Vec3::new(-0.65, 1., 0.42),
        direct: Vec3::new(0.93, 0.79, 0.54),
        ambient: Vec3::new(0.44, 0.49, 0.60),
    };
    const AFTERNOON: Self = Self {
        direction: Vec3::new(-1.10, 1., 0.16),
        direct: Vec3::new(0.88, 0.72, 0.48),
        ambient: Vec3::new(0.41, 0.46, 0.56),
    };

    fn mix(self, other: Self, t: f32) -> Self {
        Self {
            direction: self.direction.lerp(other.direction, t),
            direct: self.direct.lerp(other.direct, t),
            ambient: self.ambient.lerp(other.ambient, t),
        }
    }

    /// Linear scale applied to every lit pixel before the tone map. The eye
    /// adapts toward an authored key illuminance (luminance on open level
    /// ground): light at or above the key keeps the painted palette as
    /// authored, and dimmer light is partly lifted, so dusk and moonlight
    /// keep readable mid-tones without matching noon.
    pub(crate) fn exposure(self) -> f32 {
        // Just below the morning and afternoon keys.
        const KEY: f32 = 0.9;
        // Fraction of the illuminance ratio the eye makes up, in log terms.
        const ADAPTATION: f32 = 0.4;
        // Moonlight stays visibly night.
        const MAX_EXPOSURE: f32 = 1.35;
        let illuminance = luminance(self.ambient) + self.heating();
        (KEY / illuminance).powf(ADAPTATION).clamp(1., MAX_EXPOSURE)
    }

    /// Luminance the direct key delivers to open level ground.
    fn heating(self) -> f32 {
        luminance(self.direct) * self.direction.normalize_or_zero().y.max(0.)
    }

    /// The share of the authored mist that stands in this light. Mist forms
    /// as the direct light stops warming the ground and burns off as it
    /// climbs: none from mid-morning to mid-afternoon, all of it at dusk.
    pub(crate) fn mist(self) -> f32 {
        // Full moonlight delivers about 0.15.
        let t = ((self.heating() - 0.16) / (0.4 - 0.16)).clamp(0., 1.);
        1. - t * t * (3. - 2. * t)
    }

    /// Linear radiance the air scatters toward a viewer looking along
    /// `forward`: part of the sky and the direct key, and more of the key
    /// when the view runs toward a low source. Fully hazed surfaces, land
    /// and water alike, take this colour.
    pub(crate) fn scatter(self, forward: Vec3) -> Vec3 {
        // Fraction of the incoming light the air sends on.
        const ALBEDO: f32 = 0.6;
        // Extra share of the key toward a source on the horizon.
        const FORWARD: f32 = 0.5;
        let source = self.direction.normalize_or_zero();
        let flat = |v: Vec3| Vec3::new(v.x, 0., v.z).normalize_or_zero();
        let toward = flat(forward).dot(flat(source)).max(0.).powi(4);
        let elevation = source.y.max(0.);
        ALBEDO * (self.ambient + self.direct * (elevation + FORWARD * toward * (1. - elevation)))
    }
}

fn luminance(rgb: Vec3) -> f32 {
    rgb.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// Authored air for every scene: haze over view depth and a mist layer
/// pooled at the scene's lowest ground. Colours come from the light keys.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Air {
    /// Extinction per metre of view depth behind the camera target.
    pub haze: f32,
    /// Extinction per metre at the lowest ground, with all the mist standing.
    pub mist: f32,
    /// Height in metres over which the mist thins by a factor of e.
    pub mist_height: f32,
}

impl Air {
    pub(crate) const VALLEY: Self = Self {
        haze: 0.002,
        // Keeps moonlit grass 20 luma levels above moon shadow.
        mist: 0.025,
        mist_height: 2.5,
    };

    /// How much thicker rain makes the haze.
    fn veil(rain: f32) -> f32 {
        1. + 2.5 * rain
    }
}

#[test]
fn daylight_mist_burns_off_by_mid_morning_and_returns_at_dusk() {
    let mist = |minute| Environment::new(minute).unwrap().light().mist();
    assert_eq!(mist(420), 1.);
    for minute in 600..=840 {
        assert_eq!(mist(minute), 0., "{minute}");
    }
    assert_eq!(mist(1080), 1.);
    assert_eq!(mist(0), 1.);
}

#[test]
fn daylight_snapshot_matches_authored_keys_and_midpoint() {
    let morning = Light {
        direction: Vec3::new(-0.56, 1., 0.96),
        direct: Vec3::new(0.86, 0.73, 0.53),
        ambient: Vec3::new(0.40, 0.46, 0.58),
    };
    let noon = Light {
        direction: Vec3::new(-0.65, 1., 0.42),
        direct: Vec3::new(0.93, 0.79, 0.54),
        ambient: Vec3::new(0.44, 0.49, 0.60),
    };
    let afternoon = Light {
        direction: Vec3::new(-1.10, 1., 0.16),
        direct: Vec3::new(0.88, 0.72, 0.48),
        ambient: Vec3::new(0.41, 0.46, 0.56),
    };
    // Pin the original 11:00 rounding, independently of the mix operation.
    let bits = |v: [u32; 3]| Vec3::from_array(v.map(f32::from_bits));
    let eleven = Light {
        direction: bits([0xbf1a_e148, 0x3f80_0000, 0x3f30_a3d7]),
        direct: bits([0x3f65_1eb8, 0x3f42_8f5c, 0x3f08_f5c2]),
        ambient: bits([0x3ed7_0a3e, 0x3ef3_3334, 0x3f17_0a3e]),
    };
    for (minute, expected) in [(600, morning), (660, eleven), (720, noon), (840, afternoon)] {
        assert_eq!(Environment::new(minute).unwrap().sample().light, expected);
    }
}

#[test]
fn daylight_stays_inside_the_measured_arc() {
    assert_eq!(Environment::default().light(), Light::NOON);
    assert_eq!(Environment::new(600).unwrap().light(), Light::MORNING);
    assert_eq!(Environment::new(840).unwrap().light(), Light::AFTERNOON);
    for minute in 600..=840 {
        let light = Environment::new(minute).unwrap().light();
        let endpoint = if minute < 720 {
            Light::MORNING
        } else {
            Light::AFTERNOON
        };
        let t = f32::from(minute.abs_diff(720)) / 120.;
        let noon = Light::NOON;
        assert_eq!(light.direction, noon.direction.lerp(endpoint.direction, t));
        assert_eq!(light.direct, noon.direct.lerp(endpoint.direct, t));
        assert_eq!(light.ambient, noon.ambient.lerp(endpoint.ambient, t));
        let elevation = light.direction.normalize().y.asin().to_degrees();
        assert!(
            (41.97..=52.27).contains(&elevation),
            "{minute}: {elevation}"
        );
    }
}

#[test]
fn the_light_falls_into_the_night_and_turns_one_way_round() {
    let at = |m: u16| Environment::new(m).unwrap().sample();
    let ground = |m| at(m).exposure * (luminance(at(m).light.ambient) + at(m).light.heating());
    let mut turned = 0.;
    for m in 0..1440 {
        let next = (m + 1) % 1440;
        let (a, b) = (at(m).light, at(next).light);
        let heading = |l: Light| l.direction.x.atan2(l.direction.z);
        let turn = (heading(a) - heading(b)).rem_euclid(TAU).to_degrees();
        assert!((0.05..0.5).contains(&turn), "{m}: {turn}");
        turned += turn;
        assert!(luminance(a.direct) > 0.05, "{m}");
        assert!(b.direct.abs_diff_eq(a.direct, 0.007), "{m}");
        let lowest = 14.99f32.to_radians().sin();
        assert!(a.direction.normalize().y >= lowest, "{m}");
        // The authored arc about noon is not strictly ordered.
        if m.abs_diff(720) > 120 && next.abs_diff(720) > 120 {
            let darker = ground(m) - ground(next);
            assert!(if m < 720 { darker <= 0. } else { darker >= 0. }, "{m}");
        }
    }
    assert!((turned - 360.).abs() < 0.1, "{turned}");
    let dusk = at(1050).light.direct;
    assert!(dusk.x > 2. * dusk.z);
}

const RANGE_ERROR: &str = "the time is a whole minute of the day, from 0 to 1439 (00:00 to 23:59)";

fn checked_minute(minute: u16) -> Result<u16, &'static str> {
    (Environment::FIRST..=Environment::LAST)
        .contains(&minute)
        .then_some(minute)
        .ok_or(RANGE_ERROR)
}

pub(crate) fn read_minute<'de, D: Deserializer<'de>>(input: D) -> Result<u16, D::Error> {
    let minute = u16::deserialize(input).map_err(|_| D::Error::custom(RANGE_ERROR))?;
    checked_minute(minute).map_err(D::Error::custom)
}

/// A length for `set_day_length`, or null.
pub(crate) fn read_day<'de, D: Deserializer<'de>>(input: D) -> Result<Option<u16>, D::Error> {
    let words = "a day length is a whole number of minutes, or null to stop the clock";
    Option::deserialize(input).map_err(|_| D::Error::custom(words))
}

/// A value for `hold`, or null.
pub(crate) fn read_share<'de, D: Deserializer<'de>>(input: D) -> Result<Option<u16>, D::Error> {
    let words = "a held value is a whole number, or null to follow the clock";
    Option::deserialize(input).map_err(|_| D::Error::custom(words))
}

#[test]
fn a_held_quantity_stays_while_the_clock_moves_the_others() {
    let mut e = Environment::new(1020).unwrap();
    e.set_day_length(Some(24)).unwrap();
    e.hold(Quantity::Mist, Some(30)).unwrap();
    e.hold(Quantity::Sun, Some(0)).unwrap();
    let clock = Environment::new(1020).unwrap().sample();
    let now = e.sample();
    assert_eq!(now.light.direct, Vec3::ZERO);
    assert_eq!(now.light.ambient, clock.light.ambient);
    assert_eq!(now.exposure, clock.exposure);
    assert_eq!(now.air.mist, Air::VALLEY.mist * 0.3);
    // Half a day of 24 minutes at normal speed, and it is dawn.
    e.advance(12 * MINUTE as u32);
    assert_eq!(e.minute(), 300);
    assert_ne!(e.sample().light.ambient, clock.light.ambient);
    assert_eq!(e.sample().air.mist, now.air.mist);
    let saved = serde_json::to_string(&e).unwrap();
    assert_eq!(serde_json::from_str::<Environment>(&saved).unwrap(), e);
    for q in [Quantity::Mist, Quantity::Sun] {
        assert!(e.hold(q, Some(1000)).is_err());
        e.hold(q, None).unwrap();
    }
    let follows = Environment::new(300).unwrap().sample();
    assert_eq!(e.sample().light, follows.light);
    assert!(e.set_day_length(Some(7)).is_err());
    // A stopped clock keeps its length and its place.
    e.set_day_length(Some(96)).unwrap();
    e.set_day_length(None).unwrap();
    e.advance(MINUTE as u32);
    assert_eq!(
        (e.minute(), e.progresses(), e.day_length()),
        (300, false, 96)
    );
    // A saved real-time day is longer than a player can pick, and still
    // runs again as it was. A plan with only a minute stands at it.
    let old = r#"{"minute":600,"progression":{"rate":1}}"#;
    let mut e: Environment = serde_json::from_str(old).unwrap();
    let real_time = e;
    for _ in 0..2 {
        let switched = e.dials().find(|d| d.key == Key::DayLength).unwrap();
        e.set_day_length(switched.switched()).unwrap();
    }
    assert_eq!(e, real_time);
    let e: Environment = serde_json::from_str(r#"{"minute":600}"#).unwrap();
    assert_eq!((e.minute(), e.progresses()), (600, false));
}

#[test]
fn the_light_moves_evenly_between_whole_minutes() {
    let mut e = Environment::new(0).unwrap();
    e.set_day_length(Some(24)).unwrap();
    e.hold(Quantity::Sun, Some(50)).unwrap();
    let at = |e: Environment| {
        let light = e.scheduled_light();
        [light.direct, light.ambient, e.sample().light.direct]
    };
    let mut last = at(e);
    for _ in 0..1440 * 4 {
        e.advance(15);
        let now = at(e);
        for (a, b) in last.iter().zip(now) {
            assert!(a.distance(b) < 0.006, "{}: {a} {b}", e.time());
        }
        last = now;
    }
    assert_eq!(e.minute(), 0);
}

#[test]
fn rain_soaks_the_ground_and_it_dries_however_the_clock_gets_there() {
    let sky = |e: Environment| e.sample().sky;
    let mut e = Environment::new(720).unwrap();
    assert_eq!(sky(e), Sky::default());
    let course = |json: &str| {
        let courses = Box::leak(Box::new(courses(json).unwrap()));
        let name = courses.keys().next().unwrap().clone();
        Some(Course::find(courses, &name).unwrap())
    };
    let day = |course| Weather {
        seed: 0,
        wind_cm_s: [0; 2],
        rain_permille: 1000,
        course,
    };
    // The day is the course's to say: a clear one has no spells at all.
    let spell = |minute, rain| format!(r#"{{"minute":{minute},"cloud":80,"rain":{rain}}}"#);
    let dawn = [spell(300, 0), spell(360, 50), spell(420, 0)].join(",");
    for (json, rain) in [
        (format!(r#"{{"dawn":[{dawn}]}}"#), 0.5),
        (r#"{"clear":[]}"#.into(), 0.),
    ] {
        e.set_weather(Some(day(course(&json))));
        e.set_minute(360).unwrap();
        assert_eq!(sky(e).rain, rain, "{json}");
        e.set_minute(990).unwrap();
        assert_eq!(sky(e).rain, 0., "{json}");
    }
    // A save names its course, and one that is not there is refused.
    let shower = Weather::following("afternoon shower").unwrap();
    let saved = serde_json::to_string(&shower).unwrap();
    assert_eq!(serde_json::from_str::<Weather>(&saved).unwrap(), shower);
    assert!(serde_json::from_str::<Weather>(&saved.replace("shower", "hail")).is_err());
    e.set_weather(Some(shower));
    e.set_minute(720).unwrap();
    assert_eq!(sky(e), Sky::default(), "a clear noon");
    let mut wet = Vec::new();
    // In the shower, then ever drier after it.
    for minute in [990, 1140, 1260, 60, 600] {
        e.set_minute(minute).unwrap();
        assert_eq!(sky(e).rain > 0., minute == 990);
        wet.push(sky(e).wet);
    }
    assert!(wet[1] > 0.6 && wet.is_sorted_by(|a, b| a > b) && wet[4] == 0.);
    // A running clock leaves the same ground, in steps of any size.
    e.set_minute(720).unwrap();
    e.set_day_length(Some(24)).unwrap();
    e.lay(Some(e.ground()));
    let rate = u32::from(e.progression.unwrap().rate.get());
    let ticks = 7 * 60 * MINUTE as u32 / rate;
    let mut steps = e;
    e.advance(ticks);
    for _ in 0..ticks / 5 {
        steps.advance(5);
    }
    steps.advance(ticks % 5);
    assert_eq!(e, steps);
    assert_eq!(e.minute(), 1140);
    assert!((sky(e).wet - wet[1]).abs() < 0.01, "{}", sky(e).wet);
    // Held rain goes on soaking it, and it stays wet when let go.
    e.hold(Quantity::Rain, Some(100)).unwrap();
    e.advance(60 * MINUTE as u32 / rate);
    e.hold(Quantity::Rain, None).unwrap();
    assert_eq!(sky(e).rain, 0.);
    assert!(sky(e).wet > 0.99, "{}", sky(e).wet);
}

#[test]
fn a_held_wind_blows_as_named_and_dry_ground_keeps_the_slant_of_its_last_rain() {
    let mut e = Environment::new(1040).unwrap();
    e.set_weather(Some(Weather::following("afternoon shower").unwrap()));
    let shower = e.sample();
    assert!(shower.sky.rain > 0. && shower.wind.velocity.length() > 2.);
    let slant = shower.wind.velocity / RAIN_FALL;
    assert!(shower.sky.lean.distance(slant) < 0.02);
    for (from, way) in [(270, Vec2::X), (0, Vec2::Y), (90, -Vec2::X)] {
        e.hold(Quantity::Wind, Some(100)).unwrap();
        e.hold(Quantity::WindFrom, Some(from)).unwrap();
        let blown = e.sample().wind.velocity;
        assert!(blown.distance(way * Wind::FULL) < 0.01, "{from}: {blown}");
    }
    // What the shower left dry in the lee of a wall stays so when the wind
    // turns, for it falls no more.
    e.hold(Quantity::Wind, None).unwrap();
    e.hold(Quantity::WindFrom, None).unwrap();
    e.set_minute(1200).unwrap();
    let after = e.sample();
    assert!(after.sky.rain == 0. && after.sky.wet > 0.);
    let left = after.sky.lean;
    e.hold(Quantity::WindFrom, Some(70)).unwrap();
    assert!(left != Vec2::ZERO && left.dot(e.sample().wind.velocity) < 0.);
}
