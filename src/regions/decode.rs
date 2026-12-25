//! Peel off the bounded route before the tagged decoder buffers any fields.
//! Forward all other fields once, even when the route precedes the op.
use super::{Action, Change, Forecast, Probe, route_id};
use crate::{Route, Waypoint, traffic};
use serde::{
    Deserialize, Deserializer,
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
    Travel {
        speed: f64,
        width: f64,
        height: f64,
    },
    Step {
        ticks: u32,
    },
    PreviewSite {
        edit: super::SiteEdit,
        #[serde(default)]
        ordered: bool,
    },
    PlaceSite {
        id: String,
        role: crate::Role,
        center: [f64; 2],
        door: Option<crate::Side>,
        turn: Option<f64>,
    },
    VacateSite {
        id: String,
    },
    RefitSite(super::RefitSite),
    MoveSite {
        id: String,
        center: [f64; 2],
        door: Option<crate::Side>,
        turn: Option<f64>,
    },
    UndoLayout {},
    ConnectSite {
        id: String,
        connected: bool,
    },
    RoadWidth {
        id: String,
        width: f64,
    },
    PreviewRoadWidth {
        id: String,
        width: f64,
    },
    PinRoad {
        id: String,
        pinned: bool,
    },
    PreviewRoad {
        id: String,
        points: Vec<[f64; 2]>,
        width: Option<f64>,
        deck: Option<super::Crossing>,
    },
    Road {
        id: String,
        level: Option<String>,
        points: Vec<[f64; 2]>,
        width: Option<f64>,
        deck: Option<super::Crossing>,
    },
    RoadClosure {
        id: String,
        action: crate::ClosureAction,
    },
    GateClosure {
        id: String,
        action: crate::ClosureAction,
    },
    Wall {
        id: String,
        points: [[i32; 2]; 3],
        #[serde(default)]
        openings: Vec<[i32; 2]>,
        #[serde(default = "crate::barrier::default_kit")]
        kit: String,
        top: Option<crate::barrier::Top>,
    },
    FitOpening {
        wall: String,
        at: [i32; 2],
    },
    PreviewWall {
        edit: super::WallEdit,
        #[serde(default)]
        ordered: bool,
    },
    Break {
        id: String,
        part: String,
    },
    Repair {
        id: String,
        part: String,
    },
    RemoveBarrier {
        id: String,
        #[serde(default)]
        line: bool,
    },
    Traffic {
        flows: Vec<traffic::Flow>,
    },
    Convoy {
        lane: usize,
        action: traffic::Control,
    },
    Census {},
    Resident {
        id: crate::people::PersonId,
    },
    LaneDistance {},
    StepCensus {
        ticks: u32,
    },
    ClearMotion {},
    Terrain {
        relief: crate::Relief,
        hydrology: crate::Hydrology,
    },
    SetTime {
        #[serde(deserialize_with = "crate::environment::read_minute")]
        minute: u16,
    },
    SetDayLength {
        #[serde(default, deserialize_with = "crate::environment::read_day")]
        minutes: Option<u16>,
    },
    Hold {
        quantity: crate::Quantity,
        #[serde(default, deserialize_with = "crate::environment::read_share")]
        value: Option<u16>,
    },
    ApplyScript {
        script: crate::Script,
    },
    SaveSlot {
        slot: String,
    },
    LoadSlot {
        slot: String,
    },
    StartWork {},
    Supply {
        plan: traffic::SupplyPlan,
    },
    Restock {
        stock: traffic::Stock,
    },
    Reorder {
        request: usize,
        units: u32,
    },
    OrderGood {
        site: String,
        good: String,
        units: u32,
    },
    SetNeed {
        site: String,
        good: String,
        schedule: Option<traffic::Schedule>,
    },
    Duty {
        resident: crate::people::PersonId,
        on: bool,
    },
    Employ {
        resident: crate::people::PersonId,
        site: String,
        makes: Option<String>,
        instead_of: Option<crate::people::PersonId>,
    },
    Send {
        resident: crate::people::PersonId,
        to: traffic::walk::Place,
    },
    PreviewSend {
        resident: crate::people::PersonId,
        to: traffic::walk::Place,
    },
    OrderWork {
        work: crate::traffic::build::Job,
        #[serde(default)]
        worker: Option<crate::people::PersonId>,
        #[serde(default)]
        takes: Option<crate::barrier::Takes>,
        #[serde(default)]
        from: Option<Vec<String>>,
    },
    CancelWork {
        order: String,
    },
    Group {
        people: Vec<crate::people::PersonId>,
        order: traffic::group::GroupOrder,
    },
    PreviewGroup {
        people: Vec<crate::people::PersonId>,
        order: traffic::group::GroupOrder,
    },
    Groups {},
    PutPerson {
        kind: crate::Kind,
        at: [f64; 2],
    },
    PreviewPut {
        kind: crate::Kind,
        at: [f64; 2],
    },
    RemovePerson {
        resident: crate::people::PersonId,
    },
    Strike {
        resident: crate::people::PersonId,
        target: Option<crate::harm::Target>,
    },
    TakeLoad {
        resident: crate::people::PersonId,
        load: crate::people::PersonId,
    },
    SupplyPlan {},
    CustodyTrace {
        since: Option<u64>,
        limit: Option<usize>,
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
    Sightings {
        #[serde(default)]
        person: Option<crate::people::PersonId>,
        #[serde(default)]
        at: Option<[f64; 2]>,
    },
}

impl<'de> Deserialize<'de> for Action {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (op, route) = d.deserialize_map(Message(PhantomData::<Operation>))?;
        let op = op.map_err(D::Error::custom)?;
        if route.is_some() && !matches!(op, Operation::Forecast { .. } | Operation::Travel { .. }) {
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
            }
            | Operation::Travel {
                speed,
                width,
                height,
            } => {
                let request = Forecast {
                    route: route.ok_or_else(|| D::Error::missing_field("route"))?,
                    speed,
                    width,
                    height,
                };
                if matches!(op, Operation::Travel { .. }) {
                    Self::Travel(request)
                } else {
                    Self::Forecast(request)
                }
            }
            Operation::Step { ticks } => Self::Step { ticks },
            Operation::PreviewSite { edit, ordered } => Self::PreviewSite { edit, ordered },
            Operation::PlaceSite {
                id,
                role,
                center,
                door,
                turn,
            } => Self::PlaceSite {
                id,
                role,
                center,
                door,
                turn,
            },
            Operation::VacateSite { id } => Self::VacateSite { id },
            Operation::RefitSite(edit) => Self::RefitSite(edit),
            Operation::MoveSite {
                id,
                center,
                door,
                turn,
            } => Self::MoveSite {
                id,
                center,
                door,
                turn,
            },
            Operation::UndoLayout {} => Self::UndoLayout {},
            Operation::ConnectSite { id, connected } => Self::ConnectSite { id, connected },
            Operation::RoadWidth { id, width } => Self::RoadWidth { id, width },
            Operation::PreviewRoadWidth { id, width } => Self::PreviewRoadWidth { id, width },
            Operation::PinRoad { id, pinned } => Self::PinRoad { id, pinned },
            Operation::PreviewRoad {
                id,
                points,
                width,
                deck,
            } => Self::PreviewRoad {
                id,
                points,
                width,
                deck,
            },
            Operation::Road {
                id,
                level,
                points,
                width,
                deck,
            } => Self::Road {
                id,
                level,
                points,
                width,
                deck,
            },
            Operation::RoadClosure { id, action } => Self::RoadClosure { id, action },
            Operation::GateClosure { id, action } => Self::GateClosure { id, action },
            Operation::Wall {
                id,
                points,
                openings,
                kit,
                top,
            } => Self::Wall {
                id,
                points,
                openings,
                kit,
                top,
            },
            Operation::FitOpening { wall, at } => Self::FitOpening { wall, at },
            Operation::PreviewWall { edit, ordered } => Self::PreviewWall { edit, ordered },
            Operation::RemoveBarrier { id, line } => Self::RemoveBarrier { id, line },
            Operation::Break { id, part } => Self::Break { id, part },
            Operation::Repair { id, part } => Self::Repair { id, part },
            Operation::Traffic { flows } => Self::Traffic { flows },
            Operation::Convoy { lane, action } => Self::Convoy { lane, action },
            Operation::Census {} => Self::Census {},
            Operation::Sightings { person, at } => Self::Sightings { person, at },
            Operation::Resident { id } => Self::Resident { id },
            Operation::LaneDistance {} => Self::LaneDistance {},
            Operation::StepCensus { ticks } => Self::StepCensus { ticks },
            Operation::ClearMotion {} => Self::ClearMotion {},
            Operation::Terrain { relief, hydrology } => Self::Terrain { relief, hydrology },
            Operation::SetTime { minute } => Self::SetTime { minute },
            Operation::SetDayLength { minutes } => Self::SetDayLength { minutes },
            Operation::Hold { quantity, value } => Self::Hold { quantity, value },
            Operation::ApplyScript { script } => Self::ApplyScript { script },
            Operation::SaveSlot { slot } => Self::SaveSlot { slot },
            Operation::LoadSlot { slot } => Self::LoadSlot { slot },
            Operation::StartWork {} => Self::StartWork {},
            Operation::Supply { plan } => Self::Supply { plan },
            Operation::Restock { stock } => Self::Restock { stock },
            Operation::Reorder { request, units } => Self::Reorder { request, units },
            Operation::OrderGood { site, good, units } => Self::OrderGood { site, good, units },
            Operation::SetNeed {
                site,
                good,
                schedule,
            } => Self::SetNeed {
                site,
                good,
                schedule,
            },
            Operation::Duty { resident, on } => Self::Duty { resident, on },
            Operation::Employ {
                resident,
                site,
                makes,
                instead_of,
            } => Self::Employ {
                resident,
                site,
                makes,
                instead_of,
            },
            Operation::Send { resident, to } => Self::Send { resident, to },
            Operation::PreviewSend { resident, to } => Self::PreviewSend { resident, to },
            Operation::OrderWork {
                work,
                worker,
                takes,
                from,
            } => Self::OrderWork {
                work,
                worker,
                takes,
                from,
            },
            Operation::CancelWork { order } => Self::CancelWork { order },
            Operation::Group { people, order } => Self::Group { people, order },
            Operation::PreviewGroup { people, order } => Self::PreviewGroup { people, order },
            Operation::Groups {} => Self::Groups {},
            Operation::PutPerson { kind, at } => Self::PutPerson { kind, at },
            Operation::PreviewPut { kind, at } => Self::PreviewPut { kind, at },
            Operation::RemovePerson { resident } => Self::RemovePerson { resident },
            Operation::Strike { resident, target } => Self::Strike { resident, target },
            Operation::TakeLoad { resident, load } => Self::TakeLoad { resident, load },
            Operation::SupplyPlan {} => Self::SupplyPlan {},
            Operation::CustodyTrace { since, limit } => Self::CustodyTrace { since, limit },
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

    #[test]
    fn buffered_op_rejects_variant_indices_too() {
        // Scenario commands buffer their nested action before decoding it.
        #[derive(Debug, Deserialize)]
        #[serde(tag = "op", rename_all = "snake_case")]
        enum Scenario {
            Region {
                #[serde(rename = "action")]
                _action: Action,
            },
        }
        let line = r#"{"op":"region","action":{"op":1}}"#;
        let err = serde_json::from_str::<Scenario>(line).unwrap_err();
        assert!(
            err.to_string().contains("expected variant identifier"),
            "{err}"
        );
    }

    // The decoder mirrors Action by hand. Every op the schema advertises
    // must reach it: a missing one fails as an unknown variant.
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
    fn only_envelope_errors_carry_the_input_cursor() {
        let err = serde_json::from_str::<Action>(r#"{"op":"foo"}"#).unwrap_err();
        assert_eq!((err.line(), err.column()), (1, 11));
        for (line, reason) in [
            (r#"{"at":[1,1]}"#, "missing field `op` at line 1 column 12"),
            (r#"{"op":"surface"}"#, "missing field `at`"),
        ] {
            let err = serde_json::from_str::<Action>(line).unwrap_err();
            assert_eq!(err.to_string(), reason);
        }
    }

    #[test]
    fn only_forecast_and_travel_accept_route_in_either_field_order() {
        for line in [
            r#"{"route":{"path":"plot1"},"op":"focus","at":[0,0]}"#,
            r#"{"op":"focus","at":[0,0],"route":{"path":"plot1"}}"#,
            r#"{"op":"pump","route":{"path":"plot1"}}"#,
            r#"{"op":"step","ticks":1,"route":{"path":"plot1"}}"#,
            r#"{"route":{"path":"plot1"},"op":"step","ticks":1}"#,
        ] {
            let err = serde_json::from_str::<Action>(line).unwrap_err();
            assert_eq!(err.to_string(), "unexpected route outside forecast");
        }
    }

    #[test]
    fn malformed_route_reports_the_shape_not_a_json_syntax_error() {
        for (line, reason) in [
            (
                r#"{"op":"forecast","route":123}"#,
                "invalid type: integer `123`, expected a route object with a single key",
            ),
            (
                r#"{"op":"focus","at":[0,0],"route":123}"#,
                "invalid type: integer `123`, expected a route object with a single key",
            ),
            (
                r#"{"op":"forecast","route":{"path":"plot1","path":"plot2"}}"#,
                "invalid value: map, expected map with a single key",
            ),
        ] {
            let err = serde_json::from_str::<Action>(line).unwrap_err();
            assert!(err.to_string().starts_with(reason), "{err}");
        }
    }

    fn check_envelope(op: &str, index: usize) {
        let numeric = format!(r#"{{"op":{index}}}"#);
        let err = serde_json::from_str::<Action>(&numeric).unwrap_err();
        assert!(
            err.to_string().contains("expected variant identifier"),
            "{err}"
        );

        let long = format!(
            r#"{{"op":"{op}","route":{{"points":[{}not_json"#,
            "[1,2],".repeat(4097)
        );
        let err = serde_json::from_str::<Action>(&long).unwrap_err();
        assert_eq!(Action::forecast_limit(&err), Some(Route::LIMIT), "{op}");

        let duplicate = format!(r#"{{"op":"{op}","route":{{"path":"plot1"}},"route":not_json"#);
        let err = serde_json::from_str::<Action>(&duplicate).unwrap_err();
        assert!(
            err.to_string().starts_with("duplicate field `route`"),
            "{op}: {err}"
        );
    }

    #[test]
    fn solo_actions_use_the_bounded_envelope() {
        check_envelope("travel", 9);
        check_envelope("step", 10);
        let travel =
            r#"{"route":{"path":"plot1"},"op":"travel","speed":3,"width":0.3,"height":1.8}"#;
        assert!(matches!(
            serde_json::from_str(travel),
            Ok(Action::Travel(_))
        ));
        assert!(matches!(
            serde_json::from_str(r#"{"op":"step","ticks":7}"#),
            Ok(Action::Step { ticks: 7 })
        ));
    }

    #[test]
    fn traffic_actions_use_the_bounded_envelope() {
        check_envelope("traffic", 11);
        check_envelope("convoy", 12);
        check_envelope("census", 13);
        check_envelope("resident", 14);
        check_envelope("lane_distance", 15);
        check_envelope("step_census", 16);
        check_envelope("clear_motion", 17);
    }

    #[test]
    fn supply_actions_use_the_bounded_envelope() {
        check_envelope("supply", 18);
        check_envelope("restock", 19);
        check_envelope("reorder", 20);
        check_envelope("supply_plan", 21);
        check_envelope("custody_trace", 22);
    }

    #[test]
    fn crossing_forecast_rejects_bad_envelopes_before_the_tail() {
        use super::super::CrossingStream;
        // A retry as Command would reach the invalid JSON instead.
        for (line, reason) in [
            (
                r#"{"op":8,"tail":not_json"#.to_owned(),
                "expected variant identifier",
            ),
            (
                r#"{"op":"forecast","route":{"path":"west"},"route":not_json"#.to_owned(),
                "duplicate field `route`",
            ),
            (
                format!(r#"{{"route":{{"points":[{}not_json"#, "[1,2],".repeat(4097)),
                Route::LIMIT,
            ),
            (
                format!(
                    r#"{{"op":"forecast","route":{{"path":"{}"}},"tail":not_json"#,
                    "x".repeat(65)
                ),
                ID_LIMIT,
            ),
        ] {
            let error = CrossingStream::decode(&line).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }

        let valid =
            r#"{"route":{"path":"west"},"op":"forecast","speed":2,"width":0.8,"height":1.8}"#;
        assert!(matches!(
            CrossingStream::decode(valid),
            Ok(crate::Command::Forecast { .. })
        ));
        assert!(CrossingStream::decode(&format!("{valid} 0")).is_err());
    }
}
