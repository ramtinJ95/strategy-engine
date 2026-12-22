//! Built-in scenes. Switching parks a whole session, not a save/load.
use super::{Mode, Survey, Viewer, controls::Stage, egui, hud};
use crate::{
    regions::Land,
    showcase::{Exhibit, Registry},
};
use std::{path::PathBuf, sync::mpsc, time::Duration};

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
    /// Every building kit side by side.
    Buildings,
    /// Every wall, tower and gate kit side by side.
    Barriers,
    /// Every bridge and stair kit across one river's land.
    Crossings,
}

impl BuiltinScene {
    pub(super) const ALL: [Self; 5] = [
        Self::Valley,
        Self::Terrace,
        Self::Buildings,
        Self::Barriers,
        Self::Crossings,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Valley => "Live valley",
            Self::Terrace => "Terrace",
            Self::Buildings => "Building kits",
            Self::Barriers => "Wall kits",
            Self::Crossings => "Crossing kits",
        }
    }

    /// The kit registry a comparison shows.
    fn registry(self) -> Option<Registry> {
        match self {
            Self::Valley | Self::Terrace => None,
            Self::Buildings => Some(Registry::Buildings),
            Self::Barriers => Some(Registry::Barriers),
            Self::Crossings => Some(Registry::Crossings),
        }
    }
}

type Kits = Result<(Land, Vec<Exhibit>), String>;

/// The built-in scenes besides the shown one. Each keeps its session, camera
/// and clock while it is away. A comparison is built when first asked for.
pub(super) struct Scenes {
    shown: BuiltinScene,
    parked: Vec<(BuiltinScene, Mode)>,
    /// The comparison asked for, shown once it is built.
    opening: Option<(BuiltinScene, mpsc::Receiver<Kits>)>,
    /// Whether the Terrace's sidebar shows the menu.
    open: bool,
}

impl Scenes {
    /// The valley is shown and the Terrace waits.
    pub fn new(terrace: Mode) -> Self {
        Self {
            shown: BuiltinScene::Valley,
            parked: vec![(BuiltinScene::Terrace, terrace)],
            opening: None,
            open: false,
        }
    }

    /// Whether a scene shows as soon as it is picked.
    pub fn at_hand(&self, scene: BuiltinScene) -> bool {
        self.parked.iter().any(|p| p.0 == scene)
    }

    /// The choice of scenes. Returns the one picked.
    pub fn menu(&self, ui: &mut egui::Ui, enabled: bool) -> Option<BuiltinScene> {
        let opening = self.opening.as_ref().map(|o| o.0);
        let mut picked = None;
        for scene in BuiltinScene::ALL {
            if scene == BuiltinScene::Buildings {
                ui.separator();
            }
            let text = match opening {
                Some(o) if o == scene => format!("{} · opening…", scene.label()),
                _ => scene.label().to_owned(),
            };
            let button = egui::Button::selectable(self.shown == scene, text);
            let size = egui::vec2(ui.available_width(), 32.);
            if ui.add_enabled(enabled, button.min_size(size)).clicked() {
                picked = Some(scene);
            }
        }
        picked
    }
}

pub(super) enum Host {
    Native,
    Driver,
}

impl Host {
    pub fn cache_root(self) -> Result<Option<PathBuf>, String> {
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
        let path = std::env::var_os("XDG_CACHE_HOME")
            .or_else(|| std::env::var_os("LOCALAPPDATA"))
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::home_dir().map(|home| {
                    home.join(if cfg!(target_os = "macos") {
                        "Library/Caches"
                    } else {
                        ".cache"
                    })
                })
            })
            .ok_or("no user cache directory for Riverside Valley")?;
        Ok(Some(path.join("strategy-engine")))
    }
}

impl Viewer {
    pub(super) fn scene(&self) -> Option<BuiltinScene> {
        self.scenes.as_ref().map(|s| s.shown)
    }

    pub(super) fn opening_scene(&self) -> bool {
        self.scenes.as_ref().is_some_and(|s| s.opening.is_some())
    }

    fn can_switch(&self) -> bool {
        match &self.mode {
            Mode::Survey(s) => s.ready(),
            Mode::Edit(w) => !w.editor.dragging(),
        }
    }

    /// Show another scene; the menu, its key and `--drive` all come here.
    /// A comparison not built yet follows from [`Self::poll_scene`].
    pub(super) fn select_scene(&mut self, scene: BuiltinScene) -> Result<(), String> {
        let ready = self.can_switch();
        let scenes = self
            .scenes
            .as_mut()
            .ok_or("scene switch requires the built-in valley")?;
        if scenes.shown == scene {
            scenes.opening = None;
            return Ok(());
        }
        if !ready {
            return Err("finish the current edit or wait for the valley to settle".into());
        }
        if scenes.opening.as_ref().is_some_and(|o| o.0 == scene) {
            return Ok(());
        }
        scenes.opening = None;
        if let Some(i) = scenes.parked.iter().position(|p| p.0 == scene) {
            let (_, mode) = scenes.parked.swap_remove(i);
            self.show_scene(scene, mode);
            return Ok(());
        }
        let registry = scene.registry().expect("play scenes are always parked");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let built = registry
                .build()
                .and_then(|show| Ok((show.bake()?, show.exhibits)));
            // Nobody listens once the player picked something else.
            let _ = tx.send(built);
        });
        scenes.opening = Some((scene, rx));
        Ok(())
    }

    /// Show the comparison being built when it is ready, waiting for it up
    /// to `wait`.
    pub(super) fn poll_scene(&mut self, wait: Duration) -> Result<(), String> {
        if !self.can_switch() {
            return Ok(());
        }
        let Some((scene, rx)) = self.scenes.as_ref().and_then(|s| s.opening.as_ref()) else {
            return Ok(());
        };
        let scene = *scene;
        let built = match rx.recv_timeout(wait) {
            Err(mpsc::RecvTimeoutError::Timeout) => return Ok(()),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("building it stopped".into()),
            Ok(built) => built,
        };
        self.scenes.as_mut().expect("an opening scene").opening = None;
        let view = match &self.mode {
            Mode::Edit(w) => w.navigation.camera().size,
            Mode::Survey(s) => s.navigation.camera().size,
        };
        let mut survey = built
            .and_then(|(land, kits)| Survey::kits(land, kits, scene.label(), view, &self.renderer))
            .map_err(|e| format!("{} cannot open: {e}", scene.label()))?;
        if let Mode::Survey(s) = &mut self.mode {
            // Hiding the interface while it opened was meant for the view
            // the player gets, not the one they leave.
            survey.set_interface(!s.interface_hidden())?;
            s.set_interface(true)?;
            s.set_drawer(None)?;
        }
        self.show_scene(scene, Mode::Survey(Box::new(survey)));
        Ok(())
    }

    fn show_scene(&mut self, scene: BuiltinScene, mode: Mode) {
        let scenes = self.scenes.as_mut().expect("built-in scenes");
        let left = std::mem::replace(&mut self.mode, mode);
        let from = std::mem::replace(&mut scenes.shown, scene);
        scenes.parked.push((from, left));
        scenes.open = false;
        self.renderer.restart_passes();
        // Every scene draws into the same target. Invalidate the picture,
        // not the scene's geometry, camera or already resident region pages.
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
    }

    pub(super) fn scene_controls(&mut self, ui: &mut egui::Ui) {
        let enabled = self.can_switch();
        let Some(scenes) = &mut self.scenes else {
            return;
        };
        // The sidebar precedes this frame's camera and streaming update.
        // Paint once more when it enables the switch, even if play is paused.
        if !enabled {
            ui.ctx().request_repaint();
        }
        let first = ui.ctx().current_pass_index() == 0;
        let key = first && ui.input(|i| hud::SCENES.hit(i));
        let button = egui::Button::selectable(scenes.open, hud::SCENES.label("Scenes"));
        if ui.add(button).clicked() || key {
            scenes.open = !scenes.open;
        }
        let picked = match scenes.open {
            true => scenes.menu(ui, enabled),
            false => None,
        };
        if let Some(scene) = picked {
            self.select_scene(scene).expect("enabled scene switch");
            ui.ctx().request_repaint();
        }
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
