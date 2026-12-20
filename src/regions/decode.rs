//! Intercept the route as a named field *before* Serde's internally tagged
//! enum can buffer it as Content. This also handles a route before the op.
//! Only the remaining fields go through the tagged operation decoder.
use super::{Action, Change, Forecast, Probe, route_id};
use crate::{Route, Waypoint};
use serde::{
    Deserialize, Deserializer,
    de::{self, Error, SeqAccess, Visitor},
};
use std::{fmt, marker::PhantomData};

#[derive(Deserialize)]
struct Message {
    #[serde(default, deserialize_with = "present_route")]
    route: Option<Route>,
    #[serde(flatten, deserialize_with = "operation")]
    op: Result<Operation, String>,
}

// Return the tagged decoder's own diagnostic after reading the envelope;
// otherwise serde_json appends the position of the envelope's closing brace.
fn operation<'de, D: Deserializer<'de>>(d: D) -> Result<Result<Operation, String>, D::Error> {
    Ok(Operation::deserialize(d).map_err(|e| e.to_string()))
}

fn present_route<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Route>, D::Error> {
    route(d).map(Some)
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Focus {
        at: [f64; 2],
        #[serde(default)]
        pins: Vec<[f64; 2]>,
    },
    Pump {},
    Settle {},
    Inspect {},
    Surface {
        at: [f64; 2],
    },
    Water {
        at: [f64; 2],
    },
    Save {
        changes: Vec<Change>,
    },
    Capture {},
    Forecast {
        speed: f64,
        width: f64,
        height: f64,
    },
    Probe {
        query: Probe,
    },
    Route {
        #[serde(deserialize_with = "route_id")]
        from: String,
        #[serde(deserialize_with = "route_id")]
        to: String,
    },
}

impl<'de> Deserialize<'de> for Action {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let Message { route, op } = Message::deserialize(d)?;
        let op = op.map_err(D::Error::custom)?;
        if route.is_some() && !matches!(op, Operation::Forecast { .. }) {
            return Err(D::Error::custom("unexpected route outside forecast"));
        }
        Ok(match op {
            Operation::Focus { at, pins } => Self::Focus { at, pins },
            Operation::Pump {} => Self::Pump {},
            Operation::Settle {} => Self::Settle {},
            Operation::Inspect {} => Self::Inspect {},
            Operation::Surface { at } => Self::Surface { at },
            Operation::Water { at } => Self::Water { at },
            Operation::Save { changes } => Self::Save { changes },
            Operation::Capture {} => Self::Capture {},
            Operation::Forecast {
                speed,
                width,
                height,
            } => Self::Forecast(Forecast {
                route: route.ok_or_else(|| D::Error::missing_field("route"))?,
                speed,
                width,
                height,
            }),
            Operation::Probe { query } => Self::Probe { query },
            Operation::Route { from, to } => Self::Route { from, to },
        })
    }
}

// Use the resident variants and limits without changing Command decoding.
#[derive(Deserialize)]
#[serde(remote = "Route", rename_all = "snake_case", deny_unknown_fields)]
enum Checked {
    Doorway(#[serde(deserialize_with = "id")] String),
    Path(#[serde(deserialize_with = "id")] String),
    Between {
        #[serde(deserialize_with = "id")]
        from: String,
        #[serde(deserialize_with = "id")]
        to: String,
    },
    Points(#[serde(deserialize_with = "points")] Vec<[f64; 2]>),
    On {
        #[serde(deserialize_with = "id")]
        level: String,
        #[serde(deserialize_with = "points")]
        points: Vec<[f64; 2]>,
    },
    Via(#[serde(deserialize_with = "via")] Vec<Waypoint>),
}

pub(super) fn route<'de, D: Deserializer<'de>>(d: D) -> Result<Route, D::Error> {
    Checked::deserialize(d)
}

const ID_LIMIT: &str = "forecast id exceeds 64 bytes";

fn id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    struct Id;
    impl Visitor<'_> for Id {
        type Value = String;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a forecast id")
        }
        fn visit_str<E: Error>(self, value: &str) -> Result<String, E> {
            if value.len() > crate::MAX_ID_LEN {
                return Err(E::custom(ID_LIMIT));
            }
            Ok(value.to_owned())
        }
    }
    d.deserialize_str(Id)
}

#[derive(Deserialize)]
struct Level(#[serde(deserialize_with = "id")] String);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Via {
    at: [f64; 2],
    level: Option<Level>,
}

fn via<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Waypoint>, D::Error> {
    sequence(d, |Via { at, level }| Waypoint {
        at,
        level: level.map(|id| id.0),
    })
}

fn points<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<[f64; 2]>, D::Error> {
    sequence(d, std::convert::identity)
}

fn sequence<'de, D, T, U, F>(d: D, convert: F) -> Result<Vec<U>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
    F: Fn(T) -> U,
{
    struct Bounded<T, F>(PhantomData<T>, F);
    impl<'de, T: Deserialize<'de>, U, F: Fn(T) -> U> Visitor<'de> for Bounded<T, F> {
        type Value = Vec<U>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("route points")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<U>, A::Error> {
            let max = *Route::POINT_COUNTS.end();
            let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(max));
            while out.len() < max {
                let Some(item) = seq.next_element()? else {
                    return Ok(out);
                };
                out.push((self.1)(item));
            }
            if seq.next_element::<de::IgnoredAny>()?.is_some() {
                return Err(A::Error::custom(Route::LIMIT));
            }
            Ok(out)
        }
    }
    d.deserialize_seq(Bounded(PhantomData, convert))
}

impl Action {
    // serde_json attaches the cursor to errors returned inside a sequence.
    // These two refusals are protocol errors, not JSON syntax diagnostics.
    pub fn forecast_limit(error: &serde_json::Error) -> Option<&'static str> {
        let msg = error.to_string();
        let reason = msg
            .split_once(" at line ")
            .map_or(msg.as_str(), |(text, _)| text);
        [Route::LIMIT, ID_LIMIT]
            .into_iter()
            .find(|&limit| limit == reason)
    }
}
