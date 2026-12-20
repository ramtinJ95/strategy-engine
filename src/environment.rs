//! Saved inputs only. Time changes by command, never by drawing a frame.
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de::Error};

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Environment {
    /// Fixed civil minute since midnight. Omit the environment for noon.
    #[schemars(range(min = 600, max = 840))]
    #[serde(deserialize_with = "read_minute")]
    minute: u16,
}

crate::fingerprint::record!(Environment: minute);

/// Derived inputs for one instant, independent of any camera or renderer.
#[derive(Clone, Copy)]
pub(crate) struct Snapshot {
    pub light: Light,
}

impl Environment {
    pub const FIRST: u16 = 600;
    pub const NOON: u16 = 720;
    pub const LAST: u16 = 840;

    pub fn new(minute: u16) -> Result<Self, &'static str> {
        let mut environment = Self::default();
        environment.set_minute(minute)?;
        Ok(environment)
    }

    pub(crate) fn set_minute(&mut self, minute: u16) -> Result<(), &'static str> {
        self.minute = checked_minute(minute)?;
        Ok(())
    }

    pub fn minute(self) -> u16 {
        self.minute
    }

    pub(crate) fn sample(self) -> Snapshot {
        Snapshot {
            light: self.light(),
        }
    }

    /// Interpolate the authored daylight keys in linear RGB and horizontal
    /// metres per metre of rise. Noon is the exact original vector.
    pub(crate) fn light(self) -> Light {
        let (minute, endpoint) = match self.minute.cmp(&Self::NOON) {
            std::cmp::Ordering::Equal => return Light::NOON,
            std::cmp::Ordering::Less => (Self::FIRST, Light::MORNING),
            std::cmp::Ordering::Greater => (Self::LAST, Light::AFTERNOON),
        };
        let t =
            f32::from(self.minute.abs_diff(Self::NOON)) / f32::from(minute.abs_diff(Self::NOON));
        let noon = Light::NOON;
        Light {
            direction: noon.direction.lerp(endpoint.direction, t),
            direct: noon.direct.lerp(endpoint.direct, t),
            ambient: noon.ambient.lerp(endpoint.ambient, t),
        }
    }

    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for Environment {
    fn default() -> Self {
        Self { minute: Self::NOON }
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
    let eleven = Light {
        direction: (morning.direction + noon.direction) / 2.,
        direct: (morning.direct + noon.direct) / 2.,
        ambient: (morning.ambient + noon.ambient) / 2.,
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
    for minute in Environment::FIRST..=Environment::LAST {
        let light = Environment::new(minute).unwrap().light();
        let elevation = light.direction.normalize().y.asin().to_degrees();
        assert!(
            (41.97..=52.27).contains(&elevation),
            "{minute}: {elevation}"
        );
    }
}

const RANGE_ERROR: &str = "daylight requires an integer minute in 600..=840 (10:00–14:00)";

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
