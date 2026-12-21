//! Resident river plans. A seed edits the land under the current layout:
//! authored sites and roads stay and must fit, generated cover follows.
use super::{Editor, GOLD, MUTED, Ui, Workbench, egui};
use crate::{Command, Hydrology, Relief, Session, World};
use serde::Serialize;
use std::{sync::mpsc, time::Duration};

#[derive(Clone, Copy, PartialEq, Serialize)]
struct Inputs {
    relief: Relief,
    hydrology: Hydrology,
}

impl Inputs {
    fn read(world: &World) -> Option<Self> {
        Some(Self {
            relief: world.relief.as_ref()?.plan,
            hydrology: world.hydrology?,
        })
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Solve {
    Preview,
    Undo,
    Reset,
}

enum Edit {
    Stage(Inputs),
    Solve(Solve),
    Commit,
    Cancel,
    CopyMap,
}

#[derive(Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
enum State {
    Idle,
    Solving {
        action: Solve,
        #[serde(skip)]
        result: mpsc::Receiver<Result<Box<Session>, String>>,
    },
    Preview {
        #[serde(skip)]
        candidate: Box<Session>,
        cover: Follow,
    },
}

/// How the generated cover of a preview differs from the committed map.
#[derive(Clone, Copy, Serialize)]
struct Follow {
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

#[derive(Serialize)]
pub(super) struct Valley {
    #[serde(skip)]
    original: Inputs,
    draft: Inputs,
    undo: Option<Inputs>,
    #[serde(flatten)]
    state: State,
}

impl Valley {
    pub fn new(world: &World) -> Option<Self> {
        let original = Inputs::read(world)?;
        Some(Self {
            original,
            draft: original,
            undo: None,
            state: State::Idle,
        })
    }
}

impl Editor {
    pub fn valley_busy(&self) -> bool {
        self.valley
            .as_ref()
            .is_some_and(|v| !matches!(v.state, State::Idle))
    }

    pub fn candidate(&self) -> Option<&World> {
        match &self.valley.as_ref()?.state {
            State::Preview { candidate, .. } => Some(&candidate.world),
            _ => None,
        }
    }

    pub fn displayed_world(&self) -> &World {
        self.candidate().unwrap_or(&self.session.world)
    }
}

impl Workbench {
    pub fn stage_valley(
        &mut self,
        seed: Option<u32>,
        peak: Option<f32>,
        half_pass: Option<u8>,
        age: Option<f32>,
        runoff_mm_day: Option<u16>,
        release_lps: Option<u32>,
    ) -> Result<(), String> {
        let mut inputs = self
            .editor
            .valley
            .as_ref()
            .ok_or("Open a resident river plan")?
            .draft;
        let r = &mut inputs.relief;
        let h = &mut inputs.hydrology;
        r.seed = seed.unwrap_or(r.seed);
        r.peak = peak.unwrap_or(r.peak);
        r.half_pass = half_pass.unwrap_or(r.half_pass);
        r.age = age.unwrap_or(r.age);
        h.runoff_mm_day = runoff_mm_day.unwrap_or(h.runoff_mm_day);
        h.spillway.release_lps = release_lps.unwrap_or(h.spillway.release_lps);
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
                if !(1.0..=16.).contains(&inputs.relief.peak)
                    || !(4..=18).contains(&inputs.relief.half_pass)
                    || !(0.0..=16.).contains(&inputs.relief.age)
                    || inputs.hydrology.runoff_mm_day > 100
                    || !(50..=8000).contains(&inputs.hydrology.spillway.release_lps)
                {
                    return Err("Terrain draft exceeds the viewer control ranges".into());
                }
                valley.draft = inputs;
            }
            (State::Idle, Edit::Solve(action)) => {
                let inputs = match action {
                    Solve::Preview => valley.draft,
                    Solve::Undo => valley.undo.ok_or("No valley edit to undo")?,
                    Solve::Reset => valley.original,
                };
                // Validate both changes together: neither intermediate river
                // has to fit. Recheck even undo against today's sites and roads.
                let command = Command::Terrain {
                    relief: inputs.relief,
                    hydrology: inputs.hydrology,
                };
                // Fork resident state only. The viewer owns rendering; neither
                // its dispatch VM nor a save recorder belongs on the worker.
                let mut candidate = Box::new(Session {
                    world: world.clone(),
                    closed_road: editor.session.closed_road.clone(),
                    trial: editor.session.trial.clone(),
                    wear: editor.session.wear.clone(),
                    ..Session::default()
                });
                let (tx, result) = mpsc::channel();
                std::thread::Builder::new()
                    .name("valley".into())
                    .spawn(move || {
                        let solved = candidate.execute(command).map(|_| ()).map(|()| candidate);
                        let _ = tx.send(solved);
                    })
                    .map_err(|e| format!("Cannot start valley preview: {e}"))?;
                self.playback.pause();
                valley.state = State::Solving { action, result };
            }
            (State::Preview { .. }, Edit::Commit) => {
                let State::Preview { candidate, .. } =
                    std::mem::replace(&mut valley.state, State::Idle)
                else {
                    unreachable!()
                };
                self.publish_valley(*candidate, Solve::Preview);
            }
            (State::Idle | State::Preview { .. }, Edit::Cancel) => {
                editor.dirty |= matches!(valley.state, State::Preview { .. });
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
        let State::Solving { action, result } = &valley.state else {
            return Ok(());
        };
        let action = *action;
        let solved = match result.recv_timeout(wait) {
            Ok(solved) => solved,
            Err(mpsc::RecvTimeoutError::Timeout) if wait.is_zero() => return Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => return Err("Valley solve timed out".into()),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("Valley worker stopped".into()),
        };
        valley.state = State::Idle;
        match solved {
            Ok(candidate) if matches!(action, Solve::Preview) => {
                let cover = Follow::new(&self.editor.session.world, &candidate.world);
                valley.state = State::Preview { candidate, cover };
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
        let Some(valley) = &self.editor.valley else {
            return;
        };
        let mut inputs = valley.draft;
        let mut command = None;
        let h = &mut inputs.hydrology;
        let r = &mut inputs.relief;
        ui.colored_label(GOLD, format!("Valley · spillway {}", h.spillway.id));
        if self.editor.valley_busy() {
            ui.label(format!(
                "Seed {} · {} m peak\n{} m half-pass · age {} m²\n{} mm/day runoff · {} L/s",
                r.seed, r.peak, r.half_pass, r.age, h.runoff_mm_day, h.spillway.release_lps
            ));
        } else {
            ui.add_enabled_ui(!self.editor.dragging(), |ui| {
                egui::Grid::new("valley").num_columns(2).show(ui, |ui| {
                    ui.label("Land seed");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut r.seed));
                        if ui.button("Next").clicked() {
                            r.seed = r.seed.wrapping_add(1);
                        }
                    });
                    ui.end_row();
                    ui.label("Peak");
                    ui.add(
                        egui::DragValue::new(&mut r.peak)
                            .range(1.0..=16.)
                            .speed(0.1)
                            .suffix(" m"),
                    );
                    ui.end_row();
                    ui.label("Half-pass");
                    ui.add(
                        egui::DragValue::new(&mut r.half_pass)
                            .range(4..=18)
                            .suffix(" m"),
                    );
                    ui.end_row();
                    ui.label("Land age").on_hover_text(
                        "Hillslope creep in m². Older land has rounder crests and softer ledges.",
                    );
                    ui.add(
                        egui::DragValue::new(&mut r.age)
                            .range(0.0..=16.)
                            .speed(0.1)
                            .suffix(" m²"),
                    );
                    ui.end_row();
                    ui.label("Runoff");
                    ui.add(
                        egui::DragValue::new(&mut h.runoff_mm_day)
                            .range(0..=100)
                            .suffix(" mm/day"),
                    );
                    ui.end_row();
                    ui.label("Release");
                    ui.add(
                        egui::DragValue::new(&mut h.spillway.release_lps)
                            .range(50..=8000)
                            .speed(10.)
                            .suffix(" L/s"),
                    );
                    ui.end_row();
                });
            });
        }
        match valley.state {
            State::Idle => {
                let current = Inputs::read(&self.editor.session.world).unwrap();
                if self.editor.session.trial.is_some()
                    && (valley.undo.is_some() || current != valley.original)
                {
                    ui.colored_label(GOLD, "Undo or reset ends this trial");
                }
                ui.add_enabled_ui(!self.editor.dragging(), |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(current != inputs, egui::Button::new("Preview valley"))
                            .clicked()
                        {
                            command = Some(Edit::Solve(Solve::Preview));
                        }
                        if ui
                            .add_enabled(valley.undo.is_some(), egui::Button::new("Undo valley"))
                            .clicked()
                        {
                            command = Some(Edit::Solve(Solve::Undo));
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                current != valley.original,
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
            State::Solving { .. } => {
                ui.label("Checking land and drainage…");
                ui.ctx().request_repaint();
            }
            State::Preview { cover, .. } => {
                ui.colored_label(GOLD, "Preview · not committed");
                if cover.generated > 0 {
                    ui.label(format!(
                        "{} of {} trees and rocks replanted on the new land",
                        cover.moved, cover.generated
                    ));
                }
                if self.editor.session.trial.is_some() {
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
        if ui.button("Frame terrain").clicked() {
            self.navigation.frame_terrain(inputs.relief.side);
        }
        if inputs != valley.draft {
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
