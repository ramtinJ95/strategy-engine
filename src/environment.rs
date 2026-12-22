//! Saved inputs only. Time changes by command or accepted ticks, never by drawing.
use crate::fingerprint::{Canonical, Section};
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use std::{collections::BTreeMap, num::NonZeroU16};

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
    /// Opt in to manual weather presets. Omit for a legacy plan.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_weather"
    )]
    #[schemars(with = "Weather")]
    pub(crate) weather: Option<Weather>,
    /// Quantities held at a value, by name. The rest follow the clock.
    #[serde(skip_serializing_if = "Held::is_empty")]
    held: Held,
}

/// One part of the light or the air that follows the clock until it is
/// held. Every value is a percentage; 100 is noon's own light, and the
/// authored haze and mist.
#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Hash, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Quantity {
    Sun,
    Sky,
    Lamps,
    Exposure,
    Mist,
    Haze,
}

struct Row {
    quantity: Quantity,
    name: &'static str,
    hint: &'static str,
    range: [u16; 2],
}

/// Every quantity, in the order of `Quantity`. A row here is all the panel,
/// the commands and the saved plan need to know about a new one.
const QUANTITIES: [Row; 6] = [
    Row {
        quantity: Quantity::Sun,
        name: "Sun and moon",
        hint: "Direct light, and the shadows it casts",
        range: [0, 150],
    },
    Row {
        quantity: Quantity::Sky,
        name: "Sky light",
        hint: "Light from the whole sky, which fills the shadows",
        range: [0, 150],
    },
    Row {
        quantity: Quantity::Lamps,
        name: "Lamps",
        hint: "Windows, hearths and lanterns, each lit through its own hours",
        range: [0, 200],
    },
    Row {
        quantity: Quantity::Exposure,
        name: "Exposure",
        hint: "How far the picture is brightened",
        range: [50, 250],
    },
    Row {
        quantity: Quantity::Mist,
        name: "Mist",
        hint: "Mist over the lowest ground",
        range: [0, 200],
    },
    Row {
        quantity: Quantity::Haze,
        name: "Haze",
        hint: "Haze that thickens with distance",
        range: [0, 500],
    },
];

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
        let Row { name, range, .. } = &QUANTITIES[quantity as usize];
        if value.is_some_and(|v| !(range[0]..=range[1]).contains(&v)) {
            return Err(format!("{name} takes {} to {} %", range[0], range[1]));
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
    /// clock without a day length stands still.
    pub fn switched(&self) -> Option<u16> {
        let running = self.key == Key::DayLength;
        (self.held == running).then_some(self.value)
    }

    /// The value as the player reads it.
    pub fn text(&self) -> String {
        match self.key {
            Key::Time => hour(self.value),
            Key::DayLength if self.held => "Stopped".into(),
            _ => format!("{} {}", self.value, self.unit),
        }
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

/// Saved resident inputs only. No clock or visual effects.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Weather {
    /// Reserved for later variation.
    #[schemars(range(max = 4294967295_u32))]
    seed: u32,
    /// East and south components, centimetres per second.
    #[serde(deserialize_with = "read_wind")]
    #[schemars(inner(range(min = -800, max = 800)))]
    wind_cm_s: [i16; 2],
    #[serde(deserialize_with = "read_rain")]
    #[schemars(range(min = 0, max = 1000))]
    rain_permille: u16,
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
        } = self;
        seed.feed(out);
        x.feed(out);
        z.feed(out);
        rain_permille.feed(out);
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
        } = self;
        if !held.is_empty() {
            // Another impossible minute, then each quantity or a gap.
            (u16::MAX - 1).feed(out);
            for value in held.0 {
                value.unwrap_or(u16::MAX).feed(out);
            }
        }
        if let Some(Progression { rate, remainder }) = progression {
            // An impossible minute tags the extension. Fixed plans still
            // feed just the original two bytes, including at midnight.
            u16::MAX.feed(out);
            rate.get().feed(out);
            remainder.feed(out);
        }
        minute.feed(out);
    }
}

// Rain falls at 8 m/s. Use the same units as the horizontal wind components.
const RAIN_FALL_CM_S: f64 = 800.;

/// Derived inputs for one instant, independent of any camera or renderer.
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
        if let Some(held) = self.held {
            return held;
        }
        let day = |minutes: f32| minutes.rem_euclid(1440.);
        let since = day(self.time - f32::from(from) - lead * Self::SPREAD);
        let left = day(f32::from(until) - f32::from(from)) - since;
        (since.min(left) / Self::KINDLE).clamp(0., 1.)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Snapshot {
    pub light: Light,
    /// Linear scale of the whole picture.
    pub exposure: f32,
    pub air: Air,
    pub lamps: Lamps,
    /// East and south travel in metres per metre of fall.
    rain_drift: [f64; 2],
}

/// Instantaneous exposure at a point, not accumulated surface water.
#[derive(Debug, Serialize)]
#[serde(tag = "result", rename = "rain_sample")]
pub struct RainSample {
    pub at: [f64; 3],
    pub raining: bool,
    pub cover: Option<crate::Hit>,
    pub wet: bool,
}

impl crate::Session {
    /// Fixture input belongs to this read, never to the saved plan or trial.
    pub fn rain_sample(&self, at: [f64; 3], raining: bool) -> Result<RainSample, String> {
        let drift = self.world.environment.sample().rain_drift;
        let cover = self.world.shelter(at, drift)?;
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
    /// Hours of a lamp that burns the night through.
    pub(crate) const LAMPLIT: [u16; 2] = [1030, 400];
    /// Shortest and longest day, in minutes at normal speed.
    const DAY_LENGTHS: [u16; 2] = [4, 240];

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
        Ok(())
    }

    /// Whole minutes a day may last, so the clock runs a whole number of
    /// civil seconds each second and never drifts.
    fn even_day(minutes: u16) -> bool {
        let [shortest, longest] = Self::DAY_LENGTHS;
        (shortest..=longest).contains(&minutes) && 1440 % minutes == 0
    }

    /// The day length nearest to `minutes` that the clock can keep.
    pub(crate) fn nearest_day(minutes: u16) -> u16 {
        let lengths = (0..=Self::DAY_LENGTHS[1]).filter(|&m| Self::even_day(m));
        lengths.min_by_key(|m| m.abs_diff(minutes)).expect("24")
    }

    /// Minutes a day lasts at normal speed, or None while the clock stands.
    /// A saved rate need not fit whole minutes, so this rounds.
    fn day_length(self) -> Option<u16> {
        self.progression.map(|p| (1440 + p.rate.get() / 2) / p.rate)
    }

    pub(crate) fn set_day_length(&mut self, minutes: Option<u16>) -> Result<(), String> {
        let remainder = self.progression.map_or(0, |p| p.remainder);
        self.progression = match minutes {
            None => None,
            Some(m) if Self::even_day(m) => Some(Progression {
                rate: NonZeroU16::new(1440 / m).expect("at least 6"),
                remainder,
            }),
            Some(m) => {
                let [shortest, longest] = Self::DAY_LENGTHS;
                return Err(format!(
                    "a day lasts {shortest} to {longest} minutes that divide 1440 evenly; the nearest to {m} is {}",
                    Self::nearest_day(m)
                ));
            }
        };
        Ok(())
    }

    /// Hold one quantity at a value, or let it follow the clock again.
    pub(crate) fn hold(&mut self, quantity: Quantity, value: Option<u16>) -> Result<(), String> {
        self.held.set(quantity, value)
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
                held: self.progression.is_none(),
                hold: None,
            },
            Dial {
                key: Key::DayLength,
                name: "Day length",
                hint: "Minutes from one noon to the next, at normal speed",
                unit: "min",
                range: Self::DAY_LENGTHS,
                value: self.day_length().unwrap_or(Self::DAY_LENGTH),
                held: self.progression.is_none(),
                hold: Some("Stop"),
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
                unit: "%",
                range: row.range,
                value: held.unwrap_or(follows),
                held: held.is_some(),
                hold: Some("Hold"),
            }))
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
            day_length: self.day_length(),
            quantities: quantities.collect(),
        }
    }

    pub(crate) fn advance(&mut self, accepted: u32) {
        let Some(p) = &mut self.progression else {
            return;
        };
        let phase = u64::from(p.remainder) + u64::from(accepted) * u64::from(p.rate.get());
        p.remainder = (phase % MINUTE) as u16;
        self.minute = ((u64::from(self.minute) + phase / MINUTE) % 1440) as u16;
    }

    pub(crate) fn progresses(self) -> bool {
        self.progression.is_some()
    }

    pub fn minute(self) -> u16 {
        self.minute
    }

    pub(crate) fn has_progression(self) -> bool {
        self.progression.is_some()
    }

    pub(crate) fn sample(self) -> Snapshot {
        let wind = self.weather.map_or([0; 2], |w| w.wind_cm_s);
        let clock = self.scheduled_light();
        // Each held quantity replaces its own part. What the others follow
        // is the clock's light, never the light that is left.
        let share = |q: Quantity| self.held.0[q as usize].map(|v| f32::from(v) / 100.);
        let mut light = clock;
        if let Some(sun) = share(Quantity::Sun) {
            light.direct = self.tint() * luminance(Light::NOON.direct) * sun;
        }
        if let Some(sky) = share(Quantity::Sky) {
            light.ambient *= luminance(Light::NOON.ambient) * sky / luminance(clock.ambient);
        }
        Snapshot {
            light,
            exposure: share(Quantity::Exposure).unwrap_or_else(|| clock.exposure()),
            air: Air {
                haze: Air::VALLEY.haze * share(Quantity::Haze).unwrap_or(1.),
                mist: Air::VALLEY.mist * share(Quantity::Mist).unwrap_or_else(|| clock.mist()),
                ..Air::VALLEY
            },
            lamps: Lamps {
                time: self.time(),
                held: share(Quantity::Lamps),
            },
            rain_drift: wind.map(|v| f64::from(v) / RAIN_FALL_CM_S),
        }
    }

    /// What each quantity stands at by the clock alone, in table order.
    fn follow(self) -> [u16; QUANTITIES.len()] {
        let light = self.scheduled_light();
        QUANTITIES.map(|row| {
            let share = match row.quantity {
                Quantity::Sun => luminance(light.direct) / luminance(Light::NOON.direct),
                Quantity::Sky => luminance(light.ambient) / luminance(Light::NOON.ambient),
                Quantity::Lamps => {
                    let time = self.time();
                    Lamps { time, held: None }.level(Self::LAMPLIT, 0.5)
                }
                Quantity::Exposure => light.exposure(),
                Quantity::Mist => light.mist(),
                Quantity::Haze => 1.,
            };
            (share * 100.).round() as u16
        })
    }

    /// The direct light's colour at unit luminance. While neither the sun
    /// nor the moon lights the land it turns from the one to the other.
    fn tint(self) -> Vec3 {
        let at = |time| {
            let direct = Self::light_at(time).direct;
            direct / luminance(direct)
        };
        let time = self.time();
        for (from, to) in [(300., 360.), (1080., 1140.)] {
            if (from..=to).contains(&time) {
                return at(from - 1.).lerp(at(to + 1.), (time - from) / (to - from));
            }
        }
        at(time)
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

    /// Provisional schedule: civil minutes, linear RGB and horizontal metres
    /// per metre of rise. Hold the sun at 15° for the last hour of its fade.
    /// Turn between sun and moon ONLY in the two ambient-only intervals.
    fn scheduled_light(self) -> Light {
        Self::light_at(self.time())
    }

    fn light_at(time: f32) -> Light {
        let dark = |direction| Light {
            direction,
            direct: Vec3::ZERO,
            ambient: Light::MOON.ambient,
        };
        let dawn = dark(Vec3::new(-1.880472, 1., 3.223666));
        let dusk = dark(Vec3::new(-3.693186, 1., 0.537191));
        let moon_off = dark(Light::MOON.direction);
        let ramp = |a: f32, b: f32, from: Light, to| {
            let t = (time - a) / (b - a);
            from.mix(to, t)
        };
        let low = |floor: Light, day| Light {
            direction: floor.direction,
            ..floor.mix(day, 0.25)
        };
        let evening = low(dusk, Light::AFTERNOON);
        match time {
            ..=240. => Light::MOON,
            ..=300. => ramp(240., 300., Light::MOON, moon_off),
            ..=360. => ramp(300., 360., moon_off, dawn),
            ..=420. => ramp(360., 420., dawn, low(dawn, Light::MORNING)),
            ..600. => ramp(420., 600., low(dawn, Light::MORNING), Light::MORNING),
            // Preserve the original noon-out arithmetic bit for bit.
            ..720. => ramp(720., 600., Light::NOON, Light::MORNING),
            ..=840. => ramp(720., 840., Light::NOON, Light::AFTERNOON),
            ..=1020. => ramp(840., 1020., Light::AFTERNOON, evening),
            ..=1080. => ramp(1020., 1080., evening, dusk),
            ..=1140. => ramp(1080., 1140., dusk, moon_off),
            ..1200. => ramp(1140., 1200., moon_off, Light::MOON),
            _ => Light::MOON,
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

// Provisional linear colours. Not an astronomical model.
impl Light {
    // Survey option B: 53° elevation, 46° from +Z towards +X.
    const MOON: Self = Self {
        direction: Vec3::new(0.5420614, 1., 0.52346265),
        direct: Vec3::new(0.16, 0.19, 0.23),
        ambient: Vec3::new(0.085, 0.108, 0.150),
    };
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
        // Keeps moonlit grass 25 luma levels above moon shadow.
        mist: 0.025,
        mist_height: 2.5,
    };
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
fn daylight_exposure_keeps_the_day_and_lifts_dusk_and_night() {
    let exposure = |minute| Environment::new(minute).unwrap().light().exposure();
    for minute in 600..=840 {
        assert_eq!(exposure(minute), 1., "{minute}");
    }
    // Adaptation follows the fading light without a step.
    for minute in 840..1080 {
        let (now, next) = (exposure(minute), exposure(minute + 1));
        assert!(now <= next && next - now < 0.02, "{minute}: {now} {next}");
    }
    assert_eq!(exposure(0), 1.35);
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
fn daylight_all_minutes_follow_the_schedule_including_midnight() {
    let floor = Vec3::new(0.085, 0.108, 0.150);
    let moon_key = Vec3::new(0.16, 0.19, 0.23);
    let (x, z) = 46f32.to_radians().sin_cos();
    let moon = Vec3::Y + Vec3::new(x, 0., z) / 53f32.to_radians().tan();
    let mut previous = Environment::new(1439).unwrap().sample().light;
    for m in 0..1440 {
        let actual = Environment::new(m).unwrap().sample().light;
        let day = if m < 720 {
            Light::MORNING
        } else {
            Light::AFTERNOON
        };
        let az = (day.direction - Vec3::Y).normalize();
        let low = Vec3::Y + az / 15f32.to_radians().tan();
        // Fold the day about noon. Colour fades for four hours, while
        // the sun reaches the floor after three. Rotate for one dark hour.
        let d = f32::from(m.abs_diff(720));
        if d > 120. {
            let sun = ((360. - d) / 240.).max(0.);
            let night = ((d - 420.) / 60.).clamp(0., 1.);
            let direction = day.direction
                + (low - day.direction) * ((d - 120.) / 180.).min(1.)
                + (moon - low) * ((d - 360.) / 60.).clamp(0., 1.);
            assert!(actual.direction.abs_diff_eq(direction, 2e-6), "{m}");
            assert!(
                actual
                    .direct
                    .abs_diff_eq(day.direct * sun + moon_key * night, 2e-7),
                "{m}"
            );
            assert!(
                actual
                    .ambient
                    .abs_diff_eq(floor + (day.ambient - floor) * sun, 2e-7),
                "{m}"
            );
        }
        let dark = (360. ..=420.).contains(&d);
        assert_eq!(actual.direct == Vec3::ZERO, dark, "{m}");
        assert!(
            actual.direction.normalize().y >= 15f32.to_radians().sin(),
            "{m}"
        );
        assert!(actual.direct.abs_diff_eq(previous.direct, 0.00384), "{m}");
        // Steepest channel: morning blue rises (.58 − .15) / 240 ≈ .001792.
        assert!(actual.ambient.abs_diff_eq(previous.ambient, 0.0018), "{m}");
        let turn = actual
            .direction
            .angle_between(previous.direction)
            .to_degrees();
        let limit = if dark && previous.direct == Vec3::ZERO {
            3.6
        } else {
            0.38
        };
        assert!(turn <= limit, "{m}: {turn}");
        previous = actual;
    }
}

const RANGE_ERROR: &str = "time requires an integer minute in 0..=1439 (00:00–23:59)";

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
}

#[test]
fn the_light_moves_evenly_between_whole_minutes() {
    let mut e = Environment::new(0).unwrap();
    e.set_day_length(Some(24)).unwrap();
    // Every held sun keeps a colour, even while neither source shines.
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
