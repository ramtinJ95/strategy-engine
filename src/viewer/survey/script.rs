//! The rule of the live valley: pick or edit a script, and apply it.
//! The check runs off the frame thread while play goes on; a frame then
//! switches rules between two ticks, or says why not. Text in the editor
//! is only text until then.
use super::super::playback::custody::facts;
use super::{GOLD, MUTED, Survey, Ui, controls::Control};
use crate::viewer::{egui, hud::SMALL};
use crate::{
    Rule, Script,
    regions::Action,
    script,
    traffic::{Dispatcher, custody::Ordered},
    viewer::controls::Stage,
};
use schemars::JsonSchema;
use serde::Serialize;
use std::{sync::mpsc, time::Duration};

/// How tall the text may stand in the panel before it scrolls.
const EDITOR: f32 = 190.;

/// A script that was not applied, and what is wrong with it.
#[derive(JsonSchema, Serialize)]
pub(in crate::viewer) struct Refused {
    script: Script,
    reason: String,
}

/// The rule, for the offscreen driver.
#[derive(Serialize)]
pub(in crate::viewer) struct State<'a> {
    running: Rule,
    /// Whether a script is being checked.
    checking: bool,
    /// How long the running script has been at the news of this tick. The
    /// clock stands for it, and what the player orders comes after.
    #[serde(skip_serializing_if = "Option::is_none")]
    hearing_ms: Option<u64>,
    /// The latest orders that scripts gave in this delivery, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    orders: Vec<Ordered<'a>>,
    /// The last orders of the running script that the engine refused, and
    /// why. It took none of them, and the script goes on.
    #[serde(skip_serializing_if = "Option::is_none")]
    order_refused: Option<&'a script::Refused>,
    /// The last script that failed, at what and why, until another rule is
    /// applied or a delivery starts. The rule before it runs again.
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<&'a script::Failure>,
    /// The last script asked for, when it was not applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    refused: Option<&'a Refused>,
    /// Why no script can be applied here at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    unavailable: Option<String>,
}

type Admitted = Result<Dispatcher, String>;

pub(super) struct Scripts {
    /// The editor's text.
    text: String,
    checking: Option<(Script, mpsc::Receiver<Admitted>)>,
    refused: Option<Refused>,
    /// The failure the player was last told of.
    told: Option<script::Failure>,
    /// Why orders were refused, as the player was last told.
    told_refusal: Option<String>,
}

impl Default for Scripts {
    fn default() -> Self {
        Self {
            text: script::LIBRARY[0].1.into(),
            checking: None,
            refused: None,
            told: None,
            told_refusal: None,
        }
    }
}

/// A script's name as the panel shows it.
fn label(name: &str) -> &str {
    match name {
        "built_in" => "Built-in rule",
        "full_loads" => "Full loads",
        "one_carrier" => "One carrier",
        "keep_stocked" => "Keep stocked",
        "feed_the_short" => "Feed the short",
        "lookout" => "Lookout",
        "edited" => "Edited script",
        other => other,
    }
}

/// What is wrong with a script, in the panel's words.
fn explain(reason: &str) -> &str {
    match reason {
        "expected --!strict" => "The first line must be --!strict",
        "step budget" => "Too many steps in one tick · Does a loop never end?",
        "VM memory" => "It needs too much memory",
        "expected one number" | "expected a u32 load" => "A load must be one whole number",
        "load exceeds stock, demand or crew capacity" => {
            "It asks for more than the crew, the stock or the order has"
        }
        "cannot skip the last eligible request" => "It returned 0 with no other job left to take",
        "checker unavailable" => "The script checker is missing",
        other => other,
    }
}

impl Survey {
    pub fn script_state(&self) -> State<'_> {
        State {
            running: self.live.cache.rule(),
            checking: self.scripts.checking.is_some(),
            hearing_ms: (self.live.cache.hearing_for()).map(|t| t.as_millis() as u64),
            orders: {
                let given = self.live.cache.orders().rev().filter(|o| o.by.is_some());
                let mut latest: Vec<_> = given.take(8).collect();
                latest.reverse();
                latest
            },
            order_refused: self.live.cache.order_refused(),
            failed: self.live.cache.rule_failed(),
            refused: self.scripts.refused.as_ref(),
            unavailable: script::unavailable(),
        }
    }

    pub(super) fn checking_script(&self) -> bool {
        self.scripts.checking.is_some()
    }

    pub(super) fn apply_script(&mut self, script: Script) -> Result<(), String> {
        if let Some(why) = self.live.locked {
            return Err(why.into());
        }
        if self.checking_script() {
            return Err("a script is being checked".into());
        }
        if self.live.committing() {
            return Err("checking routes".into());
        }
        let (tx, admitted) = mpsc::channel();
        let asked = script.clone();
        let jobs = self.live.cache.tryout();
        std::thread::Builder::new()
            .name("script".into())
            .spawn(move || {
                let _ = tx.send(script.admit(jobs));
            })
            .map_err(|e| format!("Cannot check the script: {e}"))?;
        self.scripts.refused = None;
        self.scripts.checking = Some((asked, admitted));
        Ok(())
    }

    /// Switch to a checked rule, or keep the one in force and the reason.
    /// Frames never wait; only the driver does.
    pub fn poll_script(&mut self, wait: Duration) {
        // A delivery being started, or land being tried, has the rule it
        // was asked with. The new one comes after, as it does while the rule
        // in force is still at the news of a tick.
        if self.live.committing() || self.live.hearing() || self.busy() {
            return;
        }
        let Some((_, admitted)) = &self.scripts.checking else {
            return;
        };
        let admitted = match admitted.recv_timeout(wait) {
            Ok(admitted) => admitted,
            Err(mpsc::RecvTimeoutError::Timeout) => return,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("the check stopped".into()),
        };
        let (script, _) = self.scripts.checking.take().expect("a script in check");
        match admitted {
            Ok(rule) => {
                let rule = self.live.cache.apply_rule(rule);
                self.live.error = None;
                self.note(format!("Crews now follow: {}", label(&rule.name)));
            }
            Err(reason) => {
                self.live.error = Some(format!("Script not applied: {}", explain(&reason)));
                self.scripts.refused = Some(Refused { script, reason });
            }
        }
    }

    /// Tell the player once when a script failed and another rule went on,
    /// or when the engine refuses its orders, once for each reason in turn.
    pub(super) fn tell_trouble(&mut self) {
        let refused = self.live.cache.order_refused();
        let why = refused.map(|r| &r.reason);
        if why != self.scripts.told_refusal.as_ref() {
            self.scripts.told_refusal = why.cloned();
            if let Some(why) = &self.scripts.told_refusal {
                let name = self.live.cache.rule().name;
                self.note(format!("{} · Order refused · {why}", label(&name)));
            }
        }
        let failed = self.live.cache.rule_failed();
        if failed == self.scripts.told.as_ref() {
            return;
        }
        self.scripts.told = failed.cloned();
        if let Some(failed) = &self.scripts.told {
            self.note(format!(
                "{} failed · {} · Crews now follow: {}",
                label(&failed.name),
                explain(&failed.reason),
                label(&self.live.cache.rule().name),
            ));
        }
    }

    /// An order as the player would say it.
    fn command(&self, order: &Action) -> String {
        if let Action::Reorder { request, units } = order
            && let Some(board) = self.live.cache.delivery().and_then(|t| t.supply.as_ref())
            && let Some(r) = board.requests.get(*request)
        {
            let site = self.site_name(&r.demand.to);
            return format!("{units} more {} to {site}", r.demand.good);
        }
        facts(order, &self.names())
    }

    pub(super) fn script_panel(&mut self, ui: &mut Ui) {
        ui.heading("Crew script");
        ui.colored_label(
            MUTED,
            "What crews take, and what is ordered when a load comes in, a need is not met or time has passed",
        );
        let running = self.live.cache.rule();
        ui.label(match running.tick {
            Some(tick) => format!("Running: {} · since tick {tick}", label(&running.name)),
            None => format!("Running: {}", label(&running.name)),
        });
        ui.separator();
        ui.horizontal(|ui| {
            for (name, text) in script::LIBRARY {
                let shown = self.scripts.text == text;
                if ui.selectable_label(shown, label(name)).clicked() {
                    self.scripts.text = text.into();
                }
            }
        });
        let title = ui.colored_label(MUTED, "Script text");
        egui::ScrollArea::vertical()
            .id_salt("script text")
            .max_height(EDITOR)
            .show(ui, |ui| {
                let editor = egui::TextEdit::multiline(&mut self.scripts.text)
                    .code_editor()
                    .font(egui::FontId::monospace(SMALL))
                    .desired_rows(7)
                    .desired_width(f32::INFINITY);
                ui.add(editor).labelled_by(title.id);
            });
        if let Some(api) = script::api() {
            ui.collapsing("What a script can use", |ui| {
                ui.colored_label(
                    MUTED,
                    "No library: no math, string, table, os, print or error",
                );
                egui::ScrollArea::vertical()
                    .id_salt("script api")
                    .max_height(EDITOR)
                    .show(ui, |ui| {
                        let text = egui::RichText::new(api).monospace().size(SMALL);
                        ui.add(egui::Label::new(text).wrap());
                    });
            });
        }
        let missing = script::unavailable();
        let checking = self.checking_script();
        let mut apply = None;
        ui.horizontal(|ui| {
            let ready = !checking && !self.busy() && !self.live.committing();
            let button = egui::Button::new("Apply script");
            if ui.add_enabled(ready && missing.is_none(), button).clicked() {
                apply = Some(Script::Source(self.scripts.text.clone()));
            }
            let button = egui::Button::new("Use built-in rule");
            let scripted = running.source.is_some();
            if ui.add_enabled(ready && scripted, button).clicked() {
                apply = Some(Script::BuiltIn);
            }
        });
        if checking {
            ui.colored_label(MUTED, "Checking…");
        } else if let Some(missing) = missing {
            ui.colored_label(GOLD, missing);
        } else if let Some(refused) = &self.scripts.refused {
            ui.colored_label(GOLD, format!("Not applied · {}", explain(&refused.reason)));
            ui.colored_label(MUTED, "Crews keep the running rule");
        }
        if let Some(failed) = self.live.cache.rule_failed() {
            let (name, why) = (label(&failed.name), explain(&failed.reason));
            ui.colored_label(
                GOLD,
                format!("{name} failed at tick {} · {why}", failed.tick),
            );
            ui.colored_label(MUTED, "Crews went on with the rule before it");
        }
        if let Some(order) = self.live.cache.orders().rev().find(|o| o.by.is_some()) {
            let command = self.command(order.order);
            ui.label(format!("Last order: {command} · tick {}", order.tick));
        }
        if let Some(refused) = self.live.cache.order_refused() {
            let tick = refused.by.on.tick();
            ui.colored_label(
                GOLD,
                format!("Order refused at tick {tick} · {}", refused.reason),
            );
        }
        if let Some(script) = apply {
            self.control(Control::ApplyScript { script });
        }
    }
}
