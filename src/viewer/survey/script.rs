//! The crew rule of the live valley: pick or edit a script, and apply it.
//! The check runs off the frame thread while play goes on; a frame then
//! switches rules between two ticks, or says why not. Text in the editor
//! is only text until then.
use super::{GOLD, MUTED, Survey, Ui, controls::Control};
use crate::viewer::{egui, hud::SMALL};
use crate::{Rule, Script, script, traffic::Dispatcher, viewer::controls::Stage};
use schemars::JsonSchema;
use serde::Serialize;
use std::{sync::mpsc, time::Duration};

/// A script that was not applied, and what is wrong with it.
#[derive(JsonSchema, Serialize)]
pub(in crate::viewer) struct Refused {
    script: Script,
    reason: String,
}

/// The crew rule, for the offscreen driver.
#[derive(Serialize)]
pub(in crate::viewer) struct State<'a> {
    running: Rule,
    /// Whether a script is being checked.
    checking: bool,
    /// The last script that failed at a decision, and why, until another
    /// rule is applied. The rule before it runs again.
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<&'a script::Failure>,
    /// The last script asked for, when it was not applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    refused: Option<&'a Refused>,
    /// Why no script can be applied here at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    unavailable: Option<&'static str>,
}

type Admitted = Result<Dispatcher, String>;

pub(super) struct Scripts {
    /// The editor's text.
    text: String,
    checking: Option<(Script, mpsc::Receiver<Admitted>)>,
    refused: Option<Refused>,
    /// The failure the player was last told of.
    told: Option<script::Failure>,
}

impl Default for Scripts {
    fn default() -> Self {
        Self {
            text: script::LIBRARY[0].1.into(),
            checking: None,
            refused: None,
            told: None,
        }
    }
}

/// A script's name as the panel shows it.
fn label(name: &str) -> &str {
    match name {
        "built_in" => "Built-in rule",
        "full_loads" => "Full loads",
        "one_carrier" => "One carrier",
        "edited" => "Edited script",
        other => other,
    }
}

/// What is wrong with a script, in the panel's words.
fn explain(reason: &str) -> &str {
    match reason {
        "expected --!strict" => "The first line must be --!strict",
        "expected a scalar DispatchV1 return or guard" => {
            "Use only lines of “if … then return … end” and one last “return …”"
        }
        "missing final return" => "The last line must be “return …”",
        "strict type check failed" => "The type check failed: a load is a number, a test is not",
        "step budget" => "Too many steps for one decision",
        "dispatch call budget" => "Too many decisions in one tick",
        "VM memory" | "dispatch allocated" => "It needs too much memory",
        "VM call" => "It stopped with an error",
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
        // was asked with. The new one comes after.
        if self.live.committing() || self.busy() {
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

    /// Tell the player once when a script failed and another rule went on.
    pub(super) fn tell_failure(&mut self) {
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

    pub(super) fn script_panel(&mut self, ui: &mut Ui) {
        ui.heading("Crew script");
        ui.colored_label(MUTED, "How many units a crew takes on its next trip");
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
        let editor = egui::TextEdit::multiline(&mut self.scripts.text)
            .code_editor()
            .font(egui::FontId::monospace(SMALL))
            .desired_rows(7)
            .desired_width(f32::INFINITY);
        ui.add(editor).labelled_by(title.id);
        ui.colored_label(
            MUTED,
            "crew  capacity  request  source  target  free  unclaimed  delivered  last_eligible",
        );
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
        if let Some(script) = apply {
            self.control(Control::ApplyScript { script });
        }
    }
}
