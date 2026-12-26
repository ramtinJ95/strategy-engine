//! A bounded working set over existing Highlands recipes. Baking and explicit
//! save/settle are barriers; focus and pump never wait for the storage worker.
mod bake;
mod decode;
mod harm;
mod large;
mod losses;
mod navigation;
mod physical;
mod protocol;
mod rules;
mod saves;
pub(crate) use saves::Ordered;
mod session;
pub(crate) mod sight;
pub use sight::Viewer;
pub(crate) mod sightings;
mod storage;
#[cfg(feature = "viewer")]
pub(crate) use storage::Overview;
pub(crate) use storage::identity;
#[cfg(feature = "viewer")]
pub(crate) mod view;
mod window;
mod worker;

#[cfg(test)]
thread_local! {
    // Test drivers can choose exact delivery paints without changing the worker.
    pub(crate) static STAGED_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

use crate::state::state;
pub(crate) use bake::Land;
pub use bake::{bake, bake_scene, bake_with_navigation};
pub use losses::{Broke, Fell, Losses, Stands};
pub use navigation::Navigation;
#[cfg(feature = "luau-dispatch")]
pub(crate) use physical::Valley;
pub use physical::{CrossingStream, Forecast, Impact, Probe, Reading, import_crossing};
pub use protocol::{
    Action, Broken, Carried, Change, Crossing, DoorPath, GoodsAhead, NavigationReply, RefitSite,
    RefittedSite, Repaired, Reply, SiteEdit, SitePreview, WallEdit, WallPreview,
};
pub(crate) use protocol::{
    GAVE_WAY, NOTHING_TO_UNDO, SHUT_BY, STALE_READ, WORKER_STOPPED, built_anew, is_system_error,
};
#[cfg(feature = "viewer")]
pub(crate) use saves::Retake;
pub use saves::SlotReport;
pub(crate) use session::Cache;
pub use session::Stream;
use session::{LAYOUT_HISTORY, numbered};
use window::{Area, Baked, Chunk, Key, Resident, Window, check_point, clearance, start};
pub(crate) use window::{SIDE, SURVEY_NEAR_SPAN, SURVEY_TILT, owner};
use worker::Worker;

// The root of a save. What is made is the package, open, and the view.
state!(over Cache {
    kept: prepared, people, harm, played, parted, environment, sightings, edits,
        slot = Default::default(), turned = Default::default(), marks = Default::default(),
        undo_ended = None;
    held: town by worker;
    made: baked, navigation_enabled, patience, held_frames, saves, stood,
        #[cfg(feature = "viewer")] overview, #[cfg(feature = "viewer")] reserved_ids,
        #[cfg(feature = "viewer")] spillway, window, side, revision, focus, pins, wanted,
        published, evicted, discarded, layout, #[cfg(feature = "viewer")] id, source, land,
        digest, persisted, scratch;
    passing: derives, awaited, following, untold, giver, requested;
});
