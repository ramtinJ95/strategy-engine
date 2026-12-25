//! The same command surface is available in-process and over JSON Lines.
mod admission;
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
// Only `wall.rs` tests and the viewer still call this through the root;
// point them at `site::` after the lane merge and drop this line.
#[cfg(any(test, feature = "viewer"))]
pub(crate) use site::check_roof_lift;
pub use terrain::{
    Bank, Bench, CalmReach, Crossing, DeckPlan, Earthwork, Fill, GradeContact, Hydrology, Incline,
    Masonry, NorthSouthBank, PAINTABLE, Paint, Relief, Span, SpanOrientation, Spillway, Step,
    Stroke, Support, Terrace, Water, WaterInput,
};
pub(crate) use world::PlacedSite;
pub use world::{Snapshot, World};
// Sibling modules outside the simulation core still name this as `super::DVec2`.
use glam::DVec2;
use traffic::Traffic;
