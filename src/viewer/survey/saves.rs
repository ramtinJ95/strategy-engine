//! Named saves of the live valley. A load builds the saved valley off the
//! frame thread, from its own copy of the land. The running one is held from
//! then on (see `Viewer::gate`): a frame shows the saved one in its place,
//! or says why it cannot, or the player cancels, and it goes on.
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

/// What takes the place of the running valley.
pub(super) enum Next {
    Saved(Box<Live>, SlotReport),
    Game(Box<super::game::Game>),
}

type Built = Result<Next, String>;

#[derive(Default)]
pub(super) struct Saves {
    /// The slot the panel's buttons act on.
    chosen: usize,
    /// The save or new game asked for, as the player knows it, and the thread
    /// that builds it.
    loading: Option<(String, mpsc::Receiver<Built>)>,
    outcome: Option<Outcome>,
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

    /// The save or new game being loaded, as the panel names it.
    pub fn loading(&self) -> Option<String> {
        Some(self.saves.loading.as_ref()?.0.clone())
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

    /// Whether another valley can take the place of this one now.
    pub(super) fn replaceable(&self) -> Result<(), String> {
        self.slots_open()?;
        // The held session has nothing in flight, so replacing it never
        // waits for a route check and none lands in the wrong one.
        if self.live.preparing() {
            return Err("checking routes".into());
        }
        if self.checking_script() {
            return Err("a script is being checked".into());
        }
        Ok(())
    }

    pub(super) fn load(&mut self, slot: &str) -> Result<(), String> {
        self.replaceable()?;
        let build = self.live.cache.load_slot::<Live>(slot, true)?;
        self.replace_with(label(slot), || {
            build().map(|(live, report)| Next::Saved(Box::new(live), report))
        })
    }

    /// Build another valley off the frame thread, and hold this one for it.
    pub(super) fn replace_with(
        &mut self,
        name: String,
        build: impl FnOnce() -> Built + Send + 'static,
    ) -> Result<(), String> {
        let (tx, built) = mpsc::channel();
        std::thread::Builder::new()
            .name("load".into())
            .spawn(move || {
                let _ = tx.send(build());
            })
            .map_err(|e| format!("Cannot start loading: {e}"))?;
        self.saves.loading = Some((name, built));
        Ok(())
    }

    /// Forget the save being loaded, if there is one: nobody listens when
    /// its thread is done.
    pub fn cancel_load(&mut self) {
        self.saves.loading = None;
    }

    pub(super) fn note(&mut self, note: String) {
        self.live.note = Some(note);
        self.live.roads.toast_start = None;
    }

    /// Take a finished load on the frame thread, which owns the renderer.
    /// Frames never wait; only the driver's settle barrier does. Whether the
    /// load has ended, in the saved valley or in an error over this one.
    pub fn poll_load(&mut self, renderer: &Renderer, wait: Duration) -> bool {
        let Some((_, built)) = &self.saves.loading else {
            return false;
        };
        let built = match built.recv_timeout(wait) {
            Ok(built) => built,
            Err(mpsc::RecvTimeoutError::Timeout) => return false,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("Loading stopped".into()),
        };
        self.saves.loading = None;
        let shown = built.and_then(|next| self.show_next(next, renderer));
        if let Err(error) = shown {
            self.live.clear_feedback();
            self.live.error = Some(error);
        }
        true
    }

    fn show_next(&mut self, next: Next, renderer: &Renderer) -> Result<(), String> {
        match next {
            Next::Game(game) => self.begin(game.open(renderer)?),
            Next::Saved(mut live, report) => {
                live.clear_feedback();
                live.cache.lay_base(renderer)?;
                let rule = if self.live.cache.rule().source.is_some() {
                    " · Crews follow the built-in rule"
                } else {
                    ""
                };
                self.show_live(*live);
                self.began_from(label(&report.slot));
                self.playback.pause();
                self.autoplay = false;
                self.hovered = None;
                self.cutaway = None;
                self.hud.asking = None;
                self.note(format!("Loaded {} · Paused{rule}", label(&report.slot)));
                self.saves.outcome = Some(Outcome::Loaded(report));
            }
        }
        Ok(())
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
