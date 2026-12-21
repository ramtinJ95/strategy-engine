//! View controls shared by every scene. A control is one typed command,
//! applied by one handler to whichever stage is shown; the sidebar, keys and
//! `--drive` all reach it here, so a new control lands in every scene.
use super::{GOLD, Ui, egui};
use crate::{Environment, Site};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(tag = "control", rename_all = "snake_case", deny_unknown_fields)]
pub enum Control {
    /// Set the shown scene's civil minute. Each scene keeps its own clock.
    SetTime {
        #[schemars(range(min = 0, max = 1439))]
        #[serde(deserialize_with = "crate::environment::read_minute")]
        minute: u16,
    },
    /// Select a site by ID, or clear the selection with null.
    Select { id: Option<String> },
    /// Lift one roof (or reveal one tunnel), or lower it again with null.
    Cutaway { id: Option<String> },
}

/// What a scene exposes to the shared controls. The resident editor and the
/// streamed valley each implement it over their own session.
pub(super) trait Stage {
    fn environment(&self) -> Environment;
    /// Run the scene's own typed clock command.
    fn set_time(&mut self, minute: u16) -> Result<(), String>;
    /// An unfinished edit owns the clock and selection until it ends.
    fn busy(&self) -> bool;
    /// A placed site, or None when it is unknown or not loaded.
    fn site(&self, id: &str) -> Option<&Site>;
    fn tunnel(&self, _id: &str) -> bool {
        false
    }
    fn selected(&self) -> Option<&str>;
    fn cutaway(&self) -> Option<&str>;
    fn set_selected(&mut self, id: Option<String>);
    fn set_cutaway(&mut self, id: Option<String>);
    fn report(&mut self, error: Option<String>);
}

/// The single handler. A refusal leaves the stage unchanged.
pub(super) fn apply(stage: &mut dyn Stage, control: Control) -> Result<(), String> {
    if stage.busy() {
        return Err("finish the current edit first".into());
    }
    match control {
        Control::SetTime { minute } => stage.set_time(minute)?,
        Control::Select { id } => {
            if let Some(id) = &id
                && stage.site(id).is_none()
            {
                return Err(format!("no loaded site: {id}"));
            }
            stage.set_selected(id);
        }
        Control::Cutaway { id } => {
            if let Some(id) = &id
                && !stage.tunnel(id)
            {
                crate::check_roof_lift(id, stage.site(id))?;
            }
            stage.set_cutaway(id);
        }
    }
    Ok(())
}

/// Apply from the UI or driver and show the outcome in the scene's error line.
pub(super) fn run(stage: &mut dyn Stage, control: Control) {
    let result = apply(stage, control);
    stage.report(result.err());
}

/// View-control keys, read once per frame for whichever stage is shown.
pub(super) fn keys(ui: &Ui, stage: &mut dyn Stage) {
    if ui.input(|i| super::pressed_once(i, egui::Key::L)) && !stage.busy() {
        let toggle = toggle_roof(stage);
        run(stage, toggle);
        ui.ctx().request_repaint();
    }
}

/// L: lift the selected building's roof, or lower whatever is lifted.
pub(super) fn toggle_roof(stage: &dyn Stage) -> Control {
    let id = stage
        .selected()
        .filter(|id| stage.site(id).is_some_and(|s| s.supports_cutaway()))
        .filter(|id| stage.cutaway() != Some(id));
    Control::Cutaway {
        id: id.map(str::to_owned),
    }
}

/// Lift or lower one building's roof. Open halls have nothing to lift.
pub(super) fn roof_button(ui: &mut Ui, stage: &dyn Stage, id: &str) -> Option<Control> {
    let site = stage.site(id).filter(|s| s.supports_cutaway())?;
    if site.open_roof() {
        ui.label("Open roof");
        return None;
    }
    let lifted = stage.cutaway() == Some(id);
    let label = if lifted {
        "Lower roof   L"
    } else {
        "Lift roof   L"
    };
    ui.button(label).clicked().then(|| Control::Cutaway {
        id: (!lifted).then(|| id.to_owned()),
    })
}

/// Keep a roof lifted elsewhere visible and reversible.
pub(super) fn lower_other_roof(ui: &mut Ui, stage: &dyn Stage) -> Option<Control> {
    let id = stage.cutaway()?;
    (stage.selected() != Some(id)
        && !stage.tunnel(id)
        && ui.button(format!("Lower roof: {id}")).clicked())
    .then_some(Control::Cutaway { id: None })
}

// A single step is handled below the clock. Refresh just its text in
// place, preserving label order without replaying input or drawing twice.
fn clock_heading(ui: &mut Ui, current: u16) -> impl FnOnce(&Ui, u16) + use<> {
    let title = |m: u16| super::heading_text(&format!("TIME   {:02}:{:02}", m / 60, m % 60));
    let slot = ui.ctx().graphics_mut(|g| g.entry(ui.layer_id()).next_idx());
    let label = ui.label(title(current));
    ui.add_space(6.);
    move |ui, minute| {
        if minute != current && ui.is_rect_visible(label.rect) {
            let text = egui::WidgetText::from(title(minute)).into_galley(
                ui,
                None,
                ui.available_width(),
                egui::FontSelection::Default,
            );
            ui.painter()
                .set(slot, egui::Shape::galley(label.rect.min, text, GOLD));
        }
    }
}

/// The F6 clock panel, identical in every scene.
pub(super) fn daylight(ui: &mut Ui, stage: &mut dyn Stage) -> impl FnOnce(&Ui, u16) + use<> {
    let current = stage.environment().minute();
    let mut minute = current;
    let refresh = clock_heading(ui, current);
    ui.add_enabled_ui(!stage.busy(), |ui| {
        ui.horizontal_wrapped(|ui| {
            for (label, time) in [
                ("Dawn", 420),
                ("10:00", 600),
                ("Noon", Environment::NOON),
                ("14:00", 840),
                ("Dusk", 1020),
                ("Night", 1320),
            ] {
                if ui.selectable_label(current == time, label).clicked() {
                    minute = time;
                }
            }
        });
        ui.horizontal(|ui| {
            if ui
                .add_enabled(current > Environment::FIRST, egui::Button::new("-1m"))
                .clicked()
            {
                minute -= 1;
            }
            ui.add(
                egui::Slider::new(&mut minute, Environment::FIRST..=Environment::LAST)
                    .show_value(false),
            );
            if ui
                .add_enabled(current < Environment::LAST, egui::Button::new("+1m"))
                .clicked()
            {
                minute += 1;
            }
        });
    });
    if minute != current {
        run(stage, Control::SetTime { minute });
    }
    refresh
}
