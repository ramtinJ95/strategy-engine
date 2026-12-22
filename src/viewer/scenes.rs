//! Built-in play scenes. Switching parks a whole session, not a save/load.
use super::{Mode, Viewer, egui};
use std::path::PathBuf;

#[derive(
    Clone,
    Copy,
    Debug,
    Eq,
    PartialEq,
    Hash,
    serde::Deserialize,
    serde::Serialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinScene {
    Valley,
    Terrace,
}

pub(super) enum Host {
    Native,
    Driver,
}

impl Host {
    pub fn cache_root(&self) -> Result<Option<PathBuf>, String> {
        if cfg!(test) {
            return Ok(None);
        }
        if matches!(self, Self::Driver) {
            return std::env::var_os("STRATEGY_DRIVE_CACHE")
                .map(|path| {
                    let root = PathBuf::from(path);
                    if !root.is_absolute() {
                        return Err("STRATEGY_DRIVE_CACHE requires an absolute directory".into());
                    }
                    Ok(root.join("strategy-engine"))
                })
                .transpose();
        }
        user_dir("XDG_CACHE_HOME", ["Library/Caches", ".cache"])
            .map(Some)
            .ok_or_else(|| "no user cache directory for Riverside Valley".into())
    }

    /// Where the valley's saves are kept. A cache may be cleared at any
    /// time; saves may not. The driver keeps its own beside its cache.
    pub fn save_root(&self) -> Result<Option<PathBuf>, String> {
        if cfg!(test) || matches!(self, Self::Driver) {
            return Ok(None);
        }
        let data = ["Library/Application Support", ".local/share"];
        user_dir("XDG_DATA_HOME", data)
            .map(|dir| Some(dir.join("saves")))
            .ok_or_else(|| "no user data directory for saves".into())
    }
}

/// This game's directory under a user directory: the one the variable
/// names, or its usual place in the home, on macOS or elsewhere.
fn user_dir(variable: &str, [mac, other]: [&str; 2]) -> Option<PathBuf> {
    std::env::var_os(variable)
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            let place = if cfg!(target_os = "macos") {
                mac
            } else {
                other
            };
            std::env::home_dir().map(|home| home.join(place))
        })
        .map(|dir| dir.join("strategy-engine"))
}

impl Viewer {
    pub(super) fn scene(&self) -> Option<BuiltinScene> {
        self.parked.as_ref()?;
        Some(match self.mode {
            Mode::Survey(_) => BuiltinScene::Valley,
            Mode::Edit(_) => BuiltinScene::Terrace,
        })
    }

    fn can_switch(&self) -> bool {
        match &self.mode {
            Mode::Survey(s) => s.ready(),
            Mode::Edit(w) => !w.editor.dragging(),
        }
    }

    pub(super) fn select_scene(&mut self, scene: BuiltinScene) -> Result<(), String> {
        if self.scene() == Some(scene) {
            return Ok(());
        }
        if !self.can_switch() {
            return Err("finish the current edit or wait for the valley to settle".into());
        }
        let other = self
            .parked
            .as_mut()
            .ok_or("scene switch requires the built-in valley")?;
        std::mem::swap(&mut self.mode, other);
        self.renderer.restart_passes();
        // Both views draw into the same target. Invalidate the picture, not
        // either scene's geometry, camera or already resident region pages.
        match &mut self.mode {
            Mode::Edit(w) => {
                w.rendered = None;
                w.playback.advanced = None;
            }
            Mode::Survey(s) => {
                s.displayed = None;
                s.playback.advanced = None;
            }
        }
        self.rebase = true;
        Ok(())
    }

    pub(super) fn scene_controls(&mut self, ui: &mut egui::Ui) {
        let Some(active) = self.scene() else { return };
        // The sidebar precedes this frame's camera and streaming update.
        // Paint once more when it enables the switch, even if play is paused.
        if !self.can_switch() {
            ui.ctx().request_repaint();
        }
        ui.horizontal(|ui| {
            for (scene, label) in [
                (BuiltinScene::Valley, "Live valley"),
                (BuiltinScene::Terrace, "Terrace"),
            ] {
                if ui
                    .add_enabled(
                        self.can_switch(),
                        egui::Button::selectable(active == scene, label),
                    )
                    .clicked()
                {
                    self.select_scene(scene).expect("enabled scene switch");
                    ui.ctx().request_repaint();
                }
            }
        });
    }
}

// Build the initial package and prepare the delivery off the UI thread.
// The offscreen driver waits for the same Viewer::new before accepting input.
pub(super) enum Opening {
    Loading(std::sync::mpsc::Receiver<Result<Box<Viewer>, String>>),
    Ready(Box<Viewer>),
    Failed(String),
}

impl eframe::App for Opening {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if let Self::Loading(rx) = self {
            match rx.try_recv() {
                Ok(Ok(viewer)) => *self = Self::Ready(viewer),
                Ok(Err(error)) => *self = Self::Failed(error),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    *self = Self::Failed("Valley preparation stopped".into())
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        match self {
            Self::Ready(viewer) => viewer.ui(ui, frame),
            state => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(super::INK))
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(ui.available_height() * 0.4);
                            ui.heading(
                                egui::RichText::new("Riverside Valley")
                                    .size(27.)
                                    .color(egui::Color32::WHITE),
                            );
                            ui.add_space(12.);
                            if let Self::Failed(error) = state {
                                ui.colored_label(super::GOLD, error.as_str());
                            } else {
                                ui.add(egui::Spinner::new().color(super::GOLD));
                                ui.add_space(8.);
                                ui.colored_label(
                                    super::MUTED,
                                    "Preparing terrain, roads and the first delivery…",
                                );
                            }
                        });
                    });
            }
        }
    }
}
