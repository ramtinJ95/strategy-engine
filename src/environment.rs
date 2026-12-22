//! Saved inputs only. Time changes by command or accepted ticks, never by drawing.
use crate::fingerprint::{Canonical, Section};
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use std::num::NonZeroU16;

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
        } = self;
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
#[derive(Clone, Copy)]
pub(crate) struct Snapshot {
    pub light: Light,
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
        let drift = self.world.environment.sample(false).rain_drift;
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

    pub(crate) fn sample(self, warm_dusk: bool) -> Snapshot {
        let wind = self.weather.map_or([0; 2], |w| w.wind_cm_s);
        Snapshot {
            light: self.scheduled_light(warm_dusk),
            rain_drift: wind.map(|v| f64::from(v) / RAIN_FALL_CM_S),
        }
    }

    #[cfg(test)]
    pub(crate) fn light(self) -> Light {
        self.sample(false).light
    }

    /// Provisional schedule: civil minutes, linear RGB and horizontal metres
    /// per metre of rise. Hold the sun at 15° for the last hour of its fade.
    /// Turn between sun and moon ONLY in the two ambient-only intervals.
    fn scheduled_light(self, warm_dusk: bool) -> Light {
        let dark = |direction| Light {
            direction,
            direct: Vec3::ZERO,
            ambient: Light::MOON.ambient,
        };
        let dawn = dark(Vec3::new(-1.880472, 1., 3.223666));
        let dusk = dark(Vec3::new(-3.693186, 1., 0.537191));
        let moon_off = dark(Light::MOON.direction);
        let ramp = |a: u16, b: u16, from: Light, to| {
            let t = f32::from(self.minute.abs_diff(a)) / f32::from(b.abs_diff(a));
            from.mix(to, t)
        };
        let low = |floor: Light, day| Light {
            direction: floor.direction,
            ..floor.mix(day, 0.25)
        };
        // Capture comparison only. Change the 17:00 colours, not the
        // sun path, the ambient-only interval or the moon.
        let evening = || {
            if warm_dusk {
                Light {
                    direction: dusk.direction,
                    direct: Vec3::new(0.225, 0.11, 0.04),
                    ambient: Vec3::new(0.19, 0.16, 0.24),
                }
            } else {
                low(dusk, Light::AFTERNOON)
            }
        };
        match self.minute {
            241..=300 => ramp(240, 300, Light::MOON, moon_off),
            301..=360 => ramp(300, 360, moon_off, dawn),
            361..=420 => ramp(360, 420, dawn, low(dawn, Light::MORNING)),
            421..=599 => ramp(420, 600, low(dawn, Light::MORNING), Light::MORNING),
            // Preserve the original noon-out arithmetic bit for bit.
            600..=719 => ramp(720, 600, Light::NOON, Light::MORNING),
            Self::NOON => Light::NOON,
            721..=840 => ramp(720, 840, Light::NOON, Light::AFTERNOON),
            841..=1020 => ramp(840, 1020, Light::AFTERNOON, evening()),
            1021..=1080 => ramp(1020, 1080, evening(), dusk),
            1081..=1140 => ramp(1080, 1140, dusk, moon_off),
            1141..=1199 => ramp(1140, 1200, moon_off, Light::MOON),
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
        assert_eq!(
            Environment::new(minute).unwrap().sample(false).light,
            expected
        );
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
    let mut previous = Environment::new(1439).unwrap().sample(false).light;
    for m in 0..1440 {
        let actual = Environment::new(m).unwrap().sample(false).light;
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
