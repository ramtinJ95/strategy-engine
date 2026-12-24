//! New games in the live valley. Every game starts here: the first one on
//! the valley that comes with the game, any other on that or on a published
//! revision. It is made beside the running one, off the frame thread.
use super::{MUTED, Survey, Ui, controls::Control, hud::Ask, script};
use crate::{
    regions::{
        Action, Retake,
        identity::valley::{self, Lease, Place},
        view::Live,
    },
    scenario::{Scenario, Start},
    viewer::Renderer,
};
use schemars::JsonSchema;
use serde::Serialize;

/// What this game was started on.
#[derive(Clone, JsonSchema, Serialize)]
pub(in crate::viewer) struct Began {
    pub revision: String,
    /// The rule in force at its start, as in `Rule`.
    pub rule: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
}

/// A valley at work on the first tick, without the pages of a renderer.
pub(super) struct Game {
    live: Live,
    began: Began,
    // Drop after Live has joined the region worker.
    lease: Lease,
}

impl Game {
    pub fn new(place: &Place, start: Start) -> Result<Self, String> {
        let (mut cache, lease) = valley::open(place, start.recipe, true)?;
        let rule = cache.apply_rule(start.rule);
        let mut live = Live::over(cache);
        live.take(Action::StartWork {})?;
        live.take(Action::SetDayLength {
            minutes: Some(crate::Environment::DAY_LENGTH),
        })?;
        let sky = &mut live.cache.environment;
        sky.set_weather(Some(crate::Weather::following("afternoon shower")?));
        // Dispatch before the first focus so actor pins participate in it.
        live.take(Action::Step { ticks: 1 })?;
        // Like a script that is applied, one that fails at once is refused.
        if let Some(failed) = live.cache.rule_failed() {
            return Err(format!("its script failed: {}", failed.reason));
        }
        Ok(Self {
            live,
            began: Began {
                revision: start.name,
                rule: rule.name,
                identity: rule.identity,
            },
            lease,
        })
    }

    pub fn open(mut self, renderer: &Renderer) -> Result<Survey, String> {
        self.live.cache.lay_base(renderer)?;
        self.live.clear_feedback();
        let mut survey = Survey::from_live(self.live, self.began.revision.clone());
        survey.began = Some(self.began);
        survey.lease = Some(self.lease);
        survey.autoplay = true;
        Ok(survey)
    }
}

impl Survey {
    /// Build a new game off the frame thread. The running one is held until
    /// it is there, and goes on if it cannot start.
    pub(super) fn new_game(&mut self, revision: Option<String>) -> Result<(), String> {
        self.replaceable()?;
        let place = (self.lease.as_ref().map(Lease::place))
            .ok_or("a new game requires the live valley")?
            .clone();
        let name = revision.clone().unwrap_or_else(|| Start::BUNDLED.into());
        self.replace_with(name, move || {
            let start = match &revision {
                Some(revision) => Scenario::new(&place.revisions)
                    .map_err(|e| e.to_string())?
                    .start(revision),
                None => Start::bundled(),
            };
            let game = start.and_then(|start| Game::new(&place, start));
            let name = revision.as_deref().unwrap_or(Start::BUNDLED);
            game.map(|game| super::saves::Next::Game(Box::new(game)))
                .map_err(|e| format!("{name} cannot start: {e}"))
        })
    }

    /// Show a new game in the place of this one. Only what belongs to the
    /// viewer stays: nothing of the game before can.
    pub(super) fn begin(&mut self, mut next: Self) {
        next.hud = std::mem::take(&mut self.hud);
        next.hud.asking = None;
        next.hud.map = None;
        next.scripts = self.scripts.keep_text();
        next.effects = self.effects;
        next.patience = self.patience;
        let name = &next.began.as_ref().expect("a new game").revision;
        next.note(format!("New game · {name}"));
        *self = next;
    }

    /// Whether the rule in force is the one this game was started on.
    pub(super) fn on_first_rule(&self) -> bool {
        let running = self.live.cache.rule();
        (self.began.as_ref()).is_some_and(|began| began.identity == running.identity)
    }

    /// Where the rule in force came from, in the panel's words.
    pub(super) fn rule_origin(&self) -> Option<String> {
        let began = self.began.as_ref()?;
        Some(match self.on_first_rule() {
            true => format!("The rule that {} starts on", began.revision),
            false => format!(
                "{} starts on: {}",
                began.revision,
                script::label(&began.rule)
            ),
        })
    }

    pub(super) fn game_controls(&mut self, ui: &mut Ui) {
        let Some(place) = self.lease.as_ref().map(Lease::place) else {
            return;
        };
        let revisions = place.revisions.clone();
        ui.collapsing("New game", |ui| {
            let offered =
                std::iter::once(None).chain(Scenario::valleys(&revisions).into_iter().map(Some));
            for revision in offered {
                let name = revision.as_deref().unwrap_or(Start::BUNDLED).to_owned();
                if (ui.selectable_value(&mut self.chosen, revision, name)).changed() {
                    self.hud.asking = None;
                }
            }
            let name = self.chosen.as_deref().unwrap_or(Start::BUNDLED);
            let why = "Leaves the valley you are playing · What you did not save is lost";
            if (self.hud).ask(
                ui,
                Ask::NewGame,
                "Start new game…",
                why,
                &format!("Start {name}"),
            ) {
                let revision = self.chosen.clone();
                self.control(Control::NewGame { revision });
            }
            ui.colored_label(MUTED, format!("Published valleys: {}", revisions.display()));
        });
    }
}
