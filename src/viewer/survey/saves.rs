//! Named saves of the live valley. A load builds the saved valley off the
//! frame thread, from its own copy of the land; a frame then shows it in
//! place of the running one, between two ticks, or says why it cannot.
use super::{MUTED, Survey, Ui, controls::Control, hud::Ask};
use crate::{
    regions::{SlotReport, view::Live},
    viewer::Renderer,
};
use schemars::JsonSchema;
use serde::Serialize;
use std::{sync::mpsc, time::Duration};

/// The slots the Scenario panel offers. A command can name any other.
const SLOTS: [&str; 3] = ["slot1", "slot2", "slot3"];

/// The last save or load, for the offscreen driver.
#[derive(JsonSchema, Serialize)]
#[serde(tag = "did", rename_all = "snake_case")]
pub(in crate::viewer) enum Outcome {
    Saved(SlotReport),
    Loaded(SlotReport),
}

type Built = Result<(Live, SlotReport), String>;

#[derive(Default)]
pub(super) struct Saves {
    /// The slot the panel's buttons act on.
    chosen: usize,
    loading: Option<mpsc::Receiver<Built>>,
    outcome: Option<Outcome>,
}

impl Saves {
    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }
}

/// A slot as the panel names it: `slot2` is Slot 2, any other its own name.
fn label(slot: &str) -> String {
    match SLOTS.iter().position(|name| *name == slot) {
        Some(n) => format!("Slot {}", n + 1),
        None => slot.to_owned(),
    }
}

impl Survey {
    pub fn slot_outcome(&self) -> Option<&Outcome> {
        self.saves.outcome.as_ref()
    }

    /// Why this scene cannot be saved or replaced now.
    fn slots_open(&self) -> Result<(), String> {
        match self.live.locked {
            Some(why) => Err(why.into()),
            None if self.live.committing() => Err("checking routes".into()),
            None => Ok(()),
        }
    }

    pub(super) fn save(&mut self, slot: &str) -> Result<(), String> {
        self.slots_open()?;
        let report = self.live.cache.save_slot(slot)?;
        // The land is the plan's. Say so before the player relies on it.
        let land = if self.land_edited() {
            " · Loads only on this changed land"
        } else {
            ""
        };
        self.note(format!("Saved to {}{land}", label(slot)));
        self.saves.outcome = Some(Outcome::Saved(report));
        Ok(())
    }

    pub(super) fn load(&mut self, slot: &str) -> Result<(), String> {
        self.slots_open()?;
        let build = self.live.cache.load_slot::<Live>(slot, true)?;
        let (tx, built) = mpsc::channel();
        std::thread::Builder::new()
            .name("load".into())
            .spawn(move || {
                let _ = tx.send(build());
            })
            .map_err(|e| format!("Cannot start loading: {e}"))?;
        self.saves.loading = Some(built);
        self.note(format!("Loading {}…", label(slot)));
        Ok(())
    }

    fn note(&mut self, note: String) {
        self.live.note = Some(note);
        self.live.roads.toast_start = None;
    }

    /// Take a finished load on the frame thread, which owns the renderer.
    /// Frames never wait; only the driver's settle barrier does.
    pub fn poll_load(&mut self, renderer: &Renderer, wait: Duration) {
        let Some(built) = &self.saves.loading else {
            return;
        };
        // Dropping the running session would wait for its route check.
        if self.live.preparing() {
            return;
        }
        let built = match built.recv_timeout(wait) {
            Ok(built) => built,
            Err(mpsc::RecvTimeoutError::Timeout) => return,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("Loading stopped".into()),
        };
        self.saves.loading = None;
        let ready = built.and_then(|(mut live, report)| {
            live.clear_feedback();
            live.cache.lay_base(renderer)?;
            Ok((live, report))
        });
        match ready {
            Ok((live, report)) => {
                self.show_live(live);
                self.playback.pause();
                self.autoplay = false;
                self.selected = None;
                self.refitting = false;
                self.hovered = None;
                self.cutaway = None;
                self.hud.asking = None;
                let paused = if report.tick.is_some() {
                    " · Paused"
                } else {
                    ""
                };
                self.note(format!("Loaded {}{paused}", label(&report.slot)));
                self.saves.outcome = Some(Outcome::Loaded(report));
            }
            Err(error) => {
                self.live.clear_feedback();
                self.live.error = Some(error);
            }
        }
    }

    pub(super) fn save_controls(&mut self, ui: &mut Ui) {
        ui.separator();
        ui.horizontal(|ui| {
            for (n, slot) in SLOTS.iter().enumerate() {
                if (ui.selectable_value(&mut self.saves.chosen, n, label(slot))).changed() {
                    self.hud.asking = None;
                }
            }
        });
        let slot = SLOTS[self.saves.chosen];
        let used = self.live.cache.saved_in(slot);
        let name = label(slot);
        let save = if used {
            let yes = format!("Replace {name}");
            let why = "Writes over the slot";
            self.hud.ask(ui, Ask::Replace, "Replace save…", why, &yes)
        } else {
            ui.horizontal(|ui| {
                let save = ui.button("Save").clicked();
                ui.colored_label(MUTED, "Keeps layout, delivery and time");
                save
            })
            .inner
        };
        let load = used && {
            let why = "Leaves the valley you are playing";
            (self.hud).ask(ui, Ask::Load, "Load…", why, &format!("Load {name}"))
        };
        let slot = slot.to_owned();
        if save {
            self.control(Control::Save { slot });
        } else if load {
            self.control(Control::Load { slot });
        }
    }
}
