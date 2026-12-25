use super::{MUTED, Survey, Ui, controls::Control, hud::Ask};
use crate::{
    regions::{SlotReport, view::Live},
    viewer::Renderer,
};
use schemars::JsonSchema;
use serde::Serialize;
use std::{sync::mpsc, time::Duration};

const SLOTS: [&str; 3] = ["slot1", "slot2", "slot3"];

/// The last save or load, for the offscreen driver.
#[derive(JsonSchema, Serialize)]
#[serde(tag = "did", rename_all = "snake_case")]
pub(in crate::viewer) enum Outcome {
    Saved(SlotReport),
    Loaded(SlotReport),
}

pub(super) enum Next {
    Saved(Box<Live>, SlotReport),
    Game(Box<super::game::Game>),
}

type Built = Result<Next, String>;

#[derive(Default)]
pub(super) struct Saves {
    chosen: usize,
    loading: Option<(String, mpsc::Receiver<Built>)>,
    outcome: Option<Outcome>,
}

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

    pub fn loading(&self) -> Option<String> {
        Some(self.saves.loading.as_ref()?.0.clone())
    }

    fn slots_open(&self) -> Result<(), String> {
        self.live.locked.map_or(Ok(()), |why| Err(why.into()))
    }

    pub(super) fn save(&mut self, slot: &str) -> Result<(), String> {
        self.slots_open()?;
        // An order still being checked comes first, and is in the save.
        self.live.settle();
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

    pub fn cancel_load(&mut self) {
        self.saves.loading = None;
    }

    pub(super) fn note(&mut self, note: String) {
        self.live.note = Some(note);
        self.live.roads.toast_start = None;
    }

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
                let before = self.live.cache.rule();
                self.show_live(*live);
                self.began_from(label(&report.slot));
                let rule = self.loaded_rule(&before);
                self.playback.pause();
                self.autoplay = false;
                self.hover = super::Hover::Nothing;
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
                ui.colored_label(MUTED, "Keeps layout, delivery, rule and time");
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
