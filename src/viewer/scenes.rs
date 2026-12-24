//! Built-in scenes. Switching parks a whole session, not a save/load.
use super::{Control, Drawer, Mode, Survey, Viewer, egui, hud};
use crate::{
    regions::Land,
    showcase::{Exhibit, Registry},
};
use egui::Rect;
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
}

impl Scenes {
    /// The valley is shown and the Terrace waits.
    pub fn new(terrace: Mode) -> Self {
        Self {
            shown: BuiltinScene::Valley,
            parked: vec![(BuiltinScene::Terrace, terrace)],
            opening: None,
        }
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

/// How long a window's frame waits for a rule in Luau. See `Cache::patience`.
pub(super) const FRAME_WAIT: std::time::Duration = std::time::Duration::from_millis(2);

impl Host {
    pub fn patience(&self) -> Option<std::time::Duration> {
        matches!(self, Self::Native).then_some(FRAME_WAIT)
    }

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
        self.scenes.as_ref().map(|s| s.shown)
    }

    /// The comparison being built.
    pub(super) fn opening(&self) -> Option<BuiltinScene> {
        self.scenes.as_ref()?.opening.as_ref().map(|o| o.0)
    }

    /// The save being loaded, as the player knows it.
    fn loading(&self) -> Option<String> {
        match &self.mode {
            Mode::Survey(s) => s.loading(),
            Mode::Edit(_) => None,
        }
    }

    /// The one gate of a scene about to be left, for another scene or for a
    /// save of its own: until that one is shown, fails or is cancelled, the
    /// scene gets no frame, no input and no command.
    pub(super) fn gate(&self) -> Result<(), String> {
        if self.opening().is_some() {
            return Err("wait for the scene to open, or cancel it".into());
        }
        if self.loading().is_some() {
            return Err("another valley is loading: wait for it, or cancel it".into());
        }
        Ok(())
    }

    /// Show what the scene is held for when it is ready, waiting for it up
    /// to `wait`.
    pub(super) fn poll(&mut self, wait: Duration) -> Result<(), String> {
        if let Mode::Survey(s) = &mut self.mode
            && s.loading().is_some()
        {
            if s.poll_load(&self.renderer, wait) {
                self.resume();
            }
            return Ok(());
        }
        self.poll_scene(wait)
    }

    /// Stay in the held scene, which goes on from where it was.
    fn stay(&mut self) {
        if let Mode::Survey(s) = &mut self.mode {
            s.cancel_load();
        }
        if let Some(scenes) = &mut self.scenes {
            scenes.opening = None;
        }
        self.resume();
    }

    /// Run a control from outside the scene's own interface.
    pub(super) fn control(&mut self, control: Control) -> Result<(), String> {
        if let Err(held) = self.gate() {
            if control != (Control::CancelWait {}) {
                return Err(held);
            }
            self.stay();
            return Ok(());
        }
        if self.sound.set(&control)? {
            return Ok(());
        }
        let menu = Some(Drawer::Scenes);
        if self.scenes.is_none() && matches!(&control, Control::Drawer { panel } if *panel == menu)
        {
            return Err("scenes require the built-in valley".into());
        }
        self.mode.control(control);
        Ok(())
    }

    pub(super) fn toggle_scenes(&mut self) -> Result<(), String> {
        let menu = Some(Drawer::Scenes);
        let panel = menu.filter(|_| self.mode.shown().drawer() != menu);
        self.control(Control::Drawer { panel })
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
        // While a scene opens, another pick replaces it.
        if self.opening().is_none() {
            self.gate()?;
        }
        let ready = self.can_switch();
        let scenes = self
            .scenes
            .as_mut()
            .ok_or("scene switch requires the built-in valley")?;
        if scenes.shown == scene {
            if scenes.opening.is_some() {
                return self.control(Control::CancelWait {});
            }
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
        self.mode.stage().set_drawer(None)
    }

    /// Show the comparison being built when it is ready, waiting for it up
    /// to `wait`.
    fn poll_scene(&mut self, wait: Duration) -> Result<(), String> {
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
        let opened =
            built.and_then(|(land, kits)| Survey::kits(land, kits, scene.label(), &self.renderer));
        let survey = match opened {
            Ok(survey) => survey,
            Err(e) => {
                self.resume();
                return Err(format!("{} cannot open: {e}", scene.label()));
            }
        };
        self.show_scene(scene, Mode::Survey(Box::new(survey)));
        Ok(())
    }

    fn show_scene(&mut self, scene: BuiltinScene, mode: Mode) {
        // A scene is left with its menu closed.
        let closed = self.mode.stage().set_drawer(None);
        debug_assert!(closed.is_ok());
        let scenes = self.scenes.as_mut().expect("built-in scenes");
        let left = std::mem::replace(&mut self.mode, mode);
        let from = std::mem::replace(&mut scenes.shown, scene);
        scenes.parked.push((from, left));
        self.resume();
    }

    /// Take up a parked scene where it was left.
    fn resume(&mut self) {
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
        if self.scenes.is_none() {
            return;
        }
        // The sidebar precedes this frame's camera and streaming update.
        // Paint once more when it enables the switch, even if play is paused.
        if !enabled {
            ui.ctx().request_repaint();
        }
        let open = self.mode.shown().drawer() == Some(Drawer::Scenes);
        let button = egui::Button::selectable(open, hud::SCENES.label("Scenes"));
        if ui.add(button).clicked() {
            self.toggle_scenes().expect("the menu of built-in scenes");
        }
        let scenes = self.scenes.as_ref().expect("built-in scenes");
        if let Some(scene) = open.then(|| scenes.menu(ui, enabled)).flatten() {
            self.select_scene(scene).expect("enabled scene switch");
            ui.ctx().request_repaint();
        }
    }

    /// While the scene is held: its last picture, what it waits for and
    /// Cancel, with the Scenes menu while one opens. Nothing else reads
    /// input. `None` once a scene is shown.
    pub(super) fn show_waiting(&mut self, ui: &mut egui::Ui) -> Result<Option<Rect>, String> {
        if self.gate().is_ok() {
            return Ok(None);
        }
        if ui.ctx().current_pass_index() == 0 {
            // Cancel and a press on the menu win over a scene that is ready
            // in the same frame, and the key ends here.
            let pressed = ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
            if ui.input(|i| hud::CANCEL.hit(i)) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                self.control(Control::CancelWait {})?;
            } else if !pressed && let Err(error) = self.poll(Duration::ZERO) {
                self.mode.stage().report(Some(error));
            }
        }
        if self.gate().is_ok() {
            return Ok(None);
        }
        let opening = self.opening();
        let loading = self.loading();
        let mut cancel = false;
        let mut menu = |ui: &mut egui::Ui| {
            let picked = opening.and_then(|_| {
                let picked = self.scenes.as_ref()?.menu(ui, true);
                ui.separator();
                picked
            });
            cancel = ui.button(hud::CANCEL.label("Cancel")).clicked();
            picked
        };
        let picked = match &self.mode {
            Mode::Survey(_) => {
                let drawer = match opening {
                    Some(_) => Drawer::Scenes,
                    None => Drawer::Scenario,
                };
                super::survey::waiting(ui, drawer, menu).flatten()
            }
            Mode::Edit(_) => {
                super::sidebar_panel()
                    .show(ui, |ui| {
                        let _ = ui.selectable_label(true, hud::SCENES.label("Scenes"));
                        menu(ui)
                    })
                    .inner
            }
        };
        let rect = ui.available_rect_before_wrap();
        let text = match loading {
            Some(slot) => format!("Loading {slot}…"),
            None => opening_text(opening),
        };
        self.paint_picture(ui, rect, Some(text));
        if cancel {
            self.control(Control::CancelWait {})?;
        } else if let Some(scene) = picked {
            self.select_scene(scene)?;
        }
        ui.ctx().request_repaint_after(Duration::from_millis(50));
        Ok(Some(rect))
    }

    /// The last picture drawn, and over it what it still waits for.
    pub(super) fn paint_picture(&self, ui: &egui::Ui, rect: Rect, waiting: Option<String>) {
        if let Some((_, id)) = &self.surface {
            let whole = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.));
            ui.painter().image(*id, rect, whole, egui::Color32::WHITE);
        }
        let Some(text) = waiting else { return };
        let font = egui::FontId::proportional(hud::BODY);
        let text = ui.painter().layout_no_wrap(text, font, super::GOLD);
        let plate = Rect::from_center_size(rect.center(), text.size() + egui::vec2(24., 16.));
        ui.painter().rect_filled(plate, 6., super::INK);
        let at = plate.min + egui::vec2(12., 8.);
        ui.painter().galley(at, text, super::GOLD);
    }
}

pub(super) fn opening_text(scene: Option<BuiltinScene>) -> String {
    match scene {
        Some(scene) => format!("Opening {}…", scene.label()),
        None => "Opening…".into(),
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
