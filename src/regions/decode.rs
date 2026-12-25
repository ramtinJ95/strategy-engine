//! Peel off the bounded route before the tagged decoder buffers any fields.
//! Forward all other fields once, even when the route precedes the op.
use super::{Action, Forecast};
use crate::{Route, Waypoint};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{
        self, DeserializeSeed, Error, IntoDeserializer, MapAccess, SeqAccess, Visitor,
        value::MapAccessDeserializer,
    },
};
use std::{fmt, marker::PhantomData};

struct Message<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for Message<T> {
    type Value = (Result<T, String>, Option<Route>);

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a streamed action")
    }

    fn visit_map<A: MapAccess<'de>>(self, input: A) -> Result<Self::Value, A::Error> {
        let mut fields = Fields {
            input,
            route: None,
            phase: Phase::BeforeTag,
        };
        let op = T::deserialize(MapAccessDeserializer::new(&mut fields));
        // Preserve the input cursor for tag and syntax errors, but don't
        // attach the closing brace to errors in the buffered payload.
        match op {
            Err(e) if !matches!(fields.phase, Phase::Payload) => Err(e),
            result => Ok((result.map_err(|e| e.to_string()), fields.route)),
        }
    }
}

struct Fields<A> {
    input: A,
    route: Option<Route>,
    phase: Phase,
}

enum Phase {
    BeforeTag,
    TagValue,
    AfterTag,
    Payload,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for Fields<A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, A::Error> {
        while let Some(key) = self.input.next_key::<String>()? {
            if key != "route" {
                if key == "op" {
                    self.phase = Phase::TagValue;
                }
                return seed.deserialize(key.into_deserializer()).map(Some);
            }
            if self.route.is_some() {
                return Err(A::Error::duplicate_field("route"));
            }
            #[derive(Deserialize)]
            struct Bounded(#[serde(deserialize_with = "route")] Route);
            self.route = Some(self.input.next_value::<Bounded>()?.0);
        }
        if matches!(self.phase, Phase::AfterTag) {
            self.phase = Phase::Payload;
        }
        Ok(None)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, A::Error> {
        if matches!(self.phase, Phase::TagValue) {
            // Buffered enum identifiers can also be integer variant indices.
            // Admit only strings, including inside a scenario's region action.
            self.phase = Phase::AfterTag;
            self.input.next_value_seed(Name(seed))
        } else {
            self.input.next_value_seed(seed)
        }
    }
}

// Resolve the variant while the cursor is still on the tag string.
struct Name<T>(T);

impl<'de, T: DeserializeSeed<'de>> DeserializeSeed<'de> for Name<T> {
    type Value = T::Value;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de, T: DeserializeSeed<'de>> Visitor<'de> for Name<T> {
    type Value = T::Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("variant identifier")
    }
    fn visit_str<E: Error>(self, name: &str) -> Result<T::Value, E> {
        self.0.deserialize(name.into_deserializer())
    }
}

// The derived decoder buffers every field of an internally tagged enum, so
// the route is peeled off by `Fields` first and set here.
struct Derived(Action);

impl<'de> Deserialize<'de> for Derived {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Action::deserialize(d).map(Self)
    }
}

impl<'de> Deserialize<'de> for Action {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (action, route) = d.deserialize_map(Message(PhantomData::<Derived>))?;
        let mut action = action.map_err(D::Error::custom)?.0;
        match (&mut action, route) {
            (Self::Forecast(request) | Self::Travel(request), route) => {
                request.route = route.ok_or_else(|| D::Error::missing_field("route"))?;
            }
            (_, Some(_)) => return Err(D::Error::custom("unexpected route outside forecast")),
            (_, None) => {}
        }
        Ok(action)
    }
}

impl Serialize for Action {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Action::serialize(self, s)
    }
}

/// A forecast's fields but its route, which the envelope sets.
pub(super) fn unrouted<'de, D: Deserializer<'de>>(d: D) -> Result<Forecast, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fields {
        speed: f64,
        width: f64,
        height: f64,
    }
    let Fields {
        speed,
        width,
        height,
    } = Fields::deserialize(d)?;
    Ok(Forecast {
        route: Route::Points(Vec::new()),
        speed,
        width,
        height,
    })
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
    struct SingleKey;
    impl<'de> Visitor<'de> for SingleKey {
        type Value = Route;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a route object with a single key")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Route, A::Error> {
            let route = Checked::deserialize(MapAccessDeserializer::new(&mut map))?;
            if map.next_key::<de::IgnoredAny>()?.is_some() {
                return Err(A::Error::invalid_value(
                    de::Unexpected::Map,
                    &"map with a single key",
                ));
            }
            Ok(route)
        }
    }
    d.deserialize_map(SingleKey)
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

impl super::CrossingStream {
    /// Crossing commands include resident-only queries. Strip and bound the
    /// route before dispatch, even if it precedes the tag. Only a positively
    /// identified non-forecast may go through the resident decoder.
    pub fn decode(line: &str) -> Result<crate::Command, String> {
        #[derive(Deserialize)]
        #[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
        enum CrossingOp {
            Forecast {
                speed: f64,
                width: f64,
                height: f64,
            },
            #[serde(other)]
            Other,
        }

        let mut input = serde_json::Deserializer::from_str(line);
        let (op, route) = input
            .deserialize_map(Message(PhantomData::<CrossingOp>))
            .map_err(|e| match Action::forecast_limit(&e) {
                Some(limit) => limit.into(),
                None => e.to_string(),
            })?;
        input.end().map_err(|e| e.to_string())?;
        match op? {
            CrossingOp::Forecast {
                speed,
                width,
                height,
            } => Ok(crate::Command::Forecast {
                route: route.ok_or("missing field `route`")?,
                speed,
                width,
                height,
            }),
            CrossingOp::Other => serde_json::from_str(line).map_err(|e| e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every op the schema advertises must decode: a missing one fails as an
    // unknown variant.
    #[test]
    fn every_advertised_op_decodes() {
        let schema = serde_json::to_value(Action::schema()).unwrap();
        let ops: Vec<_> = schema["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["properties"]["op"]["const"].as_str().unwrap().to_owned())
            .collect();
        assert!(ops.len() > 30 && ops.contains(&"set_time".to_owned()));
        for op in ops {
            let err = serde_json::from_str::<Action>(&format!(r#"{{"op":"{op}"}}"#)).err();
            assert!(
                !err.is_some_and(|e| e.to_string().contains("unknown variant")),
                "{op}"
            );
        }
        let time = serde_json::from_str::<Action>(r#"{"op":"set_time","minute":1020}"#);
        assert!(matches!(time, Ok(Action::SetTime { minute: 1020 })));
    }

    #[test]
    fn route_decode_accepts_valid_actions_and_rejects_oversized_routes() {
        let travel =
            r#"{"route":{"path":"plot1"},"op":"travel","speed":3,"width":0.3,"height":1.8}"#;
        assert!(matches!(
            serde_json::from_str(travel),
            Ok(Action::Travel(_))
        ));
        let crossing =
            r#"{"route":{"path":"west"},"op":"forecast","speed":2,"width":0.8,"height":1.8}"#;
        assert!(matches!(
            super::super::CrossingStream::decode(crossing),
            Ok(crate::Command::Forecast { .. })
        ));
        assert!(
            serde_json::from_str::<Action>(r#"{"route":{"path":"plot1"},"op":"focus","at":[0,0]}"#)
                .is_err()
        );
        let too_many = format!(
            r#"{{"op":"forecast","route":{{"points":[{}[1,2]]}},"speed":2,"width":0.8,"height":1.8}}"#,
            "[1,2],".repeat(4096)
        );
        let err = serde_json::from_str::<Action>(&too_many).unwrap_err();
        assert_eq!(Action::forecast_limit(&err), Some(Route::LIMIT));
        let long_id = format!(
            r#"{{"op":"forecast","route":{{"path":"{}"}},"speed":2,"width":0.8,"height":1.8}}"#,
            "x".repeat(65)
        );
        let err = serde_json::from_str::<Action>(&long_id).unwrap_err();
        assert_eq!(Action::forecast_limit(&err), Some(ID_LIMIT));
    }
}
