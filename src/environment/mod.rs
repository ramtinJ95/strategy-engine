//! Saved inputs only. Time changes by command or accepted ticks, never by drawing.
mod atmosphere;
// Only the viewer's panel reads the dials.
#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
mod dials;
#[cfg(test)]
mod progression;

use crate::fingerprint::{Canonical, Section};
use atmosphere::luminance;
pub(crate) use atmosphere::{Air, Lamps, Light, RAIN_FALL, Seeing, Sky, Snapshot, Wind};
pub use dials::Quantity;
use dials::{DAY_LENGTHS, FIRST_SAVED, Held, QUANTITIES};
#[cfg(feature = "viewer")]
pub(crate) use dials::{Dial, Key, Report, hour};
pub(crate) use dials::{read_day, read_share};
use glam::{Vec2, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use std::{collections::BTreeMap, num::NonZeroU16, sync::LazyLock};

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Environment {
    /// Civil minute since midnight. Omit the environment for fixed noon.
    #[schemars(range(min = Environment::FIRST, max = Environment::LAST))]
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
    #[schemars(range(max = THOUSANDTHS))]
    soaked: Option<u16>,
    /// How far the rain that soaked it leaned: metres east and south per
    /// thousand of fall. Only beside `soaked`.
    #[serde(
        default,
        skip_serializing_if = "upright",
        deserialize_with = "read_lean"
    )]
    #[schemars(inner(range(min = -LEAN, max = LEAN)))]
    lean: [i16; 2],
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
    #[schemars(inner(range(min = -WIND_CM_S, max = WIND_CM_S)))]
    wind_cm_s: [i16; 2],
    #[serde(deserialize_with = "read_rain")]
    #[schemars(range(max = THOUSANDTHS))]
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
    courses(include_str!("../../assets/weather.json"))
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

/// Thousandths of the whole: of wet ground, or of the hardest rain.
const THOUSANDTHS: u16 = 1000;
/// Metres the rain leans per thousand of fall, either way.
const LEAN: i16 = 2000;
/// Centimetres a second of a steady wind, either way.
const WIND_CM_S: i16 = 800;

/// A number of `field` from `least` to `most`.
fn within<'de, D: Deserializer<'de>, T>(
    input: D,
    field: &str,
    [least, most]: [T; 2],
) -> Result<T, D::Error>
where
    T: Deserialize<'de> + PartialOrd + Copy + std::fmt::Display,
{
    let value = T::deserialize(input)?;
    if !(least..=most).contains(&value) {
        return Err(D::Error::custom(format!(
            "{field} must be in {least}..={most}"
        )));
    }
    Ok(value)
}

/// A pair of components, each from `-most` to `most`.
fn pair_within<'de, D: Deserializer<'de>>(
    input: D,
    field: &str,
    most: i16,
) -> Result<[i16; 2], D::Error> {
    let pair = <[i16; 2]>::deserialize(input)?;
    if pair.iter().any(|v| !(-most..=most).contains(v)) {
        return Err(D::Error::custom(format!(
            "{field} components must be in {}..={most}",
            -most
        )));
    }
    Ok(pair)
}

fn read_lean<'de, D: Deserializer<'de>>(input: D) -> Result<[i16; 2], D::Error> {
    pair_within(input, "lean", LEAN)
}

fn read_soaked<'de, D: Deserializer<'de>>(input: D) -> Result<Option<u16>, D::Error> {
    within(input, "soaked", [0, THOUSANDTHS]).map(Some)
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
    pair_within(input, "wind_cm_s", WIND_CM_S)
}

fn read_rain<'de, D: Deserializer<'de>>(input: D) -> Result<u16, D::Error> {
    within(input, "rain_permille", [0, THOUSANDTHS])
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
    #[schemars(range(max = MINUTE - 1))]
    remainder: u16,
    /// Stands still, and keeps its rate for when it runs again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    stopped: bool,
}

fn read_remainder<'de, D: Deserializer<'de>>(input: D) -> Result<u16, D::Error> {
    within(input, "remainder", [0, MINUTE as u16 - 1])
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
        let (first, newer) = held.0.split_at(FIRST_SAVED);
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

/// How the ground lies after some weather: how wet it is in the open, in
/// thousandths, and how the rain that last fell on it leaned.
#[derive(Clone, Copy, Default, PartialEq)]
struct Ground {
    wet: u16,
    lean: [i16; 2],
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
        if self.weather.is_none() && self.held.get(Quantity::Rain).is_none() {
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
        let share = |q| self.held.share(q);
        hour.cloud = share(Quantity::Cloud).unwrap_or(hour.cloud);
        hour.rain = share(Quantity::Rain).unwrap_or(hour.rain);
        let wind = &mut hour.wind;
        wind.gusts = share(Quantity::Gusts).unwrap_or(wind.gusts);
        let from = self.held.get(Quantity::WindFrom).map(f32::from);
        let strength = share(Quantity::Wind);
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
        let [shortest, longest] = DAY_LENGTHS;
        (shortest..=longest).contains(&minutes) && 1440 % minutes == 0
    }

    /// The lengths a player can pick, in words.
    fn day_lengths() -> String {
        let [shortest, longest] = DAY_LENGTHS;
        format!("a day lasts {shortest} to {longest} minutes that divide 1440 evenly")
    }

    /// The day length nearest to `minutes` that the clock can keep.
    pub(crate) fn nearest_day(minutes: u16) -> u16 {
        let lengths = (0..=DAY_LENGTHS[1]).filter(|&m| Self::even_day(m));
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
        if QUANTITIES[quantity as usize].wets {
            self.change_weather(|e| e.held = held);
        } else {
            self.held = held;
        }
        Ok(())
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
        let share = |q| self.held.share(q);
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
        self.held.share(Quantity::River).unwrap_or(1.)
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
        let clear = Light::clear(self.time());
        let grey = Vec3::splat(luminance(clear.ambient));
        Light {
            direct: clear.direct * (1. - 0.85 * cloud),
            ambient: clear.ambient.lerp(grey, 0.5 * cloud) * (1. - 0.1 * cloud),
            ..clear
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
