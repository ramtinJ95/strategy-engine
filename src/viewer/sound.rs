//! The viewer's own sound switches, the same in every scene. What there is to
//! hear follows from the shown scene; see [`crate::sound`].
use super::{Control, MUTED, Ui, egui};
use crate::sound::Levels;
use serde::Serialize;
use std::collections::BTreeMap;

/// What the panel and a reply say where nothing can play.
const NO_OUTPUT: &str = "No sound output";

pub(super) struct Sound {
    on: bool,
    /// In percent.
    volume: u8,
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            on: true,
            volume: 80,
        }
    }
}

/// The switches, where it plays, and each source's level in dB below full
/// output before the volume; null where it is silent.
#[derive(Default, Serialize)]
pub(super) struct Report {
    on: bool,
    volume: u8,
    output: String,
    levels_db: BTreeMap<&'static str, Option<f32>>,
}

impl Sound {
    /// Take a control if it is about sound. The panel and the driver both
    /// come here.
    pub fn set(&mut self, control: &Control) -> Result<bool, String> {
        match *control {
            Control::Sound { on } => self.on = on,
            Control::Volume { percent } if percent > 100 => {
                return Err("volume takes 0 to 100 %".into());
            }
            Control::Volume { percent } => self.volume = percent,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The share of the mix that is let through.
    pub fn master(&self) -> f32 {
        f32::from(u8::from(self.on) * self.volume) / 100.
    }

    pub fn output(&self) -> &str {
        NO_OUTPUT
    }

    pub fn report(&self, levels: &Levels) -> Report {
        Report {
            on: self.on,
            volume: self.volume,
            output: self.output().to_owned(),
            levels_db: levels.report(),
        }
    }

    /// The rows under the time and light panel.
    pub fn rows(&mut self, ui: &mut Ui) {
        let mut change = None;
        ui.horizontal(|ui| {
            let mut on = self.on;
            if ui.checkbox(&mut on, "Sound").changed() {
                change = Some(Control::Sound { on });
            }
            let mut percent = self.volume;
            let name = ui.label("Volume").id;
            let slider = egui::Slider::new(&mut percent, 0..=100).suffix(" %");
            if ui.add(slider).labelled_by(name).changed() {
                change = Some(Control::Volume { percent });
            }
        });
        ui.label(egui::RichText::new(self.output()).color(MUTED));
        if let Some(control) = change {
            self.set(&control).expect("the slider keeps to its range");
        }
    }
}
