//! The same command surface is available in-process and over JSON Lines.
mod admission;
#[doc(hidden)]
pub mod authored;
mod barrier;
pub(crate) mod basis;
mod candidate;
mod closure;
#[cfg(feature = "luau-dispatch")]
mod dispatch;
mod dressing;
mod environment;
mod fingerprint;
mod generate;
mod geometry;
pub mod harm;
pub mod journal;
mod kit;
mod marks;
mod motion;
mod network;
mod people;
mod preview;
pub mod regions;
mod render;
mod roles;
mod routes;
pub mod scenario;
mod script;
mod session;
#[cfg(feature = "viewer")]
mod showcase;
mod sight;
mod sightings;
mod site;
mod slot_store;
#[cfg(feature = "viewer")]
mod sound;
mod spatial;
mod state;
mod support;
mod terrain;
#[cfg(test)]
mod test_alloc;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod test_common;
pub mod traffic;
#[cfg(feature = "viewer")]
pub mod viewer;
mod wall;
mod workers;
mod world;

pub use barrier::{Barrier, Piece, Top};
pub use candidate::{CandidateEdit, CandidateRoute};
pub use closure::{ClosureAction, RoadClosure};
pub use environment::{Environment, Quantity, RainSample, Weather};
pub use fingerprint::Fingerprint;
pub use generate::{
    Cover, Few, Landscape, Recipe, RecipeBridge, RecipeTerrace, RecipeWall, Siting,
};
pub use geometry::{Doorway, Hit};
pub use kit::villagers::Kind;
pub use kit::{Archetype, Bay, Construction, CrownClearance, Finish, Roof};
pub use motion::{Foot, Motion, MotionStatus, Pose, Route, TICK_HZ, Waypoint};
pub use network::RoutePoint;
pub use people::{At, Listed, PersonId};
pub use render::{
    AtlasStats, Camera, Capture, DrawStats, PickCamera, SkyDraws, StaticTriangles, StaticUpload,
    finish_code,
};
pub use roles::Role;
pub use routes::Road;
pub use script::{Rule, Script};
pub use session::{Command, Reply, Session, resident_only};
pub(crate) use session::{Trial, check_step_ticks};
pub use sightings::{Known, Moment, Sighting, Told};
pub use site::{Landmark, Part, Plan, Prop, Side, Site, SiteSupport};
pub(crate) use site::{
    MAX_BAKED_PARCEL, MAX_ID_LEN, MIN_SITE, in_bounds, upright, validate_id, validate_site,
};
pub use terrain::{
    Bank, Bench, CalmReach, Crossing, DeckPlan, Earthwork, Fill, GradeContact, Hydrology, Incline,
    Masonry, NorthSouthBank, PAINTABLE, Paint, Relief, Span, SpanOrientation, Spillway, Step,
    Stroke, Support, Terrace, Water, WaterInput,
};
use traffic::Traffic;
pub(crate) use world::PlacedSite;
pub use world::{Snapshot, World};

#[doc(hidden)]
pub mod cli {
    use serde::{Deserialize, Serialize};
    use std::io::{self, BufRead, Read, Write};
    use std::process::ExitCode;

    #[derive(Serialize)]
    struct ErrorReply<'a> {
        result: &'static str,
        error: &'a str,
    }

    pub enum QuerySource {
        #[cfg(feature = "viewer")]
        Viewer,
        Survey,
        Navigation,
    }

    // Classify unsupported queries even when their arguments are wrong.
    // Navigation accepts custody queries. Keep their original decode errors.
    pub fn resident_query_error(line: &str, e: serde_json::Error, source: QuerySource) -> String {
        let streamed = matches!(source, QuerySource::Survey | QuerySource::Navigation);
        let navigation = matches!(source, QuerySource::Navigation);
        let query = match query_tag(line) {
            Some(Query::Fingerprint) => "fingerprint",
            Some(Query::CustodyTrace) if !navigation => "custody trace",
            Some(Query::CandidateRoute) if streamed => "candidate route",
            Some(Query::CandidateImpact) if streamed => "candidate impact",
            _ => return e.to_string(),
        };
        crate::resident_only(query)
    }

    #[derive(Deserialize)]
    #[serde(field_identifier, rename_all = "snake_case")]
    enum Query {
        Fingerprint,
        CustodyTrace,
        CandidateRoute,
        CandidateImpact,
        #[serde(other)]
        Other,
    }

    impl Query {
        fn named(op: &str) -> Self {
            use serde::de::IntoDeserializer;
            let op: serde::de::value::StrDeserializer<serde::de::value::Error> =
                op.into_deserializer();
            Self::deserialize(op).unwrap_or(Self::Other)
        }
    }

    fn query_tag(line: &str) -> Option<Query> {
        let value: serde_json::Value = serde_json::from_str(line).ok()?;
        let op = match &value {
            serde_json::Value::Object(map) => map.get("op")?.as_str()?,
            serde_json::Value::Array(items) => items.first()?.as_str()?,
            _ => return None,
        };
        Some(Query::named(op))
    }

    // Allow room for CRLF. On overflow retain only the bounded prefix and
    // drain the rest, so one physical line still produces exactly one reply.
    pub fn bounded_records(
        mut input: impl BufRead,
        limit: usize,
    ) -> impl Iterator<Item = io::Result<Vec<u8>>> {
        std::iter::from_fn(move || {
            let mut line = Vec::new();
            match input
                .by_ref()
                .take(limit as u64 + 2)
                .read_until(b'\n', &mut line)
            {
                Ok(0) => None,
                Ok(n) if n > limit && !line.ends_with(b"\n") => {
                    Some(input.skip_until(b'\n').map(|_| line))
                }
                Ok(_) => Some(Ok(line)),
                Err(error) => Some(Err(error)),
            }
        })
    }

    pub fn responses<T>(
        records: impl Iterator<Item = io::Result<T>>,
        mut send: impl FnMut(T, &mut dyn Write) -> Result<serde_json::Result<()>, String>,
    ) -> io::Result<ExitCode> {
        let mut output = io::stdout().lock();
        let mut status = ExitCode::SUCCESS;
        for line in records {
            match send(line?, &mut output) {
                Ok(written) => written?,
                Err(error) => {
                    status = ExitCode::FAILURE;
                    serde_json::to_writer(
                        &mut output,
                        &ErrorReply {
                            result: "error",
                            error: &error,
                        },
                    )?;
                }
            }
            writeln!(output)?;
            output.flush()?;
        }
        Ok(status)
    }
}

#[cfg(test)]
mod cli_tests {
    use crate::authored::authored_records;
    use crate::cli::{QuerySource, resident_query_error};
    use crate::regions;
    use crate::test_alloc::{LIVE, PEAK};

    #[test]
    fn navigation_refuses_resident_candidate_routes() {
        let line = r#"{"op":"candidate_route"}"#;
        let error = serde_json::from_str::<regions::Action>(line).unwrap_err();
        assert_eq!(
            resident_query_error(line, error, QuerySource::Navigation),
            "candidate route unsupported outside a resident session"
        );
    }

    #[test]
    fn oversized_authored_record_does_not_buffer_the_tail() {
        let next = br#"{"op":"describe_authored","revision":"v1"}"#;
        let mut input = vec![b' '; 65536];
        input.extend_from_slice(b"\r\n");
        input.extend_from_slice(next);
        let mut lines = authored_records(input.as_slice());
        LIVE.set(0);
        PEAK.set(0);
        let first = lines.next().unwrap().unwrap();
        assert_eq!(first.len(), 4096 + 2);
        assert!(PEAK.get() < 8192);
        assert_eq!(lines.next().unwrap().unwrap().as_slice(), next);
        assert!(lines.next().is_none());
    }
}
