//! A private, offscreen host for the real viewer. Input enters through egui;
//! named numeric drafts and view controls share the sidebar handler.
//! Only the viewer can commit.
#[cfg(test)]
use super::open;
use super::{BuiltinScene, Input, Mode, Source, Viewer, WINDOW_SIZE};
use crate::render::timestamps::Probes;
use crate::{Camera, DrawStats, Motion, PersonId, TICK_HZ, World, render};
use eframe::{
    egui::{self, Event, Key, Modifiers, PointerButton, Pos2, Rect},
    egui_wgpu,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Pointer {
    Click,
    Hover,
    Press,
    Release,
    RightClick,
    ShiftClick,
    DoubleClick,
}

/// Delivery milestones, observed after ordinary display frames, never by
/// seeking the clock or stepping the simulation outside the viewer.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Milestone {
    /// So much is on the way, of this good or of any.
    Carrying {
        units: u32,
        #[serde(default)]
        good: Option<String>,
    },
    AtDoor {
        agent: PersonId,
        id: String,
    },
    Working {
        id: String,
    },
    Walking {
        agent: PersonId,
    },
    Returning {
        units: usize,
    },
    OnDeck {
        agent: PersonId,
    },
    /// The carrier is out with its load on this road.
    HaulingOn {
        agent: PersonId,
        road: String,
    },
    /// The carrier stands where they were sent, or has no way left.
    Standing {
        agent: PersonId,
    },
    AcrossSeam {
        agents: [PersonId; 2],
    },
    Together {
        agents: [PersonId; 2],
    },
    ReturningOn {
        agents: Vec<PersonId>,
        road: String,
    },
    /// A site went without what it uses up, and still lacks it. Or an order
    /// for work lacks a good that nothing brings.
    Short {
        id: String,
    },
    /// It had all it uses up the last time.
    Fed {
        id: String,
    },
    /// The valley was told where this person was seen.
    Reported {
        person: PersonId,
    },
    Shortage,
    Complete,
    /// The script in force has been at the news of a tick for this long. Only
    /// after `window_pace`.
    Hearing {
        ms: u64,
    },
    /// It is through.
    Heard,
    /// An order for work is in this phase, as the trace names it.
    Work {
        order: String,
        phase: String,
    },
    /// They fell, and lie there.
    Fallen {
        agent: PersonId,
    },
    /// A part of the site was hit and stands.
    Harmed {
        id: String,
    },
    /// Such a part of it does not stand any more.
    Broken {
        id: String,
        part: String,
    },
}

impl Milestone {
    fn reached(&self, survey: &super::survey::Survey) -> Result<bool, String> {
        use crate::traffic::TrafficStatus;
        use glam::Vec3Swizzles;
        let cache = &survey.live.cache;
        if let Self::Reported { person } = self {
            let told = cache.told(None, None)?;
            return Ok(told.sightings.iter().any(|s| s.who == *person));
        }
        let t = cache.delivery().ok_or("wait_for requires a delivery")?;
        let seat = |id: &PersonId| {
            t.seat(id)
                .ok_or_else(|| format!("{id} has no work in this delivery"))
        };
        let agent =
            |id: &PersonId| -> Result<_, String> { Ok(t.agents[seat(id)?].at().map(|p| p.xz())) };
        let on = |i: &PersonId, road: &String| -> Result<bool, String> {
            let line = survey.live.roads.lines.get(road).ok_or("unknown road")?;
            Ok(agent(i)?.is_some_and(|p| crate::routes::closest(p, line).distance(p) < 0.25))
        };
        Ok(match self {
            Self::Carrying { units, good } => t.carried(good.as_deref()) >= *units,
            Self::AtDoor { agent: i, id } => {
                let (door, outside) = cache
                    .loaded_site(id)
                    .and_then(|s| s.entrance())
                    .ok_or("door not loaded")?;
                agent(i)?.is_some_and(|at| {
                    let along = (at - door).dot(outside - door) / door.distance_squared(outside);
                    (0.1..0.9).contains(&along) && at.distance(door.lerp(outside, along)) < 0.1
                })
            }
            Self::Working { id } => t.supply.as_ref().is_some_and(|s| {
                s.production
                    .iter()
                    .any(|job| job.process.site == *id && job.due().is_some())
            }),
            Self::Walking { agent: i } => {
                t.agents[seat(i)?].state == crate::traffic::State::Walking
            }
            Self::Returning { units } => t.census().returning >= *units,
            Self::OnDeck { agent: i } => agent(i)?.is_some_and(|at| cache.on_deck(at)),
            Self::AcrossSeam { agents: [a, b] } | Self::Together { agents: [a, b] } => {
                let side = survey.status.as_ref().ok_or("map not ready")?.side;
                agent(a)?.zip(agent(b)?).is_some_and(|(a, b)| {
                    (crate::regions::owner(side, a) != crate::regions::owner(side, b))
                        == matches!(self, Self::AcrossSeam { .. })
                })
            }
            Self::HaulingOn { agent: i, road } => !t.resident(seat(i)?)?.returning && on(i, road)?,
            Self::ReturningOn { agents, road } => {
                let mut together = !agents.is_empty();
                for i in agents {
                    together &= t.resident(seat(i)?)?.returning && on(i, road)?;
                }
                together
            }
            Self::Standing { agent: i } => (t.agents[seat(i)?].walk.as_ref())
                .is_some_and(|w| w.phase == crate::traffic::walk::Phase::Stands),
            Self::Short { id } => {
                let ended = |b: &crate::traffic::Supply, r| {
                    let row = b.waits_for(t, r);
                    row.is_some_and(|row| row.cause == crate::traffic::needs::Cause::NothingComing)
                };
                let gathers = crate::traffic::build::Phase::Gathers;
                let work = t
                    .builds()
                    .iter()
                    .find(|b| b.id == *id && b.phase == gathers);
                let mut orders = work.iter().flat_map(|b| &b.requests);
                (t.supply.as_ref())
                    .is_some_and(|b| b.uses(id).any(|u| u.short) || orders.any(|&r| ended(b, r)))
            }
            Self::Fed { id } => t.supply.as_ref().is_some_and(|b| {
                let mut uses = b.uses(id).peekable();
                uses.peek().is_some() && uses.all(|u| u.need.met != 0 && !u.need.lacked)
            }),
            Self::Reported { .. } => unreachable!("answered without a delivery"),
            Self::Shortage => t.status == TrafficStatus::Shortage,
            Self::Complete => t.status == TrafficStatus::Complete,
            Self::Hearing { ms } => {
                (cache.hearing_for()).is_some_and(|t| t.as_millis() >= u128::from(*ms))
            }
            Self::Heard => cache.hearing_for().is_none(),
            Self::Work { order, phase } => {
                let build = t.builds().iter().find(|b| b.id == *order);
                build
                    .ok_or_else(|| format!("no order {order}"))?
                    .phase
                    .name()
                    == phase
            }
            Self::Fallen { agent: i } => t.agents[seat(i)?].fallen.is_some(),
            Self::Harmed { id } => cache.harmed().any(|h| h.site == id),
            Self::Broken { id, part } => {
                // Its region is read anew once something breaks there.
                (cache.loaded_site(id)).is_some_and(|s| !s.standing_parts().contains(&&**part))
            }
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Show another built-in scene without advancing any clock. A kit
    /// comparison is built before the reply.
    Scene { scene: BuiltinScene },
    /// Apply one view control to the shown scene through the sidebar's handler.
    /// A refusal appears as editor_error and leaves the scene unchanged.
    Control(super::Control),
    /// Begin a fresh CPU recording without repainting.
    ProfileStart {},
    /// Read retained paints with a serial greater than after (default zero).
    ProfileRead {
        #[serde(default)]
        after: u64,
    },
    /// Freeze the current recording for later reads.
    ProfileStop {},
    /// Read the last frame without advancing time.
    Observe {},
    /// Full inspection, even under --compact. Never repaints or advances.
    Inspect {},
    /// Ask what a person or a tower's lookout sees now: one point, for
    /// someone standing there or at a height above sea level in metres, or
    /// without `at` all the ground and everyone in reach. Never repaints or
    /// advances. The overlay and this get the same answer.
    Sight {
        viewer: crate::regions::Viewer,
        at: Option<[f64; 2]>,
        height: Option<f64>,
    },
    /// The last known place of everyone the valley was told of, newest first:
    /// when they were seen and by whom, when it was told, and how old that
    /// is. With a person, what they have seen and not told yet. `at` also
    /// asks whether that ground was told of. Never repaints or advances.
    Sightings {
        person: Option<PersonId>,
        at: Option<[f64; 2]>,
    },
    /// Read GPU probe support, pressure and errors, the GPU time of each scene
    /// pass and how many frames were drawn, without painting or waiting.
    GpuStatus {},
    /// Compare resident work and the walkers in the displayed scene without repainting.
    ReplayState {},
    /// Primary click on the one control (button, toggle, dropdown,
    /// selectable row or clickable heading) named exactly this, scrolled into
    /// view if its panel has clipped it. A control is named by its own text,
    /// else by the label beside it. Read-only text never matches.
    Click { label: String },
    /// Set the one slider or number field named exactly this, as a player
    /// typing the value would. It clamps the value to its range and step.
    Set { label: String, value: f64 },
    /// Type text into the field that has the keyboard, as after a click on
    /// it. `Cmd+A` selects what it holds first.
    Type { text: String },
    /// Set the valley controls of a resident river plan or the streamed
    /// valley by value. Omitted values keep their draft; use Preview valley
    /// and Commit valley to solve and publish as usual.
    StageValley {
        seed: Option<u32>,
        peak: Option<f32>,
        half_pass: Option<u8>,
        /// Landscape age as hillslope creep in m², 0..16.
        age: Option<f32>,
        /// Direct runoff in mm/day, the same on every square metre.
        runoff_mm_day: Option<u16>,
        /// Rain in mm/day instead: soil from slope and landscape age soaks
        /// part of it. Stage at most one of the two.
        rainfall_mm_day: Option<u16>,
        release_lps: Option<u32>,
        /// One brush stroke on the draft, as the panel's Paint button.
        paint: Option<crate::Stroke>,
    },
    /// A key press and release (e.g. Space, N, L, F4, Home, Cmd+Z or Ctrl+Z).
    /// Hold for up to 1200 frames for continuous input like WASD or Q/E.
    Key {
        key: String,
        #[serde(default)]
        hold: u32,
    },
    /// One pointer step in full-window pixels. Press, hover, key and
    /// release can exercise a gesture across multiple frames.
    Pointer { at: [f32; 2], action: Pointer },
    /// Project a ground point in metres or an offset from a named site
    /// (including the latest vacancy), then send real pointer events.
    WorldPointer {
        id: Option<String>,
        #[serde(default)]
        at: [f64; 2],
        action: Pointer,
    },
    /// Click the survey overview at world coordinates in metres.
    ClickMap { at: [f32; 2] },
    /// Play to a delivery milestone, failing on pause or a missed deadline.
    WaitFor { until: Milestone, max_frames: u32 },
    /// Inject a primary-button drag in full-window pixel coordinates.
    /// Use identical endpoints for a click.
    Drag { from: [f32; 2], to: [f32; 2] },
    /// Scroll the sidebar or zoom the scene at a window pixel.
    Scroll { at: [f32; 2], delta: f32 },
    /// Run 1..1200 frames at the configured virtual display rate.
    Advance { frames: u32 },
    /// Let a frame wait no longer than a window's does. For a script the clock
    /// then stands until it is through, and the view goes on; streamed land,
    /// route checks and sight show on a later frame, once they are there. At
    /// first each frame waits for all of it, so that a trace plays the same on
    /// any machine. With `frames` it does with a hold in it too: the clock
    /// stands for that many frames, up to 1200, however fast the script is,
    /// and all else is waited for.
    WindowPace {
        on: bool,
        #[serde(default)]
        frames: u32,
    },
    /// Wait for a resident valley solve or the survey camera and region queue.
    Settle {},
    /// Read back the entire composited UI as a base64 PNG.
    Capture {},
    /// Run the next seconds, as advance does, and reply with what is heard
    /// meanwhile as a base64 WAV file.
    Listen {
        #[schemars(range(min = 0.1, max = 60))]
        seconds: f64,
    },
}

impl Action {
    pub fn schema() -> schemars::Schema {
        let mut generator = schemars::SchemaGenerator::default();
        generator.subschema_for::<Reply>();
        generator.root_schema_for::<Self>()
    }
}

#[derive(Serialize, JsonSchema)]
#[schemars(rename = "ProfileReply")]
#[serde(tag = "result", rename_all = "snake_case")]
#[expect(clippy::large_enum_variant, reason = "do not box every ordinary frame")]
pub enum Reply<'a> {
    ProfileStart {
        serial: u64,
    },
    ProfileRead {
        overrun: u64,
        /// Initial geometry in bytes: terrain, ribbons and sites (survey: fixed base only).
        /// Not a paint delta; not changed by later edits or recording restarts.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schemars(extend("type" = "integer"))]
        initial_geometry_bytes: Option<u64>,
        #[schemars(with = "Vec<super::recording::Sample>")]
        samples: super::recording::Samples<'a>,
        #[serde(skip_serializing_if = "Option::is_none")]
        gpu: Option<&'a Probes>,
    },
    ProfileStop {
        serial: u64,
    },
    #[serde(untagged)]
    #[schemars(skip)]
    Frame(Frame<'a>),
}

impl<'a> Reply<'a> {
    pub(crate) fn profile_read(
        recording: &'a super::recording::Recorder,
        probes: &'a Probes,
        after: u64,
    ) -> Self {
        Self::ProfileRead {
            overrun: recording.overrun,
            initial_geometry_bytes: recording.initial_geometry_bytes,
            samples: recording.read(after),
            gpu: (!matches!(probes, Probes::Disabled)).then_some(probes),
        }
    }
}

#[derive(Serialize)]
pub struct Frame<'a> {
    #[serde(flatten)]
    view: View<'a>,
    motion: Option<&'a Motion>,
    traffic: Option<&'a crate::traffic::Traffic>,
    comparison: Option<&'a super::comparison::Comparison>,
    #[serde(skip_serializing_if = "Option::is_none")]
    world: Option<&'a World>,
}

#[derive(Serialize)]
struct ReplayState<'a> {
    fingerprint: crate::Fingerprint,
    stock: Option<&'a [crate::traffic::Stock]>,
    walkers: usize,
}

#[derive(Serialize)]
struct View<'a> {
    result: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    scene: Option<BuiltinScene>,
    /// The scene being built; `scene` waits parked meanwhile.
    #[serde(skip_serializing_if = "Option::is_none")]
    opening: Option<BuiltinScene>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drawer: Option<super::Drawer>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    interface_hidden: bool,
    backend: &'a str,
    size: [u32; 2],
    frame: u64,
    viewport: [[f32; 2]; 2],
    camera: Option<Camera>,
    #[serde(skip_serializing_if = "Option::is_none")]
    regions: Option<&'a crate::regions::view::Status>,
    #[serde(skip_serializing_if = "Option::is_none")]
    roads: Option<&'a crate::regions::view::Roads>,
    selected: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hovered: Option<&'a str>,
    cutaway: Option<&'a str>,
    /// Presentation effects the shown scene has switched off.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    effects_off: Vec<crate::render::Effect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    heatmap: Option<super::heatmap::Summary>,
    /// What the shown person or tower sees, while the overlay is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    sight: Option<super::survey::Shown<'a>>,
    /// The answer to a `sight` question.
    #[serde(skip_serializing_if = "Option::is_none")]
    sees: Option<serde_json::Value>,
    /// The answer to a `sightings` question.
    #[serde(skip_serializing_if = "Option::is_none")]
    sightings: Option<crate::Told>,
    /// Whether the ground is shaded by who has told of it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    reports: bool,
    /// The valley brush while its Paint section is open: where a stroke
    /// would land, drawn on the ground as its footprint.
    #[serde(skip_serializing_if = "Option::is_none")]
    brush: Option<&'a crate::Stroke>,
    /// The shown scene's civil minute.
    minute: u16,
    /// Its clock, light and air, and which of them are held.
    environment: crate::environment::Report,
    /// The sound switches, where it plays, and how loud each source is where
    /// the camera looks.
    sound: super::sound::Report,
    playing: bool,
    /// Ticks played for each tick of display time.
    speed: u32,
    /// The picked carrier of the live valley's delivery.
    #[serde(skip_serializing_if = "Option::is_none")]
    carrier: Option<super::survey::Picked<'a>>,
    /// Whom the player chose for one order.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    chosen: &'a [crate::PersonId],
    /// Who the list says cannot follow the last order to several people.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    refused: &'a [crate::traffic::group::Refused],
    /// Whether the notice of who left their group was not read yet.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    parted_unread: bool,
    /// Who left which work, until the player has read it.
    left_work: Vec<super::survey::LeftWork>,
    /// The live valley's groups, with who left which work and what waits.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    groups: Vec<crate::traffic::group::Group>,
    /// Who lives and works in the live valley's selected building.
    #[serde(skip_serializing_if = "Option::is_none")]
    household: Option<super::survey::Household>,
    /// The live valley's census, on inspect: everyone, their home, their
    /// work and where they are. Whoever has no work is not walked.
    #[serde(skip_serializing_if = "Option::is_none")]
    people: Option<Vec<crate::Listed>>,
    profiler: bool,
    /// What went wrong, with ids as commands take them.
    editor_error: Option<&'a str>,
    /// The same as the live valley's player reads it, with names.
    #[serde(skip_serializing_if = "Option::is_none")]
    refusal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved: Option<&'a super::editor::Saved>,
    /// The live valley's last save or load, and the plan it runs on.
    #[serde(skip_serializing_if = "Option::is_none")]
    slot: Option<&'a super::survey::SlotOutcome>,
    /// The live valley's crew rule, and the last script it refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    script: Option<super::survey::ScriptState<'a>>,
    /// What the live valley's sites were to use up and did not have.
    #[serde(skip_serializing_if = "Option::is_none")]
    unmet: Option<super::survey::Unmet<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recipe: Option<crate::Recipe>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valley: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    copied_text: Option<&'a str>,
    labels: &'a [(String, [f32; 2])],
    stats: DrawStats,
    /// Mean solved surface speed over the resident water, in m/s, as
    /// uploaded to the renderer. Zero leaves the surface clock stopped.
    surface_current_mps: f32,
    /// Resident rotor pieces (waterwheels) that the uploaded water turns.
    turning_pieces: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu: Option<&'a Probes>,
    /// GPU time per scene pass, on `gpu_status` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    passes: Option<crate::render::timestamps::GpuPasses>,
    /// How many frames were drawn since the viewer opened, on `gpu_status` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    drawn: Option<u64>,
    /// The scene's samples per pixel and why it runs fewer than 8, on
    /// `gpu_status` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    msaa: Option<crate::render::Multisample>,
    #[serde(skip_serializing_if = "Option::is_none")]
    replay_state: Option<ReplayState<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    png_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wav_base64: Option<String>,
}

impl Frame<'_> {
    /// Project the borrowed frame directly. No full traffic JSON, copied
    /// route points, world snapshot or second paint.
    pub fn compact(&self) -> impl Serialize + '_ {
        #[derive(Serialize)]
        struct Walker<'a> {
            tick: u64,
            position: glam::DVec3,
            #[serde(skip_serializing_if = "Option::is_none")]
            level: Option<&'a str>,
            distance: f64,
            #[serde(flatten)]
            status: &'a crate::MotionStatus,
        }
        #[derive(Serialize)]
        struct Summary<'a> {
            #[serde(flatten)]
            view: &'a View<'a>,
            #[serde(skip_serializing_if = "Option::is_none")]
            site_count: Option<usize>,
            #[serde(skip_serializing_if = "Option::is_none")]
            road_count: Option<usize>,
            selected_site: Option<&'a crate::Site>,
            pinned: bool,
            motion: Option<Walker<'a>>,
            census: Option<crate::traffic::Census>,
        }
        Summary {
            view: &self.view,
            site_count: self.world.map(|w| w.sites.len()),
            road_count: self.world.map(|w| w.roads.len()),
            selected_site: self
                .view
                .selected
                .and_then(|id| self.world?.sites.get(id))
                .map(|s| &s.plan),
            pinned: self.comparison.is_some(),
            motion: self.motion.map(|m| Walker {
                tick: m.tick,
                position: m.position,
                level: m.level.as_deref(),
                distance: m.distance,
                status: &m.status,
            }),
            census: self.traffic.map(crate::traffic::Traffic::census),
        }
    }
}

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// How long settling may take before what it waits for counts as lost. It
/// returns as soon as all is ready; one unoptimised route check can take
/// 8 seconds on a free machine, and more beside other work.
const SETTLE: std::time::Duration = std::time::Duration::from_secs(60);
const SAMPLE_RATE: u32 = 48_000;
const RATE_ERROR: &str = "STRATEGY_DRIVE_HZ must be an integer in 4..=1000";
const SIZE_ERROR: &str =
    "STRATEGY_DRIVE_SIZE must be WxH with width 790..=2560 and height 590..=1440";

fn drive_size(value: &str) -> Result<[u32; 2], &'static str> {
    let (w, h) = value.split_once('x').ok_or(SIZE_ERROR)?;
    let dimension = |s: &str| {
        if s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(SIZE_ERROR);
        }
        s.parse::<u32>().map_err(|_| SIZE_ERROR)
    };
    let (w, h) = (dimension(w)?, dimension(h)?);
    let [min_w, min_h] = super::MIN_WINDOW_SIZE;
    if !(min_w..=2560).contains(&w) || !(min_h..=1440).contains(&h) {
        return Err(SIZE_ERROR);
    }
    Ok([w, h])
}

// Only the driver advances time. egui needs seconds; playback uses the
// original frame fraction, including when play starts between ticks.
#[derive(Clone, Copy)]
pub(super) struct DisplayTime {
    frame: u64,
    hz: u32,
}

impl DisplayTime {
    fn advance(&mut self) {
        self.frame += 1;
    }

    pub(super) fn seconds(self) -> f64 {
        self.frame as f64 / f64::from(self.hz)
    }

    pub(super) fn ticks_since(self, origin: Self) -> u64 {
        debug_assert_eq!(origin.hz, self.hz);
        (self.frame - origin.frame) * u64::from(TICK_HZ) / u64::from(self.hz)
    }
}

pub struct Driver {
    viewer: Viewer,
    ctx: egui::Context,
    output: wgpu::Texture,
    in_flight: arrayvec::ArrayVec<wgpu::SubmissionIndex, 3>,
    probes: Probes,
    initial_geometry_bytes: u64,
    clock: DisplayTime,
    viewport: Rect,
    labels: Vec<(String, [f32; 2])>,
    /// Controls from egui's accessibility tree, for click and set.
    controls: Vec<Widget>,
    copied: Option<String>,
    /// What a listener would hear, and the samples kept while one listens.
    mix: crate::sound::Mix,
    heard: Option<Vec<f32>>,
    /// Draw every frame, not only the one an action replies with.
    every_frame: bool,
    /// How many frames were drawn.
    drawn: u64,
    /// Between the frames of an action: lay each out, draw none.
    holding: bool,
    /// The interface of a frame that was laid out and not drawn.
    held: Option<Laid>,
    /// Textures that frame was the last to use.
    freed: Vec<egui::TextureId>,
}

struct Laid {
    jobs: Vec<egui::ClippedPrimitive>,
    screen: egui_wgpu::ScreenDescriptor,
}

/// What an action leaves for its reply.
enum Answer {
    ProfileStart,
    ProfileRead(u64),
    ProfileStop,
    Frame(Box<Extras>),
}

#[derive(Default)]
struct Extras {
    inspect: bool,
    png_base64: Option<String>,
    wav_base64: Option<String>,
    sees: Option<serde_json::Value>,
    sightings: Option<crate::Told>,
    gpu: bool,
    replay_state: bool,
}

/// `every` draws each frame that the driver lays out.
const DRAW_ERROR: &str = "STRATEGY_DRIVE_DRAW must be replies or every";

impl Driver {
    /// STRATEGY_DRIVE_HZ and STRATEGY_DRIVE_SIZE override the virtual display.
    pub fn new(scene: Option<&Path>) -> Result<Self, String> {
        Self::from_input(Input::Scene(scene))
    }

    pub fn from_input(input: Input<'_>) -> Result<Self, String> {
        let hz = match std::env::var("STRATEGY_DRIVE_HZ") {
            Ok(value) => value.parse().map_err(|_| RATE_ERROR)?,
            Err(std::env::VarError::NotPresent) => TICK_HZ,
            Err(_) => return Err(RATE_ERROR.into()),
        };
        Self::open(input, hz)
    }

    /// Override the virtual rate, still respecting the requested size and probes.
    pub fn at_rate(scene: Option<&Path>, hz: u32) -> Result<Self, String> {
        Self::open(Input::Scene(scene), hz)
    }

    fn open(input: Input<'_>, hz: u32) -> Result<Self, String> {
        // Below 4 Hz a single frame could trigger the >15-tick stall pause.
        if !(4..=1000).contains(&hz) {
            return Err(RATE_ERROR.into());
        }
        let size = match std::env::var("STRATEGY_DRIVE_SIZE") {
            Ok(value) => drive_size(&value)?,
            Err(std::env::VarError::NotPresent) => WINDOW_SIZE,
            Err(_) => return Err(SIZE_ERROR.into()),
        };
        let probes = Probes::requested()?;
        Self::with_size(input.open()?, hz, probes, size)
    }

    #[cfg(test)]
    fn from_source(source: Source, hz: u32, probe_gpu: bool) -> Result<Self, String> {
        Self::with_size(source, hz, probe_gpu, WINDOW_SIZE)
    }

    fn with_size(source: Source, hz: u32, probe_gpu: bool, size: [u32; 2]) -> Result<Self, String> {
        let (renderer, probes) = Probes::open(probe_gpu)?;
        Self::with_renderer(source, hz, renderer, probes, size)
    }

    fn with_renderer(
        source: Source,
        hz: u32,
        renderer: render::Renderer,
        probes: Probes,
        size: [u32; 2],
    ) -> Result<Self, String> {
        let registry = egui_wgpu::Renderer::new(&renderer.device, FORMAT, Default::default());
        let output = render::texture(
            &renderer.device,
            "offscreen viewer",
            size,
            FORMAT,
            1,
            wgpu::TextureUsages::COPY_SRC,
        );
        let every_frame = match std::env::var("STRATEGY_DRIVE_DRAW").as_deref() {
            Ok("every") => true,
            Ok("replies") | Err(std::env::VarError::NotPresent) => false,
            _ => return Err(DRAW_ERROR.into()),
        };
        let ctx = egui::Context::default();
        ctx.set_theme(egui::Theme::Dark);
        // The driver finds controls the way assistive technology does.
        ctx.enable_accesskit();
        let mut driver = Self {
            viewer: Viewer::new(
                source,
                renderer,
                std::sync::Arc::new(egui::epaint::mutex::RwLock::new(registry)),
                size[0].max(size[1]),
                super::scenes::Host::Driver,
            )?,
            ctx,
            output,
            in_flight: Default::default(),
            probes,
            initial_geometry_bytes: 0,
            clock: DisplayTime { frame: 0, hz },
            viewport: Rect::NOTHING,
            labels: Vec::new(),
            controls: Vec::new(),
            copied: None,
            mix: crate::sound::Mix::new(SAMPLE_RATE),
            heard: None,
            every_frame,
            drawn: 0,
            holding: false,
            held: None,
            freed: Vec::new(),
        };
        // Establish layout and hit regions before accepting the first click.
        driver.viewer.profiler = super::Profiler::scripted();
        driver.paint(vec![])?;
        // The first survey paint can already publish a streamed page.
        // Only its fixed base belongs to the initial geometry.
        driver.initial_geometry_bytes = match &driver.viewer.mode {
            Mode::Survey(s) => s.fixed_geometry_bytes(),
            Mode::Edit(_) => driver.viewer.stats.last_upload.geometry_bytes(),
        };
        driver.paint(vec![])?;
        if driver.viewer.scene() == Some(BuiltinScene::Valley) {
            // Do not charge streaming time to the opening delivery.
            let deadline = std::time::Instant::now() + SETTLE;
            driver.holding = !every_frame;
            while let Mode::Survey(s) = &mut driver.viewer.mode
                && !s.ready()
            {
                if std::time::Instant::now() >= deadline {
                    return Err(format!(
                        "valley did not settle within {} seconds",
                        SETTLE.as_secs()
                    ));
                }
                s.stage(deadline)?;
                driver.paint(vec![])?;
            }
            driver.holding = false;
            driver.paint(vec![])?;
        }
        Ok(driver)
    }

    /// Wait for a comparison being built or a save being loaded, if any.
    fn finish_waiting(&mut self) -> Result<(), String> {
        const WAIT: std::time::Duration = std::time::Duration::from_secs(120);
        self.viewer.poll(WAIT)?;
        (self.viewer.gate()).map_err(|_| format!("still not ready after {} s", WAIT.as_secs()))
    }

    /// Wait for a script being checked, so that it takes over on the tick
    /// it was asked for.
    fn finish_script(&mut self) {
        if let Mode::Survey(s) = &mut self.viewer.mode {
            s.poll_script(std::time::Duration::from_secs(20));
        }
    }

    #[cfg(test)]
    fn frame(&mut self, action: Action) -> Result<Frame<'_>, String> {
        let Reply::Frame(frame) = self.execute(action)? else {
            panic!("expected frame")
        };
        Ok(frame)
    }

    fn size(&self) -> [u32; 2] {
        [self.output.width(), self.output.height()]
    }

    /// Take the action, then draw the frame it ends on. The frames before that
    /// are stepped and laid out alike, and drawn only if every frame is.
    pub fn execute(&mut self, action: Action) -> Result<Reply<'_>, String> {
        self.holding = !self.every_frame;
        let answer = self.act(action);
        self.holding = false;
        self.present()?;
        let serial = self.viewer.recording.serial;
        match answer? {
            Answer::ProfileStart => Ok(Reply::ProfileStart { serial }),
            Answer::ProfileRead(after) => Ok(Reply::profile_read(
                &self.viewer.recording,
                &self.probes,
                after,
            )),
            Answer::ProfileStop => Ok(Reply::ProfileStop { serial }),
            Answer::Frame(extras) => self.reply(*extras),
        }
    }

    fn act(&mut self, action: Action) -> Result<Answer, String> {
        let inspect = matches!(action, Action::Inspect {});
        self.copied = None;
        let size = self.size();
        let scale = self.ctx.zoom_factor();
        let point = |p| pixel(p, size).map(|pos| pos / scale);
        let mut png_base64 = None;
        let mut wav_base64 = None;
        let mut sees = None;
        let mut sightings = None;
        let mut gpu = false;
        let mut replay_state = false;
        match action {
            Action::ProfileStart {} => {
                self.viewer.recording.start(std::time::Instant::now);
                self.viewer.recording.initial_geometry_bytes = Some(self.initial_geometry_bytes);
                if let Mode::Survey(s) = &self.viewer.mode {
                    // The initial survey layout is established before accepting actions.
                    self.viewer
                        .recording
                        .start_survey(s.status.as_ref().expect("survey layout painted"));
                }
                return Ok(Answer::ProfileStart);
            }
            Action::ProfileRead { after } => return Ok(Answer::ProfileRead(after)),
            Action::ProfileStop {} => {
                self.viewer.recording.stop();
                return Ok(Answer::ProfileStop);
            }
            Action::Scene { scene } => {
                self.viewer.select_scene(scene)?;
                self.finish_waiting()?;
                self.paint(vec![])?;
            }
            Action::Control(control) => {
                self.viewer.control(control)?;
                self.finish_script();
                // Like any input, reply with the pass that shows its effect.
                self.input(vec![])?;
            }
            Action::Observe {} | Action::Inspect {} => {}
            Action::WindowPace { on, frames } => {
                if frames > if on { 1200 } else { 0 } {
                    return Err("window_pace requires 0..1200 frames, and none when off".into());
                }
                let Mode::Survey(s) = &mut self.viewer.mode else {
                    return Err("window_pace requires the live valley".into());
                };
                s.patience = on.then_some(super::scenes::FRAME_WAIT);
                s.held_frames = frames;
            }
            Action::Sight { viewer, at, height } => {
                let Mode::Survey(s) = &mut self.viewer.mode else {
                    return Err("sight requires the live valley".into());
                };
                sees = Some(s.ask_sight(&viewer, at, height)?);
            }
            Action::Sightings { person, at } => {
                let Mode::Survey(s) = &self.viewer.mode else {
                    return Err("sightings requires the live valley".into());
                };
                sightings = Some(s.live.cache.told(person.as_ref(), at)?);
            }
            Action::GpuStatus {} => gpu = true,
            Action::ReplayState {} => replay_state = true,
            Action::Settle {} => {
                self.finish_waiting()?;
                // New streamed land bakes off the frame thread; take it first.
                if let Mode::Survey(s) = &mut self.viewer.mode {
                    let wait = std::time::Duration::from_secs(120);
                    s.poll_valley(&self.viewer.renderer, wait);
                }
                self.finish_script();
                let deadline = std::time::Instant::now() + SETTLE;
                loop {
                    if let Mode::Edit(w) = &mut self.viewer.mode
                        && w.editor.valley.is_some()
                    {
                        w.poll_valley(SETTLE)?;
                        self.advance(1)?;
                        break;
                    }
                    let Mode::Survey(s) = &mut self.viewer.mode else {
                        return Err("settle requires a survey or resident river plan".into());
                    };
                    s.stage(deadline)?;
                    // A wheel event at the current virtual timestamp can
                    // have zero delta until egui sees a positive timestep.
                    self.advance(1)?;
                    if matches!(&self.viewer.mode, Mode::Survey(s) if s.ready()) {
                        // The sidebar and pointer see newly published pages
                        // on the next paint. A held tool can start a fresh
                        // preview there (e.g. after Shift-click).
                        if self.viewer.scene().is_some() {
                            self.paint(vec![])?;
                        }
                        if matches!(&self.viewer.mode, Mode::Survey(s) if s.ready()) {
                            break;
                        }
                    }
                    if std::time::Instant::now() >= deadline {
                        return Err(format!(
                            "survey did not settle within {} seconds",
                            SETTLE.as_secs()
                        ));
                    }
                }
            }
            Action::Capture {} => {
                if self.viewer.off_tick() {
                    self.viewer.at_tick = true;
                    self.viewer.recording.aside = true;
                    let painted = self.paint(vec![]);
                    self.viewer.at_tick = false;
                    self.viewer.recording.aside = false;
                    painted?;
                }
                self.present()?;
                png_base64 = Some(self.viewer.renderer.png_base64(&self.output)?);
            }
            Action::StageValley {
                seed,
                peak,
                half_pass,
                age,
                runoff_mm_day,
                rainfall_mm_day,
                release_lps,
                paint,
            } => {
                if runoff_mm_day.is_some() && rainfall_mm_day.is_some() {
                    return Err("stage runoff_mm_day or rainfall_mm_day, not both".into());
                }
                let draft = super::valley::Draft {
                    seed,
                    peak,
                    half_pass,
                    age,
                    runoff_mm_day,
                    rainfall_mm_day,
                    release_lps,
                    paint,
                };
                self.viewer.gate()?;
                match &mut self.viewer.mode {
                    Mode::Edit(w) => w.stage_valley(draft)?,
                    Mode::Survey(s) => s.stage_valley(draft)?,
                }
                self.paint(vec![])?;
            }
            Action::Click { label } => {
                let point = self.control(&label, |w| !w.numeric())?.rect.center();
                self.drag(point, point)?;
            }
            Action::Type { text } => {
                if !self.ctx.text_edit_focused() {
                    return Err("type requires a focused text field".into());
                }
                self.input(vec![Event::Text(text)])?;
            }
            Action::Set { label, value } => {
                if !value.is_finite() {
                    return Err("set requires a finite value".into());
                }
                let node = self.control(&label, |w| w.numeric())?.node;
                self.input(vec![set_value(node, value)])?;
            }
            Action::WorldPointer { id, at, action } => {
                let Mode::Survey(s) = &self.viewer.mode else {
                    return Err("world_pointer requires a survey".into());
                };
                let camera = s.displayed.ok_or("no camera")?;
                let mut world = glam::DVec2::from(at);
                let mut lift = 0.;
                if let Some(id) = id {
                    if let Some(site) = s.live.cache.loaded_site(&id) {
                        world += site.center;
                        lift = site.dressing().map_or(2., |prop| prop.top() - 0.3);
                    } else if let Some(v) = s.live.roads.vacancy.as_ref().filter(|v| v.id == id) {
                        world += glam::DVec2::from(v.center);
                    } else {
                        return Err(format!("site not loaded: {id}"));
                    }
                }
                let Some((_, Some(y))) = s.live.cache.ground_line(&[world], lift).pop() else {
                    return Err("target not loaded".into());
                };
                let projector = super::geometry::ViewportProjector::new(camera, self.viewport);
                let point = projector.at_d(glam::dvec3(world.x, y, world.y));
                if !self.viewport.contains(point) {
                    return Err(format!("target outside view: {world}"));
                }
                self.pointer(point, action)?;
            }
            Action::ClickMap { at } => {
                // Use the ordinary Map button when the panel is tucked away.
                let open = matches!(&self.viewer.mode, Mode::Survey(s) if s.panel.is_none());
                if open {
                    let button = self.control("Map", |_| true)?.rect.center();
                    self.drag(button, button)?;
                }
                let shown = self.control("Overview map", |_| true)?.rect;
                let find = |mode: &Mode| match mode {
                    Mode::Survey(s) => s.map_point(at),
                    Mode::Edit(_) => None,
                };
                let mut point = find(&self.viewer.mode);
                if point.is_none() {
                    // Zoom the map out over the rest of the land first. Many
                    // small steps, which egui passes on without smoothing.
                    let step = Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0., -7.),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: Modifiers::NONE,
                    };
                    let mut events = vec![Event::PointerMoved(shown.center())];
                    events.resize(200, step);
                    self.paint(events)?;
                    point = find(&self.viewer.mode);
                }
                let point = point.ok_or("outside overview map")?;
                if !shown.contains(point) {
                    return Err("target clipped on overview map".into());
                }
                self.drag(point, point)?;
                if open && matches!(&self.viewer.mode, Mode::Survey(s) if s.panel.is_some()) {
                    let button = self.control("Map", |_| true)?.rect.center();
                    self.drag(button, button)?;
                }
            }
            Action::WaitFor { until, max_frames } => {
                if !(1..=3600).contains(&max_frames) {
                    return Err("wait_for requires a limit of 1..3600 frames".into());
                }
                for n in 0..=max_frames {
                    let Mode::Survey(s) = &self.viewer.mode else {
                        return Err("wait_for requires a survey".into());
                    };
                    if until.reached(s)? {
                        break;
                    }
                    if !s.playback.playing() || n == max_frames {
                        return Err(format!("{until:?} not reached after {n} frames"));
                    }
                    self.advance(1)?;
                }
            }
            Action::Pointer { at, action } => self.pointer(point(at)?, action)?,
            Action::Drag { from, to } => self.drag(point(from)?, point(to)?)?,
            Action::Scroll { at, delta } => {
                if !(-2000.0..=2000.0).contains(&delta) {
                    return Err("scroll delta must be within +/-2000 points".into());
                }
                self.input(vec![
                    Event::PointerMoved(point(at)?),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0., delta),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: Modifiers::NONE,
                    },
                ])?;
            }
            Action::Key { key, hold } => {
                let (name, modifiers) = if let Some(name) = key.strip_prefix("Ctrl+") {
                    (name, Modifiers::CTRL)
                } else if let Some(name) = key.strip_prefix("Cmd+") {
                    (name, Modifiers::MAC_CMD | Modifiers::COMMAND)
                } else if let Some(name) = key.strip_prefix("Shift+") {
                    (name, Modifiers::SHIFT)
                } else {
                    (key.as_str(), Modifiers::NONE)
                };
                let key = Key::from_name(name).ok_or_else(|| format!("unknown key: {key}"))?;
                if hold > 1200 {
                    return Err("hold requires 0..1200 frames".into());
                }
                let event = |pressed| Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers,
                };
                self.paint(vec![Event::ModifiersChanged(modifiers), event(true)])?;
                self.advance(hold)?;
                self.input(vec![event(false), Event::ModifiersChanged(Modifiers::NONE)])?;
            }
            Action::Advance { frames } => {
                if !(1..=1200).contains(&frames) {
                    return Err("advance requires 1..1200 frames".into());
                }
                self.advance(frames)?;
            }
            Action::Listen { seconds } => {
                if !(0.1..=60.).contains(&seconds) {
                    return Err("listen requires 0.1..60 seconds".into());
                }
                self.heard = Some(Vec::new());
                let ran = self.advance((seconds * f64::from(self.clock.hz)).ceil() as u32);
                let heard = self.heard.take().expect("kept while listening");
                ran?;
                let wav = crate::sound::wav(self.mix.rate(), &heard);
                wav_base64 = Some(base64::Engine::encode(
                    &base64::engine::general_purpose::STANDARD,
                    wav,
                ));
            }
        }
        Ok(Answer::Frame(Box::new(Extras {
            inspect,
            png_base64,
            wav_base64,
            sees,
            sightings,
            gpu,
            replay_state,
        })))
    }

    fn replay_state(&self) -> Result<ReplayState<'_>, String> {
        let Mode::Edit(w) = &self.viewer.mode else {
            return Err("replay_state requires resident traffic or supply".into());
        };
        let session = &w.editor.session;
        let traffic = session
            .traffic()
            .ok_or("replay_state requires resident traffic or supply")?;
        Ok(ReplayState {
            fingerprint: traffic.fingerprint_using(
                &session.world,
                &session.dispatcher,
                session.closed_road.as_deref(),
            ),
            stock: traffic.supply.as_ref().map(|s| s.stock.as_slice()),
            // A cached repaint uploads nothing but keeps these walkers on screen.
            walkers: w.last_frame.len(),
        })
    }

    fn reply(&self, extras: Extras) -> Result<Reply<'_>, String> {
        let Extras {
            inspect,
            png_base64,
            wav_base64,
            sees,
            sightings,
            gpu,
            replay_state,
        } = extras;
        let gpu = gpu.then_some(&self.probes);
        let replay_state = replay_state.then(|| self.replay_state()).transpose()?;
        let (size, scale) = (self.size(), self.ctx.zoom_factor());
        let v = &self.viewer;
        let (edit, camera, regions, traffic, playing, editor_error) = match &v.mode {
            Mode::Edit(w) => (
                Some(w),
                Some(w.navigation.camera()),
                None,
                w.editor.session.traffic(),
                w.playback.playing(),
                w.editor.error.as_deref(),
            ),
            Mode::Survey(s) => (
                None,
                s.displayed,
                s.status.as_ref(),
                s.live.cache.delivery(),
                s.playback.playing(),
                s.live.error.as_deref(),
            ),
        };
        Ok(Reply::Frame(Frame {
            motion: edit.and_then(|w| w.editor.session.motion()),
            traffic,
            comparison: edit.and_then(|w| w.playback.comparison.as_ref()),
            world: edit.map(|w| &w.editor.session.world),
            view: View {
                result: "frame",
                scene: v.scene(),
                opening: v.opening(),
                drawer: v.mode.shown().drawer(),
                interface_hidden: matches!(&v.mode, Mode::Survey(s) if s.interface_hidden()),
                backend: &v.renderer.backend,
                size,
                frame: self.clock.frame,
                viewport: [
                    (self.viewport.min * scale).into(),
                    (self.viewport.max * scale).into(),
                ],
                camera,
                regions,
                roads: match &v.mode {
                    Mode::Survey(s) => Some(&s.live.roads),
                    Mode::Edit(_) => None,
                },
                selected: v.mode.shown().selected(),
                hovered: match &v.mode {
                    Mode::Survey(s) => s.hovered().map(String::as_str),
                    _ => None,
                },
                cutaway: v.mode.shown().cutaway(),
                effects_off: v.mode.effects().off().collect(),
                heatmap: v
                    .mode
                    .shown()
                    .heatmap()
                    .and_then(|id| v.mode.shown().land().summary(id, camera?.target)),
                sight: match &v.mode {
                    Mode::Survey(s) => s.sight_state(),
                    Mode::Edit(_) => None,
                },
                sees,
                sightings,
                reports: matches!(&v.mode, Mode::Survey(s) if s.reports_shown()),
                brush: match &v.mode {
                    Mode::Edit(w) => w.brush.as_ref(),
                    Mode::Survey(s) => s.brush.as_ref(),
                },
                minute: v.mode.shown().environment().minute(),
                environment: v.mode.shown().environment().report(),
                sound: v.sound.report(&v.mode.shown().levels(), self.mix.faults()),
                playing,
                speed: match &v.mode {
                    Mode::Edit(w) => w.playback.rate(),
                    Mode::Survey(s) => s.playback.rate(),
                },
                carrier: match &v.mode {
                    Mode::Survey(s) => s.picked(),
                    Mode::Edit(_) => None,
                },
                chosen: match &v.mode {
                    Mode::Survey(s) => s.chosen(),
                    Mode::Edit(_) => &[],
                },
                refused: match &v.mode {
                    Mode::Survey(s) => s.refused_last(),
                    Mode::Edit(_) => &[],
                },
                parted_unread: matches!(&v.mode, Mode::Survey(s) if s.parted_unread()),
                left_work: match &v.mode {
                    Mode::Survey(s) => s.left_unread(),
                    _ => Vec::new(),
                },
                groups: match &v.mode {
                    Mode::Survey(s) => s.live.cache.groups(),
                    Mode::Edit(_) => Vec::new(),
                },
                household: match &v.mode {
                    Mode::Survey(s) => s.household(),
                    Mode::Edit(_) => None,
                },
                people: match &v.mode {
                    Mode::Survey(s) if inspect => Some(s.live.cache.listing()?),
                    _ => None,
                },
                profiler: v.profiler.enabled(),
                editor_error,
                refusal: match &v.mode {
                    Mode::Survey(s) => editor_error.map(|e| s.blocker(e)),
                    Mode::Edit(_) => None,
                },
                saved: edit.and_then(|w| w.editor.saved.as_deref()),
                slot: match &v.mode {
                    Mode::Survey(s) => s.slot_outcome(),
                    Mode::Edit(_) => None,
                },
                script: match &v.mode {
                    Mode::Survey(s) => Some(s.script_state()),
                    Mode::Edit(_) => None,
                },
                unmet: match &v.mode {
                    Mode::Survey(s) => s.unmet(),
                    Mode::Edit(_) => None,
                },
                recipe: edit.and_then(|w| w.editor.recipe),
                valley: match &v.mode {
                    Mode::Edit(w) => w.editor.valley.as_ref().map(|valley| {
                        serde_json::to_value(valley).expect("valley state serializes")
                    }),
                    Mode::Survey(s) => s.valley_state(),
                },
                copied_text: self.copied.as_deref(),
                labels: &self.labels,
                stats: v.stats,
                surface_current_mps: v.surface_current(),
                turning_pieces: v.turning_pieces(),
                passes: gpu.is_some().then(|| v.renderer.gpu_passes()),
                drawn: gpu.is_some().then_some(self.drawn),
                msaa: gpu.is_some().then_some(v.renderer.msaa),
                gpu,
                replay_state,
                png_base64,
                wav_base64,
            },
        }))
    }

    fn advance(&mut self, frames: u32) -> Result<(), String> {
        for _ in 0..frames {
            self.clock.advance();
            self.paint(vec![])?;
            // This frame's share of the samples, whole over any second.
            let due = |frame| frame * u64::from(self.mix.rate()) / u64::from(self.clock.hz);
            let samples = due(self.clock.frame) - due(self.clock.frame - 1);
            let levels = self.viewer.mode.shown().levels();
            let master = self.viewer.sound.master();
            match &mut self.heard {
                Some(heard) => {
                    let from = heard.len();
                    heard.resize(from + samples as usize, 0.);
                    self.mix.fill(&levels, master, &mut heard[from..]);
                }
                None => self.mix.pass(&levels, master, samples),
            }
        }
        Ok(())
    }

    /// The one control of this kind named `label`, scrolled into view first
    /// when its scroll area has clipped it, as a screen reader would.
    fn control(&mut self, label: &str, kind: impl Fn(&Widget) -> bool) -> Result<Widget, String> {
        let found = |controls: &[Widget], labels: &[(String, [f32; 2])]| {
            resolve(controls, labels, label, &kind)
        };
        let widget = found(&self.controls, &self.labels)?;
        if widget.shown() {
            return Ok(widget);
        }
        self.paint(vec![Event::AccessKitActionRequest(
            egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::ScrollIntoView,
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: widget.node,
                data: None,
            },
        )])?;
        // The scroll area settles a pass or two after the request. These
        // passes keep the display clock, so nothing in the scene moves.
        for _ in 0..3 {
            self.paint(vec![])?;
            let widget = found(&self.controls, &self.labels)?;
            if widget.shown() {
                return Ok(widget);
            }
        }
        Err(format!("label not visible: {label}"))
    }

    fn pointer(&mut self, at: Pos2, action: Pointer) -> Result<(), String> {
        let modifiers = if matches!(action, Pointer::ShiftClick) {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        };
        let button = |button, pressed| Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers,
        };
        let moved = Event::PointerMoved(at);
        match action {
            Pointer::Click => self.drag(at, at),
            Pointer::DoubleClick => {
                self.drag(at, at)?;
                self.drag(at, at)
            }
            Pointer::Hover => self.paint(vec![moved]),
            Pointer::Press => self.paint(vec![moved, button(PointerButton::Primary, true)]),
            Pointer::Release => self.input(vec![moved, button(PointerButton::Primary, false)]),
            Pointer::RightClick | Pointer::ShiftClick => {
                let key = if matches!(action, Pointer::ShiftClick) {
                    PointerButton::Primary
                } else {
                    PointerButton::Secondary
                };
                self.paint(vec![
                    Event::ModifiersChanged(modifiers),
                    moved,
                    button(key, true),
                ])?;
                self.paint(vec![button(key, false)])?;
                self.paint(vec![Event::ModifiersChanged(Modifiers::NONE)])
            }
        }
    }

    fn drag(&mut self, from: Pos2, to: Pos2) -> Result<(), String> {
        self.pointer(from, Pointer::Press)?;
        if from != to {
            self.pointer(to, Pointer::Hover)?;
        }
        self.pointer(to, Pointer::Release)
    }

    /// Deliver the input that completes an action, then paint once more.
    /// egui builds rows above a widget before the widget applies its edit,
    /// so only the next pass shows the state the input caused: captions,
    /// selections and the widget ids a following action will resolve.
    fn input(&mut self, events: Vec<Event>) -> Result<(), String> {
        self.paint(events)?;
        self.paint(vec![])
    }

    fn throttle(&mut self) -> Result<(), String> {
        // Offscreen there is no swapchain to throttle a long replay.
        // Bound outstanding frames, including evicted pages still in use.
        if self.in_flight.is_full() {
            self.viewer
                .renderer
                .device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(self.in_flight[0].clone()),
                    timeout: Some(std::time::Duration::from_secs(10)),
                })
                .map_err(|e| format!("waiting for offscreen frame: {e}"))?;
            self.in_flight.remove(0);
        }
        Ok(())
    }

    fn paint(&mut self, events: Vec<Event>) -> Result<(), String> {
        self.viewer.recording.begin();
        // Else the frame that shows an answer is another on another machine.
        if let Mode::Survey(s) = &mut self.viewer.mode
            && s.waits_for_workers()
        {
            s.stage(std::time::Instant::now() + SETTLE)?;
        }
        self.throttle()?;
        self.viewer.recording.lap(|p| &mut p.throttle_ns);
        let playback = match &mut self.viewer.mode {
            Mode::Edit(w) => &mut w.playback,
            Mode::Survey(s) => &mut s.playback,
        };
        playback.advanced = None;
        playback.display_time = Some(self.clock);
        // Timings are of frames that are drawn.
        self.viewer.holding = self.holding
            && matches!(self.probes, Probes::Disabled)
            && self.viewer.recording.active_serial().is_none()
            && !self.viewer.profiler.enabled();
        let size = self.size();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                size.map(|n| n as f32 / self.ctx.zoom_factor()).into(),
            )),
            time: Some(self.clock.seconds()),
            focused: true,
            events,
            ..Default::default()
        };
        let mut result = Ok(Rect::NOTHING);
        let mut out = self.ctx.run_ui(input, |ui| result = self.viewer.show(ui));
        self.controls = controls(&self.ctx, out.platform_output.accesskit_update.take());
        for command in out.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                self.copied = Some(text);
            }
        }
        let renderer = &self.viewer.renderer;
        let recording = &mut self.viewer.recording;
        let mut registry = self.viewer.registry.write();
        let delta = &mut out.textures_delta;
        #[cfg(test)]
        let pixels = delta
            .set
            .values()
            .flatten()
            .map(|d| d.image.width() * d.image.height())
            .sum();
        for (id, updates) in delta.set.drain() {
            for change in updates {
                registry.update_texture(&renderer.device, &renderer.queue, id, &change);
                if let Some(bytes) = recording.uploads() {
                    bytes.texture(&change.image);
                }
            }
        }
        self.labels.clear();
        for clipped in &out.shapes {
            if let egui::Shape::Text(t) = &clipped.shape {
                let center = t.pos + t.galley.size() * 0.5;
                if clipped.clip_rect.contains(center) {
                    self.labels.push((
                        t.galley.text().to_owned(),
                        (center * out.pixels_per_point).into(),
                    ));
                }
            }
        }
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: size,
            pixels_per_point: out.pixels_per_point,
        };
        // Nothing draws the frame before this one any more.
        for id in self.freed.drain(..) {
            registry.free_texture(&id);
        }
        let jobs = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        #[cfg(test)]
        uploads::supplied(&jobs, pixels);
        if let Some(bytes) = recording.uploads() {
            bytes.meshes(&jobs);
        }
        self.freed.extend(delta.free.drain());
        drop(registry);
        self.held = Some(Laid { jobs, screen });
        let gpu = if self.viewer.holding {
            // A picture that this frame kept is drawn before the land under
            // it can change.
            if self.viewer.keeps_owed() {
                self.viewer.present();
            }
            // Send off what was uploaded, so that a long wait keeps no more
            // of it than drawn frames would.
            let sent = self.viewer.renderer.queue.submit([]);
            self.in_flight.push(sent);
            None
        } else {
            // This frame may have kept a picture that is still owed.
            self.viewer.present();
            self.composite()
        };
        let recording = &mut self.viewer.recording;
        let ticks = match &self.viewer.mode {
            Mode::Edit(w) => w.playback.advanced,
            Mode::Survey(s) => {
                if let Some(status) = &s.status {
                    recording.survey_paint(status);
                }
                s.playback.advanced
            }
        };
        recording.finish(ticks, gpu);
        self.viewport = result?;
        Ok(())
    }

    /// Draw the frame that was laid out last, unless it is drawn.
    fn present(&mut self) -> Result<(), String> {
        if self.held.is_none() {
            return Ok(());
        }
        self.throttle()?;
        self.viewer.present();
        self.composite();
        Ok(())
    }

    /// The scene's picture under the interface.
    fn composite(&mut self) -> Option<render::timestamps::GpuSample> {
        let Laid { jobs, screen } = self.held.take()?;
        let renderer = &self.viewer.renderer;
        let recording = &mut self.viewer.recording;
        let mut registry = self.viewer.registry.write();
        let mut encoder = renderer.device.create_command_encoder(&Default::default());
        let buffers = registry.update_buffers(
            &renderer.device,
            &renderer.queue,
            &mut encoder,
            &jobs,
            &screen,
        );
        let view = self.output.create_view(&Default::default());
        let (timestamp_writes, gpu) = self.probes.prepare(
            &renderer.device,
            &mut encoder,
            recording.active_serial(),
            |id, result| recording.join(id, result),
        );
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("offscreen viewer"),
                timestamp_writes,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            registry.render(&mut pass.forget_lifetime(), &jobs, &screen);
        }
        let submitted = renderer
            .queue
            .submit(buffers.into_iter().chain([encoder.finish()]));
        self.in_flight.push(submitted);
        self.drawn += 1;
        gpu
    }
}

fn pixel(p: [f32; 2], size: [u32; 2]) -> Result<Pos2, String> {
    if !p
        .iter()
        .zip(size)
        .all(|(&x, n)| (0.0..n as f32).contains(&x))
    {
        return Err("pixel outside the viewer".into());
    }
    Ok(p.into())
}

/// The one control of this kind named `label`, shown or clipped. A disabled
/// control is found but refused, as a player could not use it either. While
/// a popup is open, its options answer first: a name there outranks the same
/// name anywhere else, such as another dropdown's current choice.
fn resolve(
    controls: &[Widget],
    labels: &[(String, [f32; 2])],
    label: &str,
    kind: impl Fn(&Widget) -> bool,
) -> Result<Widget, String> {
    let mut matches: Vec<&Widget> = controls
        .iter()
        .filter(|w| w.names.iter().any(|n| n == label) && kind(w))
        .collect();
    if matches.iter().any(|w| w.popup) {
        matches.retain(|w| w.popup);
    }
    let shown: Vec<&Widget> = matches.iter().copied().filter(|w| w.shown()).collect();
    match (shown.as_slice(), matches.as_slice()) {
        ([one], _) | ([], [one]) if !one.enabled => Err(format!("label is disabled: {label}")),
        ([one], _) | ([], [one]) => Ok(Widget::clone(one)),
        ([], []) if labels.iter().any(|(s, _)| s == label) => {
            Err(format!("label is not a control: {label}"))
        }
        ([], []) => Err(format!("label not visible: {label}")),
        _ => Err(format!("ambiguous label: {label}")),
    }
}

/// A labelled, interactive widget laid out this frame, perhaps scrolled out
/// of view.
#[derive(Clone)]
struct Widget {
    /// Its own text, else the row that labels it and the value it shows.
    names: Vec<String>,
    role: egui::Role,
    node: egui::accesskit::NodeId,
    /// Interaction area clipped to its scroll area and panel.
    rect: Rect,
    enabled: bool,
    /// In an open popup or menu.
    popup: bool,
}

impl Widget {
    fn shown(&self) -> bool {
        self.rect.is_positive()
    }

    /// A slider or number field, which `set` types a value into.
    fn numeric(&self) -> bool {
        matches!(self.role, egui::Role::Slider | egui::Role::SpinButton)
    }
}

fn set_value(node: egui::accesskit::NodeId, value: f64) -> Event {
    Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::SetValue,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: node,
        data: Some(egui::accesskit::ActionData::NumericValue(value)),
    })
}

// A control is a widget the keyboard can focus and the pointer can use:
// buttons, toggles, sliders and clickable headings. Selectable text senses
// clicks too, but egui never makes it focusable, so it never matches.
fn controls(ctx: &egui::Context, update: Option<egui::accesskit::TreeUpdate>) -> Vec<Widget> {
    let Some(update) = update else {
        return Vec::new();
    };
    // The pass that just ended; egui swapped it out of `this_pass`.
    // Popups and menus are the only foreground layers.
    let laid_out: std::collections::HashMap<u64, (Rect, bool, bool)> = ctx.viewport(|v| {
        v.prev_pass
            .widgets
            .layers()
            .flat_map(|(_, widgets)| widgets)
            .filter(|w| w.sense.is_focusable() && w.sense.interactive())
            .map(|w| {
                let popup = w.layer_id.order == egui::Order::Foreground;
                (w.id.value(), (w.interact_rect, w.enabled, popup))
            })
            .collect()
    });
    let text = |node: &egui::accesskit::Node| node.label().or(node.value()).map(str::to_owned);
    let names: std::collections::HashMap<_, _> = update
        .nodes
        .iter()
        .filter_map(|(id, node)| Some((*id, text(node)?)))
        .collect();
    // A slider's row also labels the slider's own number field; that row
    // names only the slider.
    let slider_rows: std::collections::HashSet<_> = update
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::Role::Slider)
        .flat_map(|(_, node)| node.labelled_by().iter().copied())
        .collect();
    update
        .nodes
        .iter()
        .filter_map(|(id, node)| {
            // A control is named by its own label. Without one it is named
            // by the text that labels it (a slider's text, a dropdown's or
            // number field's row) and by the value it shows (a dropdown's
            // current choice, a number field's number).
            let names = match node.label() {
                Some(label) => vec![label.to_owned()],
                None => {
                    let own_field = node.role() == egui::Role::SpinButton
                        && node.labelled_by().iter().any(|by| slider_rows.contains(by));
                    let by: Vec<&str> = node
                        .labelled_by()
                        .iter()
                        .filter_map(|by| names.get(by).map(String::as_str))
                        .collect();
                    let row = (!own_field && !by.is_empty()).then(|| by.join(" "));
                    row.into_iter()
                        .chain(node.value().map(str::to_owned))
                        .collect()
                }
            };
            if names.is_empty() {
                return None;
            }
            let (rect, enabled, popup) = *laid_out.get(&id.0)?;
            Some(Widget {
                names,
                role: node.role(),
                node: *id,
                rect,
                enabled,
                popup,
            })
        })
        .collect()
}

#[cfg(test)]
mod custody;
#[cfg(test)]
mod effects;
#[cfg(test)]
mod night;
#[cfg(test)]
mod profile;
#[cfg(test)]
mod streaming;
#[cfg(test)]
mod survey;
#[cfg(test)]
mod uploads;

#[cfg(test)]
mod tests;
