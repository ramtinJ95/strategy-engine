//! Resident river plans. A seed edits the land under the current layout:
//! authored sites and roads stay and must fit, generated cover follows.
use super::{Editor, GOLD, MUTED, Ui, Workbench, egui};
use crate::{Command, Hydrology, PAINTABLE, Relief, Session, Stroke, WaterInput, World};
use serde::Serialize;
use std::{sync::mpsc, time::Duration};

#[derive(Clone, Copy, PartialEq, Serialize)]
pub(super) struct Inputs {
    pub relief: Relief,
    pub hydrology: Hydrology,
}

impl Inputs {
    fn read(world: &World) -> Option<Self> {
        Some(Self {
            relief: world.relief.as_ref()?.plan,
            hydrology: world.hydrology?,
        })
    }

    pub(super) fn of((relief, hydrology): (Relief, Hydrology)) -> Self {
        Self { relief, hydrology }
    }

    /// A draft within the panel's control ranges.
    pub(super) fn check(self) -> Result<Self, String> {
        if !(1.0..=16.).contains(&self.relief.peak)
            || !(4..=18).contains(&self.relief.half_pass)
            || !(0.0..=16.).contains(&self.relief.age)
            || self.hydrology.water.mm_day() > 100
            || !(50..=8000).contains(&self.hydrology.spillway.release_lps)
        {
            return Err("Terrain draft exceeds the viewer control ranges".into());
        }
        Ok(self)
    }
}

fn water_name(water: WaterInput) -> &'static str {
    match water {
        WaterInput::Runoff(_) => "Runoff",
        WaterInput::Rainfall(_) => "Rainfall",
    }
}

/// Valley controls set by value; omitted values keep the draft.
#[derive(Clone, Default)]
pub(super) struct Draft {
    pub seed: Option<u32>,
    pub peak: Option<f32>,
    pub half_pass: Option<u8>,
    pub age: Option<f32>,
    /// Direct runoff, or rain on soil; at most one.
    pub runoff_mm_day: Option<u16>,
    pub rainfall_mm_day: Option<u16>,
    pub release_lps: Option<u32>,
    /// A brush stroke painted on the draft's water plan.
    pub paint: Option<Stroke>,
}

impl Draft {
    pub(super) fn apply(self, mut inputs: Inputs) -> Result<Inputs, String> {
        let r = &mut inputs.relief;
        let h = &mut inputs.hydrology;
        r.seed = self.seed.unwrap_or(r.seed);
        r.peak = self.peak.unwrap_or(r.peak);
        r.half_pass = self.half_pass.unwrap_or(r.half_pass);
        r.age = self.age.unwrap_or(r.age);
        if let Some(mm) = self.runoff_mm_day {
            h.water = WaterInput::Runoff(mm);
        }
        if let Some(mm) = self.rainfall_mm_day {
            h.water = WaterInput::Rainfall(mm);
        }
        h.spillway.release_lps = self.release_lps.unwrap_or(h.spillway.release_lps);
        if let Some(stroke) = self.paint {
            stroke.apply(h, inputs.relief.side)?;
        }
        Ok(inputs)
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Solve {
    Preview,
    Undo,
    Reset,
}

pub(super) enum Edit {
    Stage(Inputs),
    Solve(Solve),
    Commit,
    Cancel,
    CopyMap,
}

/// Where a valley edit is: idle, solving off the frame thread, or holding
/// a preview. `T` is what a solve answers, `P` what a preview holds.
#[derive(Serialize)]
#[serde(
    tag = "phase",
    rename_all = "snake_case",
    bound(serialize = "P: Serialize")
)]
pub(super) enum State<T, P> {
    Idle,
    Solving {
        action: Solve,
        #[serde(skip)]
        result: mpsc::Receiver<Result<T, String>>,
    },
    Preview(P),
}

/// A resident preview: the solved session, and how its cover moved.
#[derive(Serialize)]
pub(super) struct Held {
    #[serde(skip)]
    candidate: Box<Session>,
    cover: Follow,
}

/// How the generated cover of a preview differs from the committed map.
#[derive(Clone, Copy, Serialize)]
pub(super) struct Follow {
    generated: usize,
    moved: usize,
}

impl Follow {
    fn new(committed: &World, candidate: &World) -> Self {
        let mut follow = Self {
            generated: 0,
            moved: 0,
        };
        for id in candidate.cover_ids() {
            follow.generated += 1;
            let now = candidate.sites.get(id).map(|s| s.center);
            follow.moved += usize::from(committed.sites.get(id).map(|s| s.center) != now);
        }
        follow
    }
}

/// The valley panel's edit, the same on a resident plan and a streamed
/// river: the inputs it opened with, the draft, what undo goes back to,
/// and the solve under way or the preview it left.
#[derive(Serialize)]
#[serde(bound(serialize = "P: Serialize"))]
pub(super) struct Machine<T, P> {
    #[serde(skip)]
    pub original: Inputs,
    pub draft: Inputs,
    pub undo: Option<Inputs>,
    #[serde(flatten)]
    pub state: State<T, P>,
}

/// The resident plan's valley edit.
pub(super) type Valley = Machine<Box<Session>, Held>;

/// The valley edit of a resident plan that has a river.
pub(super) fn resident(world: &World) -> Option<Valley> {
    Inputs::read(world).map(Machine::new)
}

impl<T: Send + 'static, P> Machine<T, P> {
    pub fn new(original: Inputs) -> Self {
        Self {
            original,
            draft: original,
            undo: None,
            state: State::Idle,
        }
    }

    pub fn solving(&self) -> bool {
        matches!(self.state, State::Solving { .. })
    }

    /// Solving or holding a preview: no other edit may start.
    pub fn busy(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    pub fn previewing(&self) -> bool {
        matches!(self.state, State::Preview(_))
    }

    /// The inputs an action solves for.
    pub fn inputs(&self, action: Solve) -> Result<Inputs, String> {
        Ok(match action {
            Solve::Preview => self.draft,
            Solve::Undo => self.undo.ok_or("No valley edit to undo")?,
            Solve::Reset => self.original,
        })
    }

    /// Solve off the frame thread.
    pub fn spawn(
        &mut self,
        action: Solve,
        job: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<(), String> {
        let (tx, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("valley".into())
            .spawn(move || {
                // Nobody listens once the edit was cancelled.
                let _ = tx.send(job());
            })
            .map_err(|e| format!("Cannot start valley solve: {e}"))?;
        self.state = State::Solving { action, result };
        Ok(())
    }

    /// What the solve answered within `wait`, which ends it. None while it
    /// still runs, or when nothing is solving.
    pub fn answer(&mut self, wait: Duration) -> Option<(Solve, Result<T, String>)> {
        let State::Solving { action, result } = &self.state else {
            return None;
        };
        let action = *action;
        let answer = match result.recv_timeout(wait) {
            Ok(answer) => answer,
            Err(mpsc::RecvTimeoutError::Timeout) => return None,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("Valley worker stopped".into()),
        };
        self.state = State::Idle;
        Some((action, answer))
    }

    pub fn take_preview(&mut self) -> Option<P> {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Preview(held) => Some(held),
            other => {
                self.state = other;
                None
            }
        }
    }

    pub fn phase(&self, cover: impl FnOnce(&P) -> Option<Follow>) -> Phase {
        match &self.state {
            State::Idle => Phase::Idle,
            State::Solving { .. } => Phase::Solving,
            State::Preview(held) => Phase::Preview(cover(held)),
        }
    }
}

/// One labelled grid row. Its control is named by the label, so `click`
/// and `set` reach it as a player reads it.
fn row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> egui::Response) {
    let name = ui.label(label);
    add(ui).labelled_by(name.id);
    ui.end_row();
}

/// Aim a shown brush at the view's centre once navigation has moved this
/// frame. The panel reads the centre before the camera moves, so without
/// this the footprint and the reported brush trail the stroke the next
/// "Paint at view centre" applies.
pub(super) fn aim(brush: &mut Option<Stroke>, camera: crate::Camera) {
    if let Some(brush) = brush {
        brush.at = camera.target.map(f64::from);
    }
}

/// The Paint section: an input, radius, strength or erase, painted at the
/// view's centre into the draft. While it is open and enabled the brush is
/// returned, so the scene can draw its footprint; a disabled panel cannot
/// paint, so it shows none. A stroke that cannot apply is disabled with the
/// reason.
fn brush(ui: &mut Ui, inputs: &mut Inputs, centre: [f64; 2]) -> Option<Stroke> {
    let id = ui.make_persistent_id("valley brush");
    let mut stroke = ui.data_mut(|d| {
        d.get_temp_mut_or_insert_with(id, || Stroke {
            input: PAINTABLE[0].id.into(),
            at: centre,
            radius: 40.,
            strength: 60,
            erase: false,
        })
        .clone()
    });
    stroke.at = centre;
    // A toggle, not a collapsing header: its rows appear at once, without
    // an opening animation a click would first have to wait out.
    let open_id = id.with("open");
    let mut open = ui.data(|d| d.get_temp(open_id).unwrap_or(false));
    ui.toggle_value(&mut open, "Paint");
    ui.data_mut(|d| d.insert_temp(open_id, open));
    if open {
        egui::Grid::new("brush").num_columns(2).show(ui, |ui| {
            row(ui, "Brush", |ui| {
                egui::ComboBox::from_id_salt("paint")
                    .selected_text(
                        PAINTABLE
                            .iter()
                            .find(|i| i.id == stroke.input)
                            .map_or("", |i| i.label),
                    )
                    .show_ui(ui, |ui| {
                        for input in &PAINTABLE {
                            ui.selectable_value(&mut stroke.input, input.id.into(), input.label);
                        }
                    })
                    .response
            });
            row(ui, "Radius", |ui| {
                ui.add(
                    egui::DragValue::new(&mut stroke.radius)
                        .range(1.0..=192.)
                        .suffix(" m"),
                )
            });
            row(ui, "Strength", |ui| {
                ui.add(
                    egui::DragValue::new(&mut stroke.strength)
                        .range(-250..=250)
                        .suffix(" %"),
                )
            });
        });
        ui.checkbox(&mut stroke.erase, "Erase");
        let check = stroke.check(&inputs.hydrology, inputs.relief.side);
        if ui
            .add_enabled(check.is_ok(), egui::Button::new("Paint at view centre"))
            .clicked()
        {
            let draft = Draft {
                paint: Some(stroke.clone()),
                ..Draft::default()
            };
            *inputs = draft.apply(*inputs).expect("checked stroke");
        }
        if let Err(reason) = check {
            ui.colored_label(MUTED, reason);
        }
    }
    ui.data_mut(|d| d.insert_temp(id, stroke.clone()));
    (open && ui.is_enabled()).then_some(stroke)
}

/// Where a valley edit stands, as the shared panel shows it.
#[derive(Clone, Copy)]
pub(super) enum Phase {
    Idle,
    Solving,
    Preview(Option<Follow>),
}

/// The valley controls a resident plan and the streamed valley share. Each
/// scene solves the edit its own way; the inputs and actions are the same.
pub(super) struct Panel {
    pub draft: Inputs,
    pub current: Inputs,
    pub original: Inputs,
    pub undo: bool,
    pub phase: Phase,
    pub trial: bool,
    pub locked: bool,
    /// Where the brush paints: the view's centre on the ground.
    pub centre: [f64; 2],
}

impl Panel {
    /// Draw the inputs and actions: a changed draft, the action asked for,
    /// and the brush while its section is open.
    pub fn show(self, ui: &mut Ui) -> (Option<Inputs>, Option<Edit>, Option<Stroke>) {
        let mut inputs = self.draft;
        let mut command = None;
        let h = &mut inputs.hydrology;
        let r = &mut inputs.relief;
        ui.colored_label(GOLD, format!("Valley · spillway {}", h.spillway.id));
        if !matches!(self.phase, Phase::Idle) {
            ui.label(format!(
                "Seed {} · {} m peak\n{} m half-pass · age {} m²\n{} mm/day {} · {} L/s",
                r.seed,
                r.peak,
                r.half_pass,
                r.age,
                h.water.mm_day(),
                water_name(h.water).to_lowercase(),
                h.spillway.release_lps
            ));
        } else {
            ui.add_enabled_ui(!self.locked, |ui| {
                egui::Grid::new("valley").num_columns(2).show(ui, |ui| {
                    row(ui, "Land seed", |ui| {
                        ui.horizontal(|ui| {
                            let seed = ui.add(egui::DragValue::new(&mut r.seed));
                            if ui.button("Next").clicked() {
                                r.seed = r.seed.wrapping_add(1);
                                if r.seed != self.current.relief.seed {
                                    command = Some(Edit::Solve(Solve::Preview));
                                }
                            }
                            seed
                        })
                        .inner
                    });
                    row(ui, "Peak", |ui| {
                        ui.add(
                            egui::DragValue::new(&mut r.peak)
                                .range(1.0..=16.)
                                .speed(0.1)
                                .suffix(" m"),
                        )
                    });
                    row(ui, "Half-pass", |ui| {
                        ui.add(
                            egui::DragValue::new(&mut r.half_pass)
                                .range(4..=18)
                                .suffix(" m"),
                        )
                    });
                    row(ui, "Land age", |ui| {
                        ui.add(
                            egui::DragValue::new(&mut r.age)
                                .range(0.0..=16.)
                                .speed(0.1)
                                .suffix(" m²"),
                        )
                        .on_hover_text(
                            "Hillslope creep in m². Older land has rounder crests and softer ledges.",
                        )
                    });
                    // Direct runoff, or rain that the soil partly soaks up.
                    let mm = h.water.mm_day();
                    row(ui, "Water", |ui| {
                        egui::ComboBox::from_id_salt("water")
                            .selected_text(water_name(h.water))
                            .show_ui(ui, |ui| {
                                for choice in [WaterInput::Runoff(mm), WaterInput::Rainfall(mm)] {
                                    ui.selectable_value(&mut h.water, choice, water_name(choice));
                                }
                            })
                            .response
                    });
                    let (WaterInput::Runoff(mm) | WaterInput::Rainfall(mm)) = &mut h.water;
                    row(ui, "Water amount", |ui| {
                        ui.add(egui::DragValue::new(mm).range(0..=100).suffix(" mm/day"))
                    });
                    row(ui, "Release", |ui| {
                        ui.add(
                            egui::DragValue::new(&mut h.spillway.release_lps)
                                .range(50..=8000)
                                .speed(10.)
                                .suffix(" L/s"),
                        )
                    });
                });
            });
        }
        let mut armed = None;
        if matches!(self.phase, Phase::Idle) {
            armed = ui
                .add_enabled_ui(!self.locked, |ui| brush(ui, &mut inputs, self.centre))
                .inner;
        }
        let current = self.current;
        match self.phase {
            Phase::Idle => {
                if self.trial && (self.undo || current != self.original) {
                    ui.colored_label(GOLD, "Undo or reset ends this trial");
                }
                ui.add_enabled_ui(!self.locked, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(current != inputs, egui::Button::new("Preview valley"))
                            .clicked()
                        {
                            command = Some(Edit::Solve(Solve::Preview));
                        }
                        if ui
                            .add_enabled(self.undo, egui::Button::new("Undo valley"))
                            .clicked()
                        {
                            command = Some(Edit::Solve(Solve::Undo));
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                current != self.original,
                                egui::Button::new("Reset valley"),
                            )
                            .on_hover_text(
                                "Restore opening terrain and water; keep authored sites and roads",
                            )
                            .clicked()
                        {
                            command = Some(Edit::Solve(Solve::Reset));
                        }
                        if current != inputs && ui.button("Discard draft").clicked() {
                            command = Some(Edit::Cancel);
                        }
                    });
                });
                if current != inputs {
                    ui.colored_label(MUTED, "Draft · map unchanged");
                }
            }
            Phase::Solving => {
                ui.label("Checking land and drainage…");
                ui.ctx().request_repaint();
            }
            Phase::Preview(cover) => {
                ui.colored_label(GOLD, "Preview · not committed");
                if let Some(cover) = cover.filter(|c| c.generated > 0) {
                    ui.label(format!(
                        "{} of {} trees and rocks replanted on the new land",
                        cover.moved, cover.generated
                    ));
                }
                if self.trial {
                    ui.label("Commit ends the current trial");
                }
                ui.horizontal(|ui| {
                    if ui.button("Commit valley").clicked() {
                        command = Some(Edit::Commit);
                    }
                    if ui.button("Cancel").clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        command = Some(Edit::Cancel);
                    }
                });
            }
        }
        ((inputs != self.draft).then_some(inputs), command, armed)
    }
}

impl Editor {
    pub fn valley_busy(&self) -> bool {
        self.valley.as_ref().is_some_and(Machine::busy)
    }

    pub fn candidate(&self) -> Option<&World> {
        match &self.valley.as_ref()?.state {
            State::Preview(held) => Some(&held.candidate.world),
            _ => None,
        }
    }

    pub fn displayed_world(&self) -> &World {
        self.candidate().unwrap_or(&self.session.world)
    }
}

impl Workbench {
    pub fn stage_valley(&mut self, draft: Draft) -> Result<(), String> {
        let inputs = self
            .editor
            .valley
            .as_ref()
            .ok_or("Open a resident river plan")?
            .draft;
        let inputs = draft.apply(inputs)?;
        self.edit_plan(Edit::Stage(inputs))?;
        self.editor.error = None;
        Ok(())
    }

    fn edit_plan(&mut self, edit: Edit) -> Result<Option<String>, String> {
        let editor = &mut self.editor;
        if editor.dragging() {
            return Err("Finish placing the site first".into());
        }
        let world = &editor.session.world;
        if matches!(edit, Edit::CopyMap) && !editor.valley_busy() {
            return serde_json::to_string_pretty(world)
                .map(Some)
                .map_err(|e| e.to_string());
        }
        if editor.road_draft.is_some() {
            return Err("Finish drawing the road first".into());
        }
        let valley = editor.valley.as_mut().ok_or("Open a resident river plan")?;
        match (&valley.state, edit) {
            (State::Idle, Edit::Stage(inputs)) => {
                valley.draft = inputs.check()?;
            }
            (State::Idle, Edit::Solve(action)) => {
                let inputs = valley.inputs(action)?;
                // Validate both changes together: neither intermediate river
                // has to fit. Recheck even undo against today's sites and roads.
                let command = Command::Terrain {
                    relief: inputs.relief,
                    hydrology: inputs.hydrology,
                    bench: None,
                };
                // Fork resident state only. The viewer owns rendering; neither
                // its dispatch VM nor a save recorder belongs on the worker.
                let mut candidate = Box::new(Session {
                    world: world.clone(),
                    closed_road: editor.session.closed_road.clone(),
                    trial: editor.session.trial.clone(),
                    ..Session::default()
                });
                valley.spawn(action, move || {
                    candidate.execute(command).map(|_| ()).map(|()| candidate)
                })?;
                self.playback.pause();
            }
            (State::Preview(_), Edit::Commit) => {
                let held = valley.take_preview().expect("a preview is held");
                self.publish_valley(*held.candidate, Solve::Preview);
            }
            (State::Idle | State::Preview(_), Edit::Cancel) => {
                editor.dirty |= valley.previewing();
                valley.draft = Inputs::read(world).unwrap();
                valley.state = State::Idle;
            }
            _ => return Err("Finish the current valley edit first".into()),
        }
        Ok(None)
    }

    fn publish_valley(&mut self, mut candidate: Session, action: Solve) {
        let editor = &mut self.editor;
        let valley = editor.valley.as_mut().unwrap();
        valley.undo = match action {
            Solve::Undo => None,
            _ => Inputs::read(&editor.session.world),
        };
        valley.draft = Inputs::read(&candidate.world).unwrap();
        // The opening recipe describes generation, not later edits.
        candidate.dispatcher = std::mem::take(&mut editor.session.dispatcher);
        editor.session = candidate;
        editor.resolve();
        self.playback.comparison = None;
        // Commit promotes the exact geometry already on screen.
        editor.dirty |= !matches!(action, Solve::Preview);
    }

    // Only the driver's explicit settle barrier waits for the worker.
    pub fn poll_valley(&mut self, wait: Duration) -> Result<(), String> {
        let Some(valley) = &mut self.editor.valley else {
            return Ok(());
        };
        let Some((action, solved)) = valley.answer(wait) else {
            if valley.solving() && !wait.is_zero() {
                return Err("Valley solve timed out".into());
            }
            return Ok(());
        };
        match solved {
            Ok(candidate) if matches!(action, Solve::Preview) => {
                let cover = Follow::new(&self.editor.session.world, &candidate.world);
                valley.state = State::Preview(Held { candidate, cover });
                self.editor.dirty = true;
            }
            Ok(candidate) => self.publish_valley(*candidate, action),
            Err(reason) => self.editor.error = Some(reason),
        }
        Ok(())
    }

    fn apply_plan(&mut self, ui: &Ui, edit: Edit) {
        self.editor.error = match self.edit_plan(edit) {
            Ok(text) => {
                if let Some(plan) = text {
                    ui.ctx().copy_text(plan);
                }
                None
            }
            Err(reason) => Some(reason),
        };
        ui.ctx().request_repaint();
    }

    pub fn copy_map(&mut self, ui: &mut Ui) {
        if ui
            .add_enabled(!self.editor.dragging(), egui::Button::new("Copy map JSON"))
            .on_hover_text("Copy the committed plan without play state")
            .clicked()
        {
            self.apply_plan(ui, Edit::CopyMap);
        }
    }

    pub fn valley_controls(&mut self, ui: &mut Ui) {
        self.brush = None;
        let Some(valley) = &self.editor.valley else {
            return;
        };
        let panel = Panel {
            draft: valley.draft,
            current: Inputs::read(&self.editor.session.world).unwrap(),
            original: valley.original,
            undo: valley.undo.is_some(),
            phase: valley.phase(|held| Some(held.cover)),
            trial: self.editor.session.trial.is_some(),
            locked: self.editor.dragging(),
            centre: self.navigation.camera().target.map(f64::from),
        };
        let side = valley.draft.relief.side;
        let (staged, command, brush) = panel.show(ui);
        self.brush = brush;
        if ui.button("Frame terrain").clicked() {
            self.navigation.frame_terrain(side);
        }
        if let Some(inputs) = staged {
            self.apply_plan(ui, Edit::Stage(inputs));
        }
        if let Some(edit) = command {
            self.apply_plan(ui, edit);
        }
        if !self.editor.valley_busy() {
            self.copy_map(ui);
        }
        self.cover_status(ui);
    }

    fn cover_status(&self, ui: &mut Ui) {
        let world = self.editor.displayed_world();
        if world.cover_ids().next().is_none() {
            return;
        }
        ui.colored_label(
            MUTED,
            format!("{} generated trees and rocks", world.cover_ids().count()),
        )
        .on_hover_text("Land and water edits replant them. Edit one to keep it.");
        if let Some((id, site)) = self.editor.selection()
            && site.prop.is_some()
        {
            if world.is_cover(id) {
                ui.label(format!("{id} · generated cover"));
            } else {
                ui.colored_label(GOLD, format!("{id} · authored, kept"));
            }
        }
    }
}

#[test]
fn undo_refuses_to_flood_a_planting_made_after_commit() {
    // Isolate the channel change from the recipe's tree and rock scatter.
    let editor = Editor::load(
        r#"{"op":"terrain","relief":{"seed":73,"side":384,"peak":14,"half_pass":10},"hydrology":{"spillway":{"id":1,"at":[48,-40],"release_lps":1450},"runoff_mm_day":20}}"#,
    )
    .unwrap();
    let mut w = Workbench::new(editor);
    let mut inputs = Inputs::read(&w.editor.session.world).unwrap();
    inputs.relief.seed = 111;
    w.edit_plan(Edit::Stage(inputs)).unwrap();
    w.edit_plan(Edit::Solve(Solve::Preview)).unwrap();
    w.poll_valley(Duration::from_secs(120)).unwrap();
    w.edit_plan(Edit::Commit).unwrap();
    // The old channel is now dry. Undo restores the terrain inputs, not
    // a snapshot from before the player planted this tree.
    w.editor.edit(
        serde_json::from_str(
            r#"{"op":"site","id":"sapling","center":[96,-76],"size":[1,1],"prop":"oak"}"#,
        )
        .unwrap(),
    );
    assert_eq!(w.editor.error, None);
    w.edit_plan(Edit::Solve(Solve::Undo)).unwrap();
    w.poll_valley(Duration::from_secs(120)).unwrap();
    assert!(w.editor.error.is_some());
    assert!(w.editor.session.world.sites.contains_key("sapling"));
    assert_eq!(
        w.editor.session.world.relief.as_ref().unwrap().plan.seed,
        111
    );
}
