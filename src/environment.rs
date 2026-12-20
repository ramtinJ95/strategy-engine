//! Saved inputs only. Time changes by command, never by drawing a frame.
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de::Error};

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    /// Fixed civil minute since midnight. Omit the environment for noon.
    #[schemars(range(min = 600, max = 840))]
    #[serde(deserialize_with = "read_minute")]
    minute: u16,
}

impl Environment {
    pub const FIRST: u16 = 600;
    pub const NOON: u16 = 720;
    pub const LAST: u16 = 840;

    pub fn new(minute: u16) -> Result<Self, &'static str> {
        if !(Self::FIRST..=Self::LAST).contains(&minute) {
            return Err(RANGE_ERROR);
        }
        Ok(Self { minute })
    }

    pub fn minute(self) -> u16 {
        self.minute
    }

    pub(crate) fn is_noon(&self) -> bool {
        self.minute == Self::NOON
    }
}

impl Default for Environment {
    fn default() -> Self {
        Self { minute: Self::NOON }
    }
}

const RANGE_ERROR: &str = "daylight requires an integer minute in 600..=840 (10:00–14:00)";

fn read_minute<'de, D: Deserializer<'de>>(input: D) -> Result<u16, D::Error> {
    let minute = u16::deserialize(input).map_err(|_| D::Error::custom(RANGE_ERROR))?;
    Environment::new(minute)
        .map(Environment::minute)
        .map_err(D::Error::custom)
}
