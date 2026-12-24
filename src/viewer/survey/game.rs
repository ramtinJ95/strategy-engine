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

/// What the valley that is played came from.
#[derive(Clone, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::viewer) enum Origin {
    /// A new game on this revision.
    Revision(String),
    /// A save, as the player knows it. It does not say which revision its
    /// game was started on.
    Save(String),
}

impl Origin {
    /// What the player knows it by, which is also the heading of the game.
    fn name(&self) -> &str {
        let (Self::Revision(name) | Self::Save(name)) = self;
        name
    }
}

/// How the valley that is played began.
#[derive(Clone, JsonSchema, Serialize)]
pub(in crate::viewer) struct Began {
    #[serde(flatten)]
    pub from: Origin,
    /// The rule in force then, as in `Rule`.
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
                from: Origin::Revision(start.name),
                rule: rule.name,
                identity: rule.identity,
            },
            lease,
        })
    }

    pub fn open(mut self, renderer: &Renderer) -> Result<Survey, String> {
        self.live.cache.lay_base(renderer)?;
        self.live.clear_feedback();
        let title = self.began.from.name().to_owned();
        let mut survey = Survey::from_live(self.live, title);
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
        next.scripts = self.scripts.carry(next.live.cache.rule().source);
        next.effects = self.effects;
        next.patience = self.patience;
        next.note(format!("New game · {}", next.title));
        *self = next;
    }

    /// A loaded save is no game on the revision that was played before it.
    pub(super) fn began_from(&mut self, save: String) {
        let rule = self.live.cache.rule();
        let from = Origin::Save(save);
        from.name().clone_into(&mut self.title);
        self.began = Some(Began {
            from,
            rule: rule.name,
            identity: rule.identity,
        });
    }

    /// What the panel calls a rule. A revision's own script goes by the
    /// name of the revision, for nobody edited it.
    pub(super) fn rule_name(&self, name: &str, identity: Option<&str>) -> String {
        match &self.began {
            Some(Began {
                from: Origin::Revision(revision),
                identity: Some(own),
                ..
            }) if name == "edited" && identity == Some(own) => format!("{revision}'s rule"),
            _ => script::label(name).into(),
        }
    }

    pub(super) fn running_rule(&self) -> String {
        let rule = self.live.cache.rule();
        self.rule_name(&rule.name, rule.identity.as_deref())
    }

    /// Whether the rule in force is the one that this valley began with.
    pub(super) fn on_first_rule(&self) -> bool {
        let running = self.live.cache.rule();
        (self.began.as_ref()).is_some_and(|began| began.identity == running.identity)
    }

    /// The same after a load.
    pub(super) fn on_loaded_rule(&self) -> bool {
        let from = self.began.as_ref().map(|began| &began.from);
        matches!(from, Some(Origin::Save(_))) && self.on_first_rule()
    }

    /// Where the rule in force came from, in the panel's words.
    pub(super) fn rule_origin(&self) -> Option<String> {
        let began = self.began.as_ref()?;
        // The save had another, which is said beside it.
        if self.live.cache.rule_unfit().is_some_and(|u| u.in_force) {
            return None;
        }
        let rule = self.rule_name(&began.rule, began.identity.as_deref());
        Some(match (&began.from, self.on_first_rule()) {
            (Origin::Revision(name), true) => format!("The rule that {name} starts on"),
            (Origin::Revision(name), false) => format!("{name} starts on: {rule}"),
            (Origin::Save(name), true) => format!("The rule of {name}, as you loaded it"),
            (Origin::Save(name), false) => format!("{name} was loaded with: {rule}"),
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
