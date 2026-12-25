//! The quantities a player can hold, and the dials and words through which
//! the panel, the commands and replies read the environment.
use super::{Air, Environment, Hour, Light, atmosphere::luminance};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use std::collections::BTreeMap;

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

/// The unit a direction is read in, which follows its number unspaced.
const DEGREES: &str = "°";

pub(super) struct Row {
    pub(super) quantity: Quantity,
    pub(super) name: &'static str,
    hint: &'static str,
    unit: &'static str,
    range: [u16; 2],
    /// Whether it changes the weather that wets the ground.
    pub(super) wets: bool,
    /// Its share of one by the clock alone.
    follows: fn(&Clock) -> f32,
}

/// Every quantity, in the order of `Quantity`. A row here is all the panel,
/// the commands, the saved plan and the clock need to know about a new one.
pub(super) const QUANTITIES: [Row; 13] = [
    Row {
        quantity: Quantity::Sun,
        name: "Sun and moon",
        hint: "Direct light, and the shadows it casts",
        unit: "%",
        range: [0, 150],
        wets: false,
        follows: |c| luminance(c.light.direct) / luminance(Light::NOON.direct),
    },
    Row {
        quantity: Quantity::Sky,
        name: "Sky light",
        hint: "Light from the whole sky, which fills the shadows",
        unit: "%",
        range: [0, 150],
        wets: false,
        follows: |c| luminance(c.light.ambient) / luminance(Light::NOON.ambient),
    },
    Row {
        quantity: Quantity::Lamps,
        name: "Lamps",
        hint: "How many kinds of light burn: lanterns by night, windows until bedtime, hearths by day too",
        unit: "%",
        range: [0, 200],
        wets: false,
        follows: |c| c.lamps,
    },
    Row {
        quantity: Quantity::Exposure,
        name: "Exposure",
        hint: "How far the picture is brightened",
        unit: "%",
        range: [50, 250],
        wets: false,
        follows: |c| c.light.exposure(),
    },
    Row {
        quantity: Quantity::Mist,
        name: "Mist",
        hint: "Mist over the lowest ground, by the river first",
        unit: "%",
        range: [0, 600],
        wets: false,
        follows: |c| c.light.mist(),
    },
    Row {
        quantity: Quantity::Haze,
        name: "Haze",
        hint: "Haze that thickens with distance; the wider the view, the more it hides",
        unit: "%",
        range: [0, 2000],
        wets: false,
        follows: |c| Air::veil(c.hour.rain),
    },
    Row {
        quantity: Quantity::Cloud,
        name: "Clouds",
        hint: "How much of the sky is covered, which dims and greys the light",
        unit: "%",
        range: [0, 100],
        wets: true,
        follows: |c| c.hour.cloud,
    },
    Row {
        quantity: Quantity::Rain,
        name: "Rain",
        hint: "How hard it rains",
        unit: "%",
        range: [0, 100],
        wets: true,
        follows: |c| c.hour.rain,
    },
    Row {
        quantity: Quantity::Wet,
        name: "Wet ground",
        hint: "How wet the ground under the open sky is; rain soaks it and it dries after",
        unit: "%",
        range: [0, 100],
        wets: false,
        follows: |c| c.wet,
    },
    Row {
        quantity: Quantity::Wind,
        name: "Wind",
        hint: "How hard it blows; 100 is as much as the valley gets in a gale",
        unit: "%",
        range: [0, 150],
        wets: true,
        follows: |c| c.hour.wind.share(),
    },
    Row {
        quantity: Quantity::WindFrom,
        name: "Wind from",
        hint: "Where it blows from: 0 is north, 90 east, 180 south, 270 west",
        unit: DEGREES,
        range: [0, 359],
        wets: true,
        follows: |c| c.hour.wind.from().round() % 360. / 100.,
    },
    Row {
        quantity: Quantity::Gusts,
        name: "Gusts",
        hint: "How much it swells and drops as gusts cross the valley",
        unit: "%",
        range: [0, 100],
        wets: false,
        follows: |c| c.hour.wind.gusts,
    },
    Row {
        quantity: Quantity::River,
        name: "River sound",
        hint: "How loud the river is, against what its own water makes",
        unit: "%",
        range: [0, 200],
        wets: false,
        follows: |_| 1.,
    },
];

/// The quantities the first saves knew, which lead the table. A save feeds
/// each newer one only while it is held.
pub(super) const FIRST_SAVED: usize = 6;

/// What the clock alone makes of the light, the weather, the lamps and the
/// ground, from which each quantity `follows`.
struct Clock {
    light: Light,
    hour: Hour,
    /// How many kinds of light burn, as each keeps its hours.
    lamps: f32,
    wet: f32,
}

/// Shortest and longest day, in minutes at normal speed.
pub(super) const DAY_LENGTHS: [u16; 2] = [4, 240];

/// The hours worth going straight to.
const HOURS: [(&str, u16); 6] = [
    ("Dawn", 400),
    ("Morning", 540),
    ("Noon", Environment::NOON),
    ("Afternoon", 930),
    ("Dusk", 1050),
    ("Night", 1320),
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
pub(super) struct Held(pub(super) [Option<u16>; QUANTITIES.len()]);

impl Held {
    pub(super) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(super) fn get(self, quantity: Quantity) -> Option<u16> {
        self.0[quantity as usize]
    }

    /// A held percentage, as a share of one.
    pub(super) fn share(self, quantity: Quantity) -> Option<f32> {
        self.get(quantity).map(|v| f32::from(v) / 100.)
    }

    fn named(self) -> impl Iterator<Item = (Quantity, u16)> {
        let rows = QUANTITIES.iter().zip(self.0);
        rows.filter_map(|(row, value)| Some((row.quantity, value?)))
    }

    pub(super) fn set(&mut self, quantity: Quantity, value: Option<u16>) -> Result<(), String> {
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

pub(super) fn takes(name: &str, [least, most]: [u16; 2], unit: &str) -> String {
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
            _ if self.unit == DEGREES => format!("{}{}", self.value, self.unit),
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
            Key::Time => super::RANGE_ERROR.to_owned(),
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

impl Environment {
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
                marks: &HOURS,
            },
            Dial {
                key: Key::DayLength,
                name: "Day length",
                hint: "Minutes from one noon to the next, at normal speed",
                unit: "min",
                range: DAY_LENGTHS,
                value: self.day_length(),
                held: !self.progresses(),
                hold: Some("Stop"),
                marks: &[],
            },
        ];
        clock
            .into_iter()
            .chain(self.quantities().map(|(row, held, follows)| Dial {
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
        let held: Vec<_> = (QUANTITIES.iter().zip(self.held.0))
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
        let quantities = self.quantities().map(|(row, held, follows)| {
            let (value, held) = (held.unwrap_or(follows), held.is_some());
            (row.quantity, Now { value, held })
        });
        Report {
            minute: self.minute,
            day_length: self.progresses().then(|| self.day_length()),
            quantities: quantities.collect(),
        }
    }

    /// Each quantity with what it is held at, if it is, and what it stands
    /// at by the clock alone.
    fn quantities(self) -> impl Iterator<Item = (&'static Row, Option<u16>, u16)> {
        let lights = crate::kit::parts::parts().kinds_of_light();
        let follows = self.follow(&lights.map(|l| l.hours).collect::<Vec<_>>());
        (QUANTITIES.iter().zip(self.held.0).zip(follows)).map(|((row, held), f)| (row, held, f))
    }

    /// What each quantity stands at by the clock alone, in table order, where
    /// the lamps are of the kinds that burn through `lights`' hours.
    pub(super) fn follow(self, lights: &[[u16; 2]]) -> [u16; QUANTITIES.len()] {
        let now = super::Lamps {
            time: self.time(),
            held: None,
        };
        let burn: f32 = lights.iter().map(|&hours| now.level(hours, 0.5)).sum();
        let clock = Clock {
            light: self.scheduled_light(),
            hour: self.weather_at(self.time()),
            lamps: burn / lights.len().max(1) as f32,
            wet: self.wetness(self.ground()),
        };
        QUANTITIES.map(|row| ((row.follows)(&clock) * 100.).round() as u16)
    }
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
