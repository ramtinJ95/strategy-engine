//! View controls shared by every scene. A control is one typed command,
//! applied by one handler to whichever stage is shown; the sidebar, keys and
//! `--drive` all reach it here, so a new control lands in every scene.
use super::{GOLD, MUTED, Ui, egui};
use crate::render::{EFFECTS, Effect, Effects, Skips};
use crate::{Environment, PersonId, Piece, Prop, Quantity, Site, Trial, environment::Key};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, serde::Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Drawer {
    Clock,
    Map,
    View,
    Overlays,
    Scenario,
    /// The rule the crews load by, and the editor of its script.
    Script,
    /// The scenes to switch between: the valley, the Terrace and the kits.
    Scenes,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(tag = "control", rename_all = "snake_case", deny_unknown_fields)]
pub enum Control {
    /// Open a live drawer, or close the current drawer with null.
    Drawer { panel: Option<Drawer> },
    /// Hide every strip, panel and marker over the live valley, or bring
    /// them back. While hidden only the camera and the clock answer.
    Interface { shown: bool },
    /// Reset the streamed camera to the settlement.
    Home {},
    /// Move the streamed camera to a place by the name the Map panel lists:
    /// "Whole valley", "Settlement", or a building, gate, bridge or stair,
    /// or by the name of a pin over the scene.
    GoTo { place: String },
    /// Set the shown scene's civil minute. Each scene keeps its own clock.
    SetTime {
        #[schemars(range(min = 0, max = 1439))]
        #[serde(deserialize_with = "crate::environment::read_minute")]
        minute: u16,
    },
    /// Let a day last this many minutes at normal speed, or stop the shown
    /// scene's clock with null. Deliveries never notice.
    SetDayLength {
        #[serde(default, deserialize_with = "crate::environment::read_day")]
        minutes: Option<u16>,
    },
    /// Hold one part of the shown scene's light or air at a value in
    /// percent, or let it follow the clock again with null.
    Hold {
        quantity: Quantity,
        #[serde(default, deserialize_with = "crate::environment::read_share")]
        value: Option<u16>,
    },
    /// Select a site by ID, or clear the selection with null.
    Select { id: Option<String> },
    /// Select a road in the streamed landscape.
    SelectRoad { id: String },
    /// Draw a road under the next free road id, 1.2 to 4 m wide.
    LayRoad {
        points: Vec<[f64; 2]>,
        width: Option<f64>,
    },
    /// Pave a drawn road wider or narrower along the same line.
    RoadWidth { id: String, width: f64 },
    /// Close one road, with whatever crossing carries it, or open it again.
    CloseRoad {
        id: String,
        action: crate::ClosureAction,
    },
    /// Keep a road's line, or let it bend round what is built on it.
    PinRoad { id: String, pinned: bool },
    /// Lay or take up a building's path to the road.
    ConnectSite { id: String, connected: bool },
    /// Fit a building for another use.
    SetRole { id: String, role: crate::Role },
    /// Turn a standing building to an angle, in degrees clockwise, or its
    /// door to the nearest road.
    TurnSite { id: String, turn: Option<f64> },
    /// Lift one roof (or reveal one tunnel), or lower it again with null.
    Cutaway { id: Option<String> },
    /// Centre the shown scene's camera on one site.
    Focus { id: String },
    /// Draw or skip one presentation effect in the shown scene.
    Effect { effect: Effect, on: bool },
    /// Lay one land field on the ground as a colour ramp, or none with
    /// null. Presentation only, so it is allowed while an edit is held.
    Heatmap { field: Option<String> },
    /// Lay on the ground what a person or a tower's lookout sees, and keep
    /// it on them, or take it off with null. Presentation only.
    Sight {
        viewer: Option<crate::regions::Viewer>,
    },
    /// Shade the ground by who has told of it: dark where nobody has, and
    /// the paler the newer the report. Presentation only.
    Reports { shown: bool },
    /// Lay a wall line under the next free wall id: end, tower centre, end,
    /// with cardinal arms of 4–82 m and gates at whole-metre openings.
    LayWall {
        points: [[i32; 2]; 3],
        #[serde(default)]
        openings: Vec<[i32; 2]>,
        /// A kit from assets/barriers.json; defaults to stone.
        kit: Option<String>,
    },
    /// Fit one more gate into the line under this tower.
    FitGate { wall: String, at: [i32; 2] },
    /// Take down one wall piece or gate, or with line its whole line.
    RemoveWall {
        id: String,
        #[serde(default)]
        line: bool,
    },
    /// Break one standing part of a site, by the name its kit gives it.
    Break { id: String, part: String },
    /// Have walls, gates and buildings ordered as work when they are placed,
    /// or let them stand at once and for nothing.
    BuildAs { work: bool },
    /// Have a broken part put up again, or something new built, as work, for
    /// which goods and a worker have to come, whatever the switch says.
    /// Without a worker it is the nearest who is free.
    OrderWork {
        work: crate::traffic::build::Job,
        worker: Option<PersonId>,
    },
    /// End an order for work. What came for it is lost.
    CancelWork { order: String },
    /// Save the live valley under a slot name, over what the slot held:
    /// its layout edits, delivery, stock, rule and clock. The plan is not
    /// written.
    Save { slot: String },
    /// Put back a valley saved on this plan, paused, with the rule it had. It
    /// is built beside the running one, which stays as it is if the save
    /// cannot be taken.
    Load { slot: String },
    /// Leave the valley that is played, and what was not saved of it, for a
    /// new game on a published revision, or on the valley that comes with
    /// the game with null. The rule of that revision is in force from its
    /// start. A revision that fails a check leaves the running one as it is.
    NewGame {
        #[serde(default)]
        revision: Option<String>,
    },
    /// Let another rule decide how many units each crew loads, from the next
    /// tick on. A script is checked while play goes on; a refusal keeps the
    /// rule in force.
    ApplyScript { script: crate::Script },
    /// Stop waiting for the save or new game being loaded or the scene opened,
    /// and stay in the shown one. The only control taken while either is.
    CancelWait {},
    /// Open or close one gate.
    Gate {
        id: String,
        action: crate::ClosureAction,
    },
    /// Let time run at 1, 2 or 4 times its pace, or pause it with 0. It runs
    /// until it is paused, with or without a delivery. The tick stays the
    /// same, so every speed ends the same way.
    Speed { rate: u32 },
    /// Select someone who carries in the delivery.
    SelectCarrier { id: PersonId },
    /// Select a carrier and keep the view on them until it is moved, or
    /// stop following with null.
    Follow { carrier: Option<PersonId> },
    /// Start the work the buildings have for each other by their roles and
    /// roads. Work under way ends, with its stock, needs and counts.
    StartWork {},
    /// Start this delivery instead of the one that runs.
    Supply { plan: crate::traffic::SupplyPlan },
    /// End the delivery, with its stock, needs, counts and ordered work.
    EndDelivery {},
    /// Take a carrier off the job, wherever they are, or put them back.
    Duty { carrier: PersonId, on: bool },
    /// Give somebody a job: to make a good at a building, or without one to
    /// carry from it. It has to be free, or of somebody off the job whom
    /// `instead_of` names and who loses it.
    Employ {
        carrier: PersonId,
        site: String,
        makes: Option<String>,
        instead_of: Option<PersonId>,
    },
    /// Let a building use up a good on a schedule from now on, or no longer
    /// with null.
    SetNeed {
        site: String,
        good: String,
        schedule: Option<crate::traffic::Schedule>,
    },
    /// Order units of a good for a building, whether or not a request brings
    /// it already.
    OrderGood {
        site: String,
        good: String,
        units: u32,
    },
    /// Add units to a request of the delivery, by its place in the plan.
    Reorder { request: usize, units: u32 },
    /// Put units of a good into a building's stock, out of nothing.
    Restock { stock: crate::traffic::Stock },
    /// Send a carrier who is off the job to a building or a point of the
    /// ground, on a road or off it.
    Send {
        carrier: PersonId,
        to: crate::traffic::walk::Place,
    },
    /// Show the way they would take there, or why they would not go.
    AimSend {
        carrier: PersonId,
        to: crate::traffic::walk::Place,
    },
    /// Choose these people, instead of whoever is chosen, for one order to
    /// all of them. An empty list chooses nobody.
    ChoosePeople { people: Vec<PersonId> },
    /// Give several people one order: to a place, to hold, or to stand down.
    /// All of them follow it, or nobody does.
    Group {
        people: Vec<PersonId>,
        order: crate::traffic::group::GroupOrder,
    },
    /// Show the ways they would take, or who cannot follow the order.
    AimGroup {
        people: Vec<PersonId>,
        order: crate::traffic::group::GroupOrder,
    },
    /// Take the notice of whom a delivery took out of their group as read.
    ReadParted {},
    /// Put somebody new of a kind on the ground at a point, [x,z].
    PutPerson { kind: crate::Kind, at: [f64; 2] },
    /// Show where they would stand, or why nobody would be put there.
    AimPut { kind: crate::Kind, at: [f64; 2] },
    /// Take somebody who was put on the ground away again.
    RemovePerson { carrier: PersonId },
    /// Order somebody who is off the job to strike a person or a part of a
    /// site until told otherwise, or to stop with null.
    Strike {
        carrier: PersonId,
        target: Option<crate::harm::Target>,
    },
    /// Order somebody who is off the job to take up the load that fell from
    /// somebody, and to bring it where it belongs.
    TakeLoad { carrier: PersonId, load: PersonId },
    /// Turn all sound on or off, in every scene.
    Sound { on: bool },
    /// Set how loud all sound is, in percent.
    Volume {
        #[schemars(range(max = 100))]
        percent: u8,
    },
}

/// A wall edit as the scene's own typed command receives it.
pub(super) enum WallEdit {
    Lay {
        points: [[i32; 2]; 3],
        openings: Vec<[i32; 2]>,
        kit: Option<String>,
    },
    Fit {
        wall: String,
        at: [i32; 2],
    },
    Remove {
        id: String,
        line: bool,
    },
    Closure {
        id: String,
        action: crate::ClosureAction,
    },
    Break {
        id: String,
        part: String,
    },
}

/// What is said of work that was ordered, or is to be.
pub(super) enum WorkEdit {
    As(bool),
    Order(crate::traffic::build::Job, Option<PersonId>),
    Cancel(String),
}

/// A road or building edit as the scene's own typed command receives it.
pub(super) enum LayoutEdit {
    Road {
        points: Vec<[f64; 2]>,
        width: Option<f64>,
    },
    Width {
        id: String,
        width: f64,
    },
    Closure {
        id: String,
        action: crate::ClosureAction,
    },
    Pin {
        id: String,
        pinned: bool,
    },
    Connect {
        id: String,
        connected: bool,
    },
    Role {
        id: String,
        role: crate::Role,
    },
    Turn {
        id: String,
        turn: Option<f64>,
    },
}

/// Only the clock's length can be cleared.
pub(super) const NO_TIME: &str = "set a minute";

/// A camera move a control asks of the scene that shows it. Each scene
/// owns its camera, so the caller applies it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Look {
    pub target: [f32; 2],
    pub elevation: f32,
}

/// What a scene exposes to the shared controls. The resident editor and the
/// streamed valley each implement it over their own session.
pub(super) trait Stage {
    fn environment(&self) -> Environment;
    /// Run the scene's own typed command for one dial of its environment.
    fn dial(&mut self, key: Key, value: Option<u16>) -> Result<(), String>;
    /// An unfinished edit owns the clock and selection until it ends.
    fn busy(&self) -> bool;
    /// A placed site, or None when it is unknown or not loaded.
    fn site(&self, id: &str) -> Option<&Site>;
    /// Where the camera goes to show a site, which need not be loaded yet.
    fn stands_at(&self, id: &str) -> Option<glam::DVec2> {
        self.site(id).map(|site| site.center)
    }
    /// Height the camera should rest on for a loaded site.
    fn elevation(&self, id: &str) -> f32;
    /// What can be heard where the camera looks.
    fn levels(&self) -> crate::sound::Levels {
        Default::default()
    }
    /// The scene's delivery or walk, when one is loaded.
    fn trial(&self) -> Option<&Trial>;
    /// What a text calls a person. Without a register it is the id.
    fn called(&self, id: &PersonId) -> String {
        id.to_string()
    }
    /// Whether playing would move the scene's clock on.
    fn advances(&self) -> bool {
        self.trial().is_some()
    }
    fn tunnel(&self, _id: &str) -> bool {
        false
    }
    fn selected(&self) -> Option<&str>;
    /// Whether this is an order for work that is still open.
    fn open_order(&self, _id: &str) -> bool {
        false
    }
    /// The open drawer.
    fn drawer(&self) -> Option<Drawer>;
    fn set_drawer(&mut self, panel: Option<Drawer>) -> Result<(), String>;
    fn set_interface(&mut self, _shown: bool) -> Result<(), String> {
        Err("hiding the interface requires the live valley".into())
    }
    fn home(&mut self) -> Result<(), String> {
        Err("settlement view requires the live valley".into())
    }
    fn go_to(&mut self, _place: &str) -> Result<(), String> {
        Err("places require the live valley".into())
    }
    fn select_road(&mut self, _id: String) -> Result<(), String> {
        Err("road selection requires the live valley".into())
    }
    fn layout(&mut self, _edit: LayoutEdit) -> Result<(), String> {
        Err("layout edits require the live valley".into())
    }
    fn wall(&mut self, _edit: WallEdit) -> Result<(), String> {
        Err("wall edits require the live valley".into())
    }
    fn work(&mut self, _edit: WorkEdit) -> Result<(), String> {
        Err("ordered work requires the live valley".into())
    }
    fn save(&mut self, _slot: &str) -> Result<(), String> {
        Err("saves require the live valley".into())
    }
    fn load(&mut self, _slot: &str) -> Result<(), String> {
        Err("saves require the live valley".into())
    }
    fn new_game(&mut self, _revision: Option<String>) -> Result<(), String> {
        Err("a new game requires the live valley".into())
    }
    fn set_speed(&mut self, _rate: u32) -> Result<(), String> {
        Err("play speed requires the live valley".into())
    }
    fn select_carrier(&mut self, _id: PersonId) -> Result<(), String> {
        Err("picking a person requires the live valley".into())
    }
    fn follow(&mut self, _carrier: Option<PersonId>) -> Result<(), String> {
        Err("following a person requires the live valley".into())
    }
    fn start_work(&mut self) -> Result<(), String> {
        Err("starting the valley's work requires the live valley".into())
    }
    fn supply(&mut self, _plan: Option<crate::traffic::SupplyPlan>) -> Result<(), String> {
        Err("starting or ending a delivery requires the live valley".into())
    }
    fn duty(&mut self, _carrier: PersonId, _on: bool) -> Result<(), String> {
        Err("taking someone off the job requires the live valley".into())
    }
    fn employ(
        &mut self,
        _carrier: PersonId,
        _job: (String, Option<String>),
        _instead_of: Option<PersonId>,
    ) -> Result<(), String> {
        Err("giving somebody a job requires the live valley".into())
    }
    fn put_person(&mut self, _kind: crate::Kind, _at: [f64; 2]) -> Result<(), String> {
        Err("putting people on the ground requires the live valley".into())
    }
    fn aim_put(&mut self, _kind: crate::Kind, _at: [f64; 2]) -> Result<(), String> {
        Err("putting people on the ground requires the live valley".into())
    }
    fn remove_person(&mut self, _carrier: PersonId) -> Result<(), String> {
        Err("taking people away requires the live valley".into())
    }
    fn strike(
        &mut self,
        _carrier: PersonId,
        _target: Option<crate::harm::Target>,
    ) -> Result<(), String> {
        Err("striking requires the live valley".into())
    }
    fn take_load(&mut self, _carrier: PersonId, _load: PersonId) -> Result<(), String> {
        Err("taking up a load requires the live valley".into())
    }
    fn set_need(
        &mut self,
        _site: String,
        _good: String,
        _schedule: Option<crate::traffic::Schedule>,
    ) -> Result<(), String> {
        Err("setting what a building uses up requires the live valley".into())
    }
    fn order_good(&mut self, _site: String, _good: String, _units: u32) -> Result<(), String> {
        Err("ordering goods for a building requires the live valley".into())
    }
    fn reorder(&mut self, _request: usize, _units: u32) -> Result<(), String> {
        Err("adding to a request requires the live valley".into())
    }
    fn restock(&mut self, _stock: crate::traffic::Stock) -> Result<(), String> {
        Err("adding to a building's stock requires the live valley".into())
    }
    fn send(&mut self, _carrier: PersonId, _to: crate::traffic::walk::Place) -> Result<(), String> {
        Err("taking someone off the job requires the live valley".into())
    }
    fn aim_send(
        &mut self,
        _carrier: PersonId,
        _to: crate::traffic::walk::Place,
    ) -> Result<(), String> {
        Err("taking a carrier off the job requires the live valley".into())
    }
    fn choose_people(&mut self, _people: Vec<PersonId>) -> Result<(), String> {
        Err("choosing people requires the live valley".into())
    }
    fn order_group(
        &mut self,
        _people: Vec<PersonId>,
        _order: crate::traffic::group::GroupOrder,
    ) -> Result<(), String> {
        Err("ordering people requires the live valley".into())
    }
    fn aim_group(
        &mut self,
        _people: Vec<PersonId>,
        _order: crate::traffic::group::GroupOrder,
    ) -> Result<(), String> {
        Err("ordering people requires the live valley".into())
    }
    fn apply_script(&mut self, _script: crate::Script) -> Result<(), String> {
        Err("scripts during play require the live valley".into())
    }
    fn site_name(&self, id: &str) -> String {
        id.to_owned()
    }
    fn cutaway(&self) -> Option<&str>;
    fn set_selected(&mut self, id: Option<String>);
    fn set_cutaway(&mut self, id: Option<String>);
    /// Effects this scene draws. Presentation only.
    fn effects(&mut self) -> &mut Effects;
    fn report(&mut self, error: Option<String>);
    /// The shown land, the preview's while one is held.
    fn land(&self) -> super::heatmap::Land<'_>;
    fn heatmap(&self) -> Option<&str>;
    fn set_heatmap(&mut self, field: Option<String>);
    fn set_sight(&mut self, _viewer: Option<crate::regions::Viewer>) -> Result<(), String> {
        Err("sight requires the live valley".into())
    }
    fn read_parted(&mut self) -> Result<(), String> {
        Err("groups require the live valley".into())
    }
    fn set_reports(&mut self, _shown: bool) -> Result<(), String> {
        Err("reported ground requires the live valley".into())
    }
}

/// The single handler. A refusal leaves the stage unchanged.
pub(super) fn apply(stage: &mut dyn Stage, control: Control) -> Result<Option<Look>, String> {
    // Effects and the heatmap change only the picture, so an edit in
    // progress can't conflict.
    if stage.busy()
        && !matches!(
            control,
            Control::Effect { .. }
                | Control::Heatmap { .. }
                | Control::Sight { .. }
                | Control::Reports { .. }
                | Control::ReadParted {}
                | Control::Drawer { .. }
                | Control::Interface { .. }
                | Control::Home {}
                | Control::GoTo { .. }
                | Control::Follow { carrier: None }
        )
    {
        return Err("finish the current edit first".into());
    }
    match control {
        Control::Drawer { panel } => stage.set_drawer(panel)?,
        Control::Interface { shown } => stage.set_interface(shown)?,
        Control::Home {} => stage.home()?,
        Control::GoTo { place } => stage.go_to(&place)?,
        Control::SetTime { minute } => stage.dial(Key::Time, Some(minute))?,
        Control::SetDayLength { minutes } => stage.dial(Key::DayLength, minutes)?,
        Control::Hold { quantity, value } => stage.dial(Key::Quantity(quantity), value)?,
        Control::SelectRoad { id } => stage.select_road(id)?,
        Control::LayRoad { points, width } => stage.layout(LayoutEdit::Road { points, width })?,
        Control::RoadWidth { id, width } => stage.layout(LayoutEdit::Width { id, width })?,
        Control::CloseRoad { id, action } => stage.layout(LayoutEdit::Closure { id, action })?,
        Control::PinRoad { id, pinned } => stage.layout(LayoutEdit::Pin { id, pinned })?,
        Control::ConnectSite { id, connected } => {
            stage.layout(LayoutEdit::Connect { id, connected })?
        }
        Control::SetRole { id, role } => stage.layout(LayoutEdit::Role { id, role })?,
        Control::TurnSite { id, turn } => stage.layout(LayoutEdit::Turn { id, turn })?,
        Control::Select { id } => {
            if let Some(id) = &id
                && stage.site(id).is_none()
                && !stage.open_order(id)
            {
                return Err(format!("no loaded site: {id}"));
            }
            stage.set_selected(id);
        }
        Control::Cutaway { id } => {
            if let Some(id) = &id
                && !stage.tunnel(id)
            {
                crate::check_roof_lift(id, stage.site(id))?;
            }
            stage.set_cutaway(id);
        }
        Control::Effect { effect, on } => stage.effects().set(effect, on),
        Control::Focus { id } => {
            let at = (stage.stands_at(&id)).ok_or_else(|| format!("no site: {id}"))?;
            return Ok(Some(Look {
                target: at.as_vec2().to_array(),
                elevation: stage.elevation(&id),
            }));
        }
        Control::Heatmap { field } => {
            if let Some(id) = &field {
                stage.land().check(id)?;
            }
            stage.set_heatmap(field);
        }
        Control::Sight { viewer } => stage.set_sight(viewer)?,
        Control::Reports { shown } => stage.set_reports(shown)?,
        Control::LayWall {
            points,
            openings,
            kit,
        } => stage.wall(WallEdit::Lay {
            points,
            openings,
            kit,
        })?,
        Control::FitGate { wall, at } => stage.wall(WallEdit::Fit { wall, at })?,
        Control::RemoveWall { id, line } => stage.wall(WallEdit::Remove { id, line })?,
        Control::Break { id, part } => stage.wall(WallEdit::Break { id, part })?,
        Control::BuildAs { work } => stage.work(WorkEdit::As(work))?,
        Control::OrderWork { work, worker } => stage.work(WorkEdit::Order(work, worker))?,
        Control::CancelWork { order } => stage.work(WorkEdit::Cancel(order))?,
        Control::Save { slot } => stage.save(&slot)?,
        Control::Load { slot } => stage.load(&slot)?,
        Control::NewGame { revision } => stage.new_game(revision)?,
        Control::ApplyScript { script } => stage.apply_script(script)?,
        // The viewer takes it while there is a wait, before any stage.
        Control::CancelWait {} => return Err("nothing is loading or opening".into()),
        Control::Gate { id, action } => stage.wall(WallEdit::Closure { id, action })?,
        Control::Speed { rate } => stage.set_speed(rate)?,
        Control::SelectCarrier { id } => stage.select_carrier(id)?,
        Control::Follow { carrier } => stage.follow(carrier)?,
        Control::StartWork {} => stage.start_work()?,
        Control::Supply { plan } => stage.supply(Some(plan))?,
        Control::EndDelivery {} => stage.supply(None)?,
        Control::Duty { carrier, on } => stage.duty(carrier, on)?,
        Control::Employ {
            carrier,
            site,
            makes,
            instead_of,
        } => stage.employ(carrier, (site, makes), instead_of)?,
        Control::SetNeed {
            site,
            good,
            schedule,
        } => stage.set_need(site, good, schedule)?,
        Control::OrderGood { site, good, units } => stage.order_good(site, good, units)?,
        Control::Reorder { request, units } => stage.reorder(request, units)?,
        Control::Restock { stock } => stage.restock(stock)?,
        Control::Send { carrier, to } => stage.send(carrier, to)?,
        Control::AimSend { carrier, to } => stage.aim_send(carrier, to)?,
        Control::ChoosePeople { people } => stage.choose_people(people)?,
        Control::Group { people, order } => stage.order_group(people, order)?,
        Control::AimGroup { people, order } => stage.aim_group(people, order)?,
        Control::ReadParted {} => stage.read_parted()?,
        Control::PutPerson { kind, at } => stage.put_person(kind, at)?,
        Control::AimPut { kind, at } => stage.aim_put(kind, at)?,
        Control::RemovePerson { carrier } => stage.remove_person(carrier)?,
        Control::Strike { carrier, target } => stage.strike(carrier, target)?,
        Control::TakeLoad { carrier, load } => stage.take_load(carrier, load)?,
        // The viewer owns the sound, whatever scene it shows.
        Control::Sound { .. } | Control::Volume { .. } => {
            return Err("sound is set on the viewer".into());
        }
    }
    Ok(None)
}

/// Apply from the UI or driver and show the outcome in the scene's error line.
/// The caller moves its own camera for a returned look.
pub(super) fn run(stage: &mut dyn Stage, control: Control) -> Option<Look> {
    let result = apply(stage, control);
    let look = result.as_ref().ok().copied().flatten();
    stage.report(result.err());
    look
}

/// View-control keys, read once per frame for whichever stage is shown.
pub(super) fn keys(ui: &Ui, stage: &mut dyn Stage) {
    let typing = ui.ctx().text_edit_focused();
    if !typing && ui.input(|i| super::hud::ROOF.hit(i)) && !stage.busy() {
        let toggle = toggle_roof(stage);
        run(stage, toggle);
        ui.ctx().request_repaint();
    }
}

/// L: lift the selected building's roof, or lower whatever is lifted.
pub(super) fn toggle_roof(stage: &dyn Stage) -> Control {
    let id = stage
        .selected()
        .filter(|id| stage.site(id).is_some_and(|s| s.supports_cutaway()))
        .filter(|id| stage.cutaway() != Some(id));
    Control::Cutaway {
        id: id.map(str::to_owned),
    }
}

/// Lift or lower one building's roof. Open halls have nothing to lift.
pub(super) fn roof_button(ui: &mut Ui, stage: &dyn Stage, id: &str) -> Option<Control> {
    let site = stage.site(id).filter(|s| s.supports_cutaway())?;
    if site.open_roof() {
        ui.label("Open roof");
        return None;
    }
    let lifted = stage.cutaway() == Some(id);
    let label = super::hud::ROOF.label(if lifted { "Lower roof" } else { "Lift roof" });
    ui.button(&label)
        .on_hover_text(label)
        .clicked()
        .then(|| Control::Cutaway {
            id: (!lifted).then(|| id.to_owned()),
        })
}

/// Choose the land field laid on the ground, or none.
pub(super) fn heatmap_row(ui: &mut Ui, stage: &dyn Stage) -> Option<Control> {
    let shown = stage.heatmap();
    let mut chosen = shown;
    let label = |id| {
        super::heatmap::choices()
            .find(|c| Some(c.0) == id)
            .map_or("None", |c| c.1)
    };
    egui::ComboBox::from_label("Heatmap")
        .selected_text(label(shown))
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut chosen, None, "None");
            for (id, name) in super::heatmap::choices() {
                ui.selectable_value(&mut chosen, Some(id), name);
            }
        });
    (chosen != shown).then(|| Control::Heatmap {
        field: chosen.map(str::to_owned),
    })
}

/// Keep a roof lifted elsewhere visible and reversible.
pub(super) fn lower_other_roof(ui: &mut Ui, stage: &dyn Stage) -> Option<Control> {
    let id = stage.cutaway()?;
    (stage.selected() != Some(id)
        && !stage.tunnel(id)
        && ui
            .button(format!("Lower roof: {}", stage.site_name(id)))
            .clicked())
    .then_some(Control::Cutaway { id: None })
}

/// A selected site's details and work, with the controls every scene
/// shares. Scene-specific edits follow it in the scene's own sidebar.
pub(super) fn inspector(ui: &mut Ui, stage: &dyn Stage, id: &str) -> Option<Control> {
    let mut control = None;
    ui.horizontal(|ui| {
        ui.colored_label(GOLD, stage.site_name(id))
            .on_hover_text(id);
        if ui.button("Dismiss").clicked() {
            control = Some(Control::Select { id: None });
        }
    });
    let Some(site) = stage.site(id) else {
        ui.colored_label(MUTED, "Outside the loaded area");
        return control;
    };
    details(ui, stage, id, site);
    ui.horizontal(|ui| {
        if ui.button("Focus").clicked() {
            control = Some(Control::Focus { id: id.to_owned() });
        }
        control = roof_button(ui, stage, id).or(control.take());
    });
    control
}

pub(super) fn details(ui: &mut Ui, stage: &dyn Stage, id: &str, site: &Site) {
    let mut rows = vec![
        ("Kind", kind(site).to_owned()),
        (
            "Size",
            format!("{:.1} × {:.1} m", site.body().size.x, site.body().size.y),
        ),
        (
            "Door",
            site.door
                .map_or_else(|| "None".into(), |d| bearing(d, site.turn)),
        ),
    ];
    // Size is the body's, as a refit sets it; the wings add to the parcel.
    let wings = site.construction.map(|c| c.wings).unwrap_or_default();
    if let Some(door) = site.door.filter(|_| !wings.is_empty()) {
        let walls: Vec<_> = (wings.iter())
            .map(|w| format!("{:?}", crate::Side::facing(w.side().normal(door))))
            .collect();
        let overall = format!("{:.1} × {:.1} m overall", site.size.x, site.size.y);
        rows.insert(2, ("Wings", format!("{}  ·  {overall}", walls.join(", "))));
    }
    if let Some(Trial::Traffic(t)) = stage.trial()
        && let Some(board) = &t.supply
    {
        let stock: Vec<_> = board
            .stock
            .iter()
            .filter(|s| s.site == id)
            .map(|s| format!("{} {}", s.good, s.units))
            .collect();
        if !stock.is_empty() {
            rows.push(("Stock", stock.join(" · ")));
        }
        for job in board.production.iter().filter(|j| j.process.site == id) {
            let state = super::playback::station_state(job, board, t, |id| stage.called(id));
            rows.push(("Makes", state));
        }
    }
    egui::Grid::new("inspector")
        .spacing([18., 6.])
        .show(ui, |ui| {
            for (field, value) in rows {
                ui.colored_label(MUTED, field);
                ui.colored_label(egui::Color32::WHITE, value);
                ui.end_row();
            }
        });
}

/// Degrees clockwise from north that a door faces.
pub(super) fn compass(door: crate::Side, turn: f64) -> f64 {
    let n = door.normal();
    let tenths = (n.x.atan2(-n.y).to_degrees() + turn) * 10.;
    tenths.round().rem_euclid(3600.) / 10.
}

/// Where a door faces: its side, or the nearest wind and the compass angle.
pub(super) fn bearing(door: crate::Side, turn: f64) -> String {
    if turn == 0. {
        return format!("{door:?}");
    }
    const WINDS: [&str; 8] = [
        "North",
        "North-east",
        "East",
        "South-east",
        "South",
        "South-west",
        "West",
        "North-west",
    ];
    let angle = compass(door, turn);
    let wind = WINDS[(angle / 45.).round() as usize % 8];
    format!("{wind} · {angle}°")
}

pub(super) fn kind(site: &Site) -> &'static str {
    match (site.piece(), site.prop, site.door) {
        (Some(Piece::Panel), ..) => "Wall",
        (Some(Piece::Tower), ..) => "Tower",
        (Some(Piece::Opening), ..) => "Wall opening",
        (None, Some(Prop::Oak), _) => "Oak",
        (None, Some(Prop::Fir), _) => "Fir",
        (None, Some(Prop::Boulder), _) => "Boulder",
        (None, Some(Prop::Kit(prop)), _) => &prop.kit().name,
        (None, None, Some(_)) => "Building",
        (None, None, None) => "Plot",
    }
}

/// The F8 graphics panel, identical in every scene: one switch per effect.
pub(super) fn graphics(ui: &mut Ui, stage: &mut dyn Stage) {
    ui.label(super::heading_text("GRAPHICS"));
    ui.add_space(6.);
    let effects = *stage.effects();
    for row in &EFFECTS {
        let mut on = effects.on(row.effect);
        let (skips, passes) = match row.skips {
            Skips::Passes(passes) => ("Off skips the", passes),
            Skips::Branch(passes) => ("Off skips its shader work in the", passes),
        };
        let names: Vec<_> = passes.iter().map(|p| p.name()).collect();
        let saves = format!(
            "{skips} {} pass{}",
            names.join(" and "),
            if names.len() > 1 { "es" } else { "" }
        );
        if ui
            .checkbox(&mut on, row.label)
            .on_hover_text(saves)
            .changed()
        {
            run(
                stage,
                Control::Effect {
                    effect: row.effect,
                    on,
                },
            );
        }
    }
}

fn set(key: Key, value: Option<u16>) -> Control {
    match (key, value) {
        (Key::Time, minute) => Control::SetTime {
            minute: minute.expect("the time has no switch"),
        },
        (Key::DayLength, minutes) => Control::SetDayLength { minutes },
        (Key::Quantity(quantity), value) => Control::Hold { quantity, value },
    }
}

/// The F6 time and light panel, identical in every scene: one row for each
/// dial the environment describes, whatever it is.
pub(super) fn environment(ui: &mut Ui, stage: &mut dyn Stage) -> impl FnOnce(&Ui, u16) + use<> {
    let state = stage.environment();
    let advances = stage.advances();
    let mut change = None;
    let mut unread = None;
    let mut clock = None;
    ui.add_enabled_ui(!stage.busy(), |ui| {
        // One line for each row, or two in a narrow sidebar.
        let width = ui.available_width();
        let gap = ui.spacing().item_spacing.x;
        let [reading, switch] = [66., 48.];
        let rest = width - reading - switch - 2. * gap;
        let wide = rest > 200.;
        let cell = |ui: &mut Ui, width: f32, layout, draw: &mut dyn FnMut(&mut Ui)| {
            ui.allocate_ui_with_layout(egui::vec2(width, 24.), layout, |ui| {
                ui.set_min_width(width);
                draw(ui);
            });
        };
        let left = egui::Layout::left_to_right(egui::Align::Center);
        let right = egui::Layout::right_to_left(egui::Align::Center);
        for dial in state.dials() {
            let mut value = dial.value;
            let mut dragged = None;
            let mut typed = None;
            let mut moved = false;
            let mut name = None;
            let mut slide = |ui: &mut Ui, name: Option<egui::Id>, width: f32| {
                ui.spacing_mut().slider_width = width;
                let [least, most] = dial.range;
                let slider = egui::Slider::new(&mut value, least..=most).show_value(false);
                moved = ui
                    .add(slider)
                    .labelled_by(name.expect("drawn first"))
                    .changed();
            };
            ui.horizontal(|ui| {
                let label = if wide { 98. } else { rest };
                cell(ui, label, left, &mut |ui| {
                    name = Some(ui.label(dial.name).on_hover_text(dial.hint).id);
                });
                if wide {
                    slide(ui, name, rest - label - gap);
                }
                cell(ui, reading, right, &mut |ui| {
                    let [least, most] = dial.range;
                    // The field drops its draft when the value behind it
                    // changes, as every value does while the clock runs. So
                    // it keeps the one it was opened on until it is left.
                    let opened = ui.next_auto_id().with("opened");
                    let pass = ui.ctx().cumulative_pass_nr();
                    let mut value = ui
                        .data(|d| d.get_temp::<(u16, u64)>(opened))
                        .filter(|(_, last)| last + 1 == pass)
                        .map_or(dial.value, |(value, _)| value);
                    let shown = crate::environment::Dial { value, ..dial };
                    // What was typed goes to the command as it is, which
                    // refuses in its own words what it can't take. The field
                    // would clamp it.
                    let draft = std::cell::Cell::new(None);
                    let field = egui::DragValue::new(&mut value)
                        .range(least..=most)
                        // A saved value out of range stays as it is.
                        .clamp_existing_to_range(false)
                        // Half a typed time is no time to jump to.
                        .update_while_editing(false)
                        .custom_formatter(|_, _| shown.text())
                        .custom_parser(|text| {
                            draft.set(Some(shown.read(text)));
                            None
                        });
                    let field = ui
                        .add(field)
                        .on_hover_text("Click to type a value, or drag");
                    if field.changed() {
                        value = dial.snap(value);
                        dragged = Some(value);
                    }
                    // Leaving a draft as it was changes nothing, unless Enter
                    // asks for the value it shows.
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    typed = draft.take().filter(|v| enter || *v != Ok(shown.value));
                    if field.has_focus() && typed.is_none() {
                        ui.data_mut(|d| d.insert_temp(opened, (value, pass)));
                    }
                    let label = format!("{} value", dial.name);
                    field.widget_info(|| {
                        let mut info = egui::WidgetInfo::drag_value(ui.is_enabled(), 0.);
                        info.value = Some(dial.value.into());
                        info.label = Some(label.clone());
                        info
                    });
                    if dial.key == Key::Time && !field.has_focus() {
                        let slots = [(); 2].map(|_| ui.painter().add(egui::Shape::Noop));
                        clock = Some((slots, field.rect));
                    }
                });
                let Some(word) = dial.hold else { return };
                // The day can't run by itself, so its switch promises nothing
                // where no delivery or walk moves it.
                let stands = dial.key == Key::DayLength && !advances;
                let held = dial.held || stands;
                let button = egui::Button::selectable(held, word).min_size([switch, 24.].into());
                let button = ui.add_enabled(!stands, button).on_disabled_hover_text(
                    "Time passes with a delivery or a walk; none is under way",
                );
                let label = format!("{word} {}", dial.name);
                button.widget_info(|| {
                    let role = egui::Role::Button;
                    egui::WidgetInfo::selected(role, button.enabled(), held, &label)
                });
                if button.clicked() {
                    change = Some((dial.key, dial.switched()));
                }
            });
            if !wide {
                slide(ui, name, width);
            }
            if !dial.marks.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().button_padding.x = 5.;
                    for &(name, mark) in dial.marks {
                        let button = egui::Button::selectable(dial.value == mark, name);
                        let button = ui.add(button);
                        let hover = crate::environment::Dial {
                            value: mark,
                            ..dial
                        }
                        .text();
                        if button.on_hover_text(hover).clicked() {
                            change = Some((dial.key, Some(mark)));
                        }
                    }
                });
            }
            let picked = [moved.then(|| dial.snap(value)), dragged];
            let picked = picked.into_iter().flatten();
            let typed = typed.transpose().unwrap_or_else(|words| {
                unread = Some(words);
                None
            });
            if let Some(value) = picked.chain(typed).rfind(|v| *v != dial.value) {
                change = Some((dial.key, Some(value)));
            }
        }
    });
    if let Some((key, value)) = change {
        run(stage, set(key, value));
    } else if unread.is_some() {
        stage.report(unread);
    }
    // A single step is handled below the panel. Refresh just the clock's
    // text in place, without replaying input or drawing twice.
    move |ui, minute| {
        if let Some(([under, over], rect)) = clock
            && minute != state.minute()
            && ui.is_rect_visible(rect)
        {
            let font = egui::TextStyle::Button.resolve(ui.style());
            let color = ui.visuals().text_color();
            let text = ui
                .painter()
                .layout_no_wrap(crate::environment::hour(minute), font, color);
            let fill = ui.visuals().widgets.inactive.weak_bg_fill;
            let at = rect.center() - text.size() / 2.;
            let cover = egui::Shape::rect_filled(rect, 2., fill);
            ui.painter().set(under, cover);
            ui.painter().set(over, egui::Shape::galley(at, text, color));
        }
    }
}
