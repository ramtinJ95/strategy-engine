//! The viewer's own sound switches, the same in every scene. What there is to
//! hear follows from the shown scene; see [`crate::sound`].
use super::{Control, MUTED, Ui, egui, speaker::Speaker};
use crate::sound::Levels;
use serde::Serialize;
use std::collections::BTreeMap;

pub(super) struct Sound {
    on: bool,
    /// In percent.
    volume: u8,
    /// Opened by the first frame of a window that has sound on. A script
    /// asks for samples instead.
    speaker: Option<Speaker>,
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            on: true,
            volume: 80,
            speaker: None,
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
    /// Samples that were no number and were left out. More than 0 is a bug.
    faults: u32,
    levels_db: BTreeMap<&'static str, Option<f32>>,
}

impl Sound {
    /// Take a control if it is about sound. The panel and the driver both
    /// come here.
    pub fn set(&mut self, control: &Control) -> Result<bool, String> {
        match *control {
            Control::Sound { on } => {
                // Turned on again, it looks for a lost device once more.
                if on && !self.on {
                    self.speaker.take_if(|s| !s.sounds());
                }
                self.on = on;
            }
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

    /// Let the window's device play this from now on.
    pub fn play(&mut self, levels: Levels) {
        let master = self.master();
        if self.on && self.speaker.is_none() {
            self.speaker = Some(Speaker::open());
        }
        if let Some(speaker) = &mut self.speaker {
            speaker.play(levels, master);
        }
    }

    pub fn output(&self) -> &'static str {
        (self.speaker.as_ref()).map_or(super::speaker::NO_OUTPUT, Speaker::says)
    }

    /// `faults` are those of the mix that a script listens to.
    pub fn report(&self, levels: &Levels, faults: u32) -> Report {
        Report {
            on: self.on,
            volume: self.volume,
            output: self.output().to_owned(),
            faults,
            levels_db: levels.report(),
        }
    }

    #[cfg(test)]
    pub fn with(speaker: Speaker) -> Self {
        Self {
            speaker: Some(speaker),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub fn speaker(&self) -> Option<&Speaker> {
        self.speaker.as_ref()
    }

    /// The rows under the time and light panel.
    pub fn rows(&mut self, ui: &mut Ui) {
        let mut change = None;
        ui.horizontal(|ui| {
            let mut percent = self.volume;
            // In line with the rows above: a name, a slider, a reading.
            let [name, reading] = [98., 66. + 48.];
            let rest = ui.available_width() - name - reading;
            ui.spacing_mut().slider_width = (rest - 3. * ui.spacing().item_spacing.x).max(60.);
            let left = egui::Layout::left_to_right(egui::Align::Center);
            let label = ui.allocate_ui_with_layout(egui::vec2(name, 24.), left, |ui| {
                ui.set_min_width(name);
                ui.label("Volume").id
            });
            let slider = egui::Slider::new(&mut percent, 0..=100).suffix(" %");
            if ui.add(slider).labelled_by(label.inner).changed() {
                change = Some(Control::Volume { percent });
            }
        });
        ui.horizontal(|ui| {
            let mut on = self.on;
            if ui.checkbox(&mut on, "Sound").changed() {
                change = Some(Control::Sound { on });
            }
            let mut says = self.output().to_owned();
            let faults = self.speaker.as_ref().map_or(0, Speaker::faults);
            if faults > 0 {
                says += &format!(", {faults} samples left out");
            }
            ui.label(egui::RichText::new(says).color(MUTED))
                .on_hover_text("Turn sound off and on to look for a device again");
        });
        if let Some(control) = change {
            self.set(&control).expect("the slider keeps to its range");
        }
    }
}
