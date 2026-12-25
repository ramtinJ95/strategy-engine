//! The valley panel on a streamed river. New land is baked off the frame
//! thread; the session then takes it with every edit it made, or refuses.
use super::{Survey, Ui};
use crate::{
    regions::{Land, view::Live},
    viewer::{
        Renderer,
        valley::{Draft, Edit, Inputs, Panel, Phase, Solve},
    },
};
use std::{sync::mpsc, time::Duration};

enum State {
    Idle,
    Solving {
        action: Solve,
        result: mpsc::Receiver<Result<Land, String>>,
    },
    /// The new land is shown; the committed session waits, trial paused.
    Preview {
        committed: Box<Live>,
    },
}

pub(super) struct Valley {
    original: Inputs,
    draft: Inputs,
    undo: Option<Inputs>,
    state: State,
    /// Why the last valley edit was refused; the session is unchanged.
    pub(super) error: Option<String>,
}

impl Valley {
    pub fn new(live: &Live) -> Option<Self> {
        let original = Inputs::of(live.cache.editable_land()?);
        Some(Self {
            original,
            draft: original,
            undo: None,
            state: State::Idle,
            error: None,
        })
    }

    pub fn solving(&self) -> bool {
        matches!(self.state, State::Solving { .. })
    }

    /// Solving or holding a preview: no other edit may start.
    pub fn busy(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    pub fn previewing(&self) -> bool {
        matches!(self.state, State::Preview { .. })
    }
}

impl Survey {
    /// The committed session: the preview's held one, or the shown one.
    pub(super) fn committed(&self) -> &Live {
        match &self.valley {
            Some(Valley {
                state: State::Preview { committed },
                ..
            }) => committed,
            _ => &self.live,
        }
    }

    pub fn stage_valley(&mut self, draft: Draft) -> Result<(), String> {
        let valley = self.valley.as_ref().ok_or("Open a river valley")?;
        self.edit_valley(Edit::Stage(draft.apply(valley.draft)?))
    }

    fn edit_valley(&mut self, edit: Edit) -> Result<(), String> {
        let current = Inputs::of(self.committed().cache.land.expect("river land"));
        let valley = self.valley.as_mut().ok_or("Open a river valley")?;
        match (&valley.state, edit) {
            (State::Idle, Edit::Stage(inputs)) => valley.draft = inputs.check()?,
            (State::Idle, Edit::Solve(action)) => {
                if self.live.preparing() {
                    return Err("checking routes".into());
                }
                let inputs = match action {
                    Solve::Preview => valley.draft,
                    Solve::Undo => valley.undo.ok_or("No valley edit to undo")?,
                    Solve::Reset => valley.original,
                };
                let bake = self.live.cache.bake_land(inputs.relief, inputs.hydrology)?;
                let (tx, result) = mpsc::channel();
                std::thread::Builder::new()
                    .name("valley".into())
                    .spawn(move || {
                        let _ = tx.send(bake());
                    })
                    .map_err(|e| format!("Cannot start valley bake: {e}"))?;
                valley.state = State::Solving { action, result };
            }
            (State::Preview { .. }, Edit::Commit) => {
                // The held session and its trial end here.
                valley.state = State::Idle;
                valley.undo = Some(current);
            }
            (State::Idle | State::Preview { .. }, Edit::Cancel) => {
                if let State::Preview { committed } =
                    std::mem::replace(&mut valley.state, State::Idle)
                {
                    self.take_live(*committed);
                }
                let valley = self.valley.as_mut().unwrap();
                valley.draft = current;
            }
            _ => return Err("Finish the current valley edit first".into()),
        }
        Ok(())
    }

    /// Whether the land is no longer the one this valley opened with.
    pub(super) fn land_edited(&self) -> bool {
        let land = self.live.cache.land.map(Inputs::of);
        self.valley
            .as_ref()
            .is_some_and(|valley| land != Some(valley.original))
    }

    fn take_live(&mut self, live: Live) -> Live {
        let pass = crate::generate::PASS;
        if live.roads.lines.get(pass) != self.live.roads.lines.get(pass) {
            // A new seed can move the whole town to another bank or
            // the dry pass. Show the player where it went.
            self.navigation = super::Navigation::survey(&live, live.entrances().len() >= 2);
        }
        self.show_live(live)
    }

    /// Show another session: its doors, roads and regions replace these,
    /// and nothing picked in the one before stays picked.
    pub(super) fn show_live(&mut self, live: Live) -> Live {
        let previous = std::mem::replace(&mut self.live, live);
        self.live.roads.as_work = previous.roads.as_work;
        self.live.entrances_changed = true;
        self.scene_dirty = true;
        self.hud.looked.clear();
        self.catch_up();
        super::controls::Stage::set_selected(self, None);
        previous
    }

    /// Take finished land on the frame thread, which owns the renderer.
    /// Frames never wait; only the driver's settle barrier does.
    pub fn poll_valley(&mut self, renderer: &Renderer, wait: Duration) {
        let Some(Valley {
            state: State::Solving { action, result },
            ..
        }) = &self.valley
        else {
            return;
        };
        // A route check in flight, or a rule at the news of a tick, belongs
        // to the session it was asked of.
        if self.live.preparing() || self.live.hearing() {
            return;
        }
        let action = *action;
        let land = match result.recv_timeout(wait) {
            Ok(land) => land,
            Err(mpsc::RecvTimeoutError::Timeout) => return,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("Valley worker stopped".into()),
        };
        let current = Inputs::of(self.live.cache.land.expect("river land"));
        let next = land
            .and_then(|land| self.live.on_land(land, Some(renderer)))
            .map_err(|why| self.with_sites(&self.with_names(&why)));
        let valley = self.valley.as_mut().unwrap();
        valley.state = State::Idle;
        match next {
            Ok(cache) => {
                let previous = self.take_live(cache);
                let valley = self.valley.as_mut().unwrap();
                match action {
                    Solve::Preview => {
                        valley.state = State::Preview {
                            committed: Box::new(previous),
                        }
                    }
                    Solve::Undo => valley.undo = None,
                    Solve::Reset => valley.undo = Some(current),
                }
                if !matches!(action, Solve::Preview) {
                    valley.draft = Inputs::of(self.live.cache.land.expect("river land"));
                }
            }
            Err(error) => {
                let draft = valley.draft.relief.seed;
                valley.error = Some(
                    if matches!(action, Solve::Preview)
                        && draft != current.relief.seed
                        && self.live.cache.hands_free().is_ok()
                    {
                        if error.starts_with("spillway cannot sustain") {
                            format!(
                                "The river cannot flow safely downhill on seed {draft}. Valley unchanged. Try Next or lower the peak."
                            )
                        } else if error.starts_with("session edit ")
                            || error.starts_with("a saved change")
                        {
                            format!(
                                "Your changes don’t fit seed {draft}. Valley unchanged. Try Next."
                            )
                        } else {
                            format!(
                                "Couldn’t fit the river and town on seed {draft}. Valley unchanged. Try Next or adjust the land."
                            )
                        }
                    } else {
                        error
                    },
                );
            }
        }
    }

    fn siting_notice(&self) -> Option<&'static str> {
        Some(match self.live.cache.crossing_fallback()? {
            crate::Siting::Riverside => "No bridge fits here. The town shares one riverbank.",
            crate::Siting::Pass => "No riverside site fits. The town stands on the dry pass.",
        })
    }

    /// The panel's state for the offscreen driver, with the committed land.
    pub fn valley_state(&self) -> Option<serde_json::Value> {
        let valley = self.valley.as_ref()?;
        let phase = match valley.state {
            State::Idle => "idle",
            State::Solving { .. } => "solving",
            State::Preview { .. } => "preview",
        };
        let harm = self.live.cache.harmed().map(|h| {
            serde_json::json!({
                "site": h.site, "part": h.part, "condition": h.left,
                "struck_by": h.struck_by, "waits": h.waits,
            })
        });
        Some(serde_json::json!({
            "harm": harm.collect::<Vec<_>>(),
            "phase": phase,
            "draft": valley.draft,
            "undo": valley.undo,
            "error": valley.error,
            "notice": self.siting_notice(),
            "land": Inputs::of(self.committed().cache.land?),
            // The shown session's water: the preview's while one is held.
            "river_lps": self.live.cache.river_lps(),
        }))
    }

    pub(super) fn valley_controls(&mut self, ui: &mut Ui) {
        self.brush = None;
        let Some(valley) = &self.valley else { return };
        let committed = self.committed();
        let panel = Panel {
            draft: valley.draft,
            current: Inputs::of(committed.cache.land.expect("river land")),
            original: valley.original,
            undo: valley.undo.is_some(),
            phase: match valley.state {
                State::Idle => Phase::Idle,
                State::Solving { .. } => Phase::Solving,
                State::Preview { .. } => Phase::Preview(None),
            },
            trial: committed.cache.hauling().is_some(),
            locked: self.live.editing_site() || self.live.roads.draft.is_some(),
            centre: self.navigation.camera().target.map(f64::from),
        };
        if let Some(notice) = self.siting_notice() {
            ui.colored_label(super::GOLD, notice);
        }
        let (staged, command, brush) = panel.show(ui);
        self.brush = brush;
        if let Some(error) = &valley.error {
            ui.colored_label(super::GOLD, error);
        }
        for edit in staged.map(Edit::Stage).into_iter().chain(command) {
            let result = self.edit_valley(edit);
            self.valley.as_mut().unwrap().error = result.err();
        }
        if self.valley.as_ref().is_some_and(Valley::solving) {
            ui.ctx().request_repaint();
        }
    }
}
