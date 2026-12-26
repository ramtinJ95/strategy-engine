mod comparison;
mod controls;
use controls::Stage;
pub use controls::{Control, Drawer};
pub mod drive;
mod editor;
mod format;
mod geometry;
mod heatmap;
mod hud;
mod navigation;
mod playback;
mod probe;
mod profiler;
mod recording;
#[cfg(test)]
pub(crate) use recording::Recorder;
mod scenes;
mod sound;
mod speaker;
pub use scenes::BuiltinScene;
mod survey;
use survey::Survey;
#[cfg(test)]
mod tests;
mod valley;
mod village;

use crate::{
    Camera,
    render::{Frame, Geometry, Renderer, Scene, Target},
};
use editor::Editor;
use eframe::egui::{self, Color32, Key, PointerButton, Rect, RichText, Stroke, Ui};
use glam::{Vec2, Vec3};
use navigation::Navigation;
use playback::Playback;
use probe::Probe;
use profiler::{Profiler, Sample};
use std::{
    path::Path,
    sync::{Arc, mpsc},
    time::Instant,
};

const INK: Color32 = Color32::from_rgb(27, 36, 39);
const MUTED: Color32 = Color32::from_rgb(162, 181, 180);
const GOLD: Color32 = Color32::from_rgb(248, 204, 120);

const WINDOW_SIZE: [u32; 2] = [1160, 740];
const MIN_WINDOW_SIZE: [u32; 2] = [790, 590];
type Registry = Arc<egui::epaint::mutex::RwLock<eframe::egui_wgpu::Renderer>>;

enum Source {
    Valley,
    Editor(Box<Editor>),
    Regions(std::path::PathBuf),
}

pub enum Input<'a> {
    Terrace,
    Scene(Option<&'a Path>),
    Slot {
        root: &'a Path,
        revision: &'a str,
        slot: &'a str,
    },
}

impl Input<'_> {
    fn open(self) -> Result<Source, String> {
        match self {
            Self::Terrace => Ok(Source::Editor(Box::new(Editor::terrace()))),
            Self::Scene(scene) => open(scene),
            Self::Slot {
                root,
                revision,
                slot,
            } => {
                let scenario = crate::scenario::Scenario::new(root).map_err(|e| e.to_string())?;
                Ok(Source::Editor(Box::new(Editor::slot(
                    Arc::new(scenario),
                    revision,
                    slot,
                )?)))
            }
        }
    }

    pub fn run(self, screenshot: Option<&Path>) -> Result<(), String> {
        run_native(self.open()?, screenshot)
    }
}

fn open(scene: Option<&Path>) -> Result<Source, String> {
    let Some(path) = scene else {
        return Ok(Source::Valley);
    };
    // Selecting the script itself explicitly applies it before tick zero.
    // Opening any ordinary scene never looks for a companion file.
    if path.extension().is_some_and(|s| s == "luau") {
        #[cfg(not(feature = "luau-dispatch"))]
        return Err("selecting a .luau draft requires the luau-dispatch feature".into());

        #[cfg(feature = "luau-dispatch")]
        {
            let session = crate::Session::dispatch_draft(path)?;
            let text =
                std::fs::read_to_string(path.with_extension("jsonl")).map_err(|e| e.to_string())?;
            return Ok(Source::Editor(Box::new(Editor::replay(&text, session)?)));
        }
    }
    if path.extension().is_some_and(|s| s == "sqlite") {
        return Ok(Source::Regions(path.to_owned()));
    }
    let source = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let editor = if path.extension().is_some_and(|s| s == "json") {
        Editor::map(&source)?
    } else {
        Editor::load(&source)?
    };
    Ok(Source::Editor(Box::new(editor)))
}

pub fn run(scene: Option<&Path>, screenshot: Option<&Path>) -> Result<(), String> {
    Input::Scene(scene).run(screenshot)
}

fn run_native(source: Source, screenshot: Option<&Path>) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(WINDOW_SIZE.map(|n| n as f32))
        .with_min_inner_size(MIN_WINDOW_SIZE.map(|n| n as f32));
    if let Source::Regions(path) = &source {
        viewport = viewport.with_title(format!("Strategy Engine - {}", survey::package_name(path)));
    }
    let mut wgpu_options = eframe::egui_wgpu::WgpuConfiguration::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut wgpu_options.wgpu_setup {
        // Time each scene pass for F4 where the adapter can, and take its
        // own sample counts so the scene can run 8x MSAA.
        let base = setup.device_descriptor.clone();
        setup.device_descriptor = Arc::new(move |adapter| {
            let mut desc = base(adapter);
            desc.required_features |= adapter.features()
                & (wgpu::Features::TIMESTAMP_QUERY | crate::render::MULTISAMPLE_FEATURES);
            desc
        });
    }
    let options = eframe::NativeOptions {
        viewport,
        wgpu_options,
        ..Default::default()
    };
    eframe::run_native(
        "Strategy Engine",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            let state = cc
                .wgpu_render_state
                .as_ref()
                .ok_or("viewer requires wgpu")?;
            let msaa = crate::render::Multisample::choose(&state.adapter, &state.device);
            if msaa.fallback.is_some() {
                eprintln!("{}", msaa.label());
            }
            let renderer = Renderer::with_device(
                state.device.clone(),
                state.queue.clone(),
                format!("{:?}", state.adapter.get_info().backend),
                msaa,
            )?;
            let registry = state.renderer.clone();
            if matches!(source, Source::Valley) {
                let (send, receive) = mpsc::channel();
                let ctx = cc.egui_ctx.clone();
                let screenshot = screenshot.map(|_| tx);
                std::thread::Builder::new()
                    .name("open-valley".into())
                    .spawn(move || {
                        let result =
                            Viewer::new(source, renderer, registry, 2048, scenes::Host::Native);
                        let result = match result {
                            Ok(mut viewer) => {
                                viewer.screenshot = screenshot;
                                Ok(Box::new(viewer))
                            }
                            Err(e) => {
                                if let Some(tx) = screenshot {
                                    let _ = tx.send(Err(e.clone()));
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                                Err(e)
                            }
                        };
                        let _ = send.send(result);
                        ctx.request_repaint();
                    })?;
                return Ok(Box::new(scenes::Opening::Loading(receive)));
            }
            let mut viewer = Viewer::new(source, renderer, registry, 2048, scenes::Host::Native)?;
            viewer.screenshot = screenshot.map(|_| tx);
            Ok(Box::new(viewer))
        }),
    )
    .map_err(|e| e.to_string())?;
    if let Some(path) = screenshot {
        let image = rx
            .try_recv()
            .map_err(|_| "viewer closed before the screenshot arrived")??;
        let file =
            std::fs::File::create_new(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut png = png::Encoder::new(file, image.width() as u32, image.height() as u32);
        png.set_color(png::ColorType::Rgba);
        let mut writer = png.write_header().map_err(|e| e.to_string())?;
        writer
            .write_image_data(bytemuck::cast_slice(image.pixels()))
            .map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
    }
    Ok(())
}

struct Viewer {
    renderer: Renderer,
    viewport_limit: u32,
    registry: Registry,
    mode: Mode,
    scenes: Option<scenes::Scenes>,
    rebase: bool,
    daylight_panel: bool,
    graphics_panel: bool,
    profiler: Profiler,
    sound: sound::Sound,
    recording: recording::Recorder,
    stats: crate::DrawStats,
    surface: Option<(Target, egui::TextureId)>,
    screenshot: Option<mpsc::Sender<Result<Arc<egui::ColorImage>, String>>>,
    at_tick: bool,
    holding: bool,
}

enum Mode {
    Edit(Box<Workbench>),
    Survey(Box<Survey>),
}

trait SceneHost {
    fn stage(&mut self) -> &mut dyn Stage;
    fn shown(&self) -> &dyn Stage;
    fn control(&mut self, control: Control);
    fn effects(&self) -> crate::render::Effects;
    fn owed(&self) -> Option<bool>;
    fn present(
        &mut self,
        renderer: &mut Renderer,
        target: &Target,
        recording: &mut recording::Recorder,
    ) -> Option<(crate::DrawStats, bool)>;
    fn last_frame(&self) -> &crate::render::Frame;
    fn surface_current(&self) -> f32;
    fn turning_pieces(&self) -> u32;
    fn playback(&self) -> &Playback;
    fn playback_mut(&mut self) -> &mut Playback;
    fn brush(&self) -> Option<&crate::Stroke>;
    fn stage_valley(&mut self, draft: valley::Draft) -> Result<(), String>;
    fn valley_state(&self) -> Option<serde_json::Value>;
    fn can_switch(&self) -> bool;
    fn invalidate(&mut self);
    fn camera(&self) -> Option<Camera>;
    fn traffic(&self) -> Option<&crate::traffic::Traffic>;
    fn error(&self) -> Option<&str>;
}

impl SceneHost for Workbench {
    fn stage(&mut self) -> &mut dyn Stage {
        &mut self.editor
    }
    fn shown(&self) -> &dyn Stage {
        &self.editor
    }
    fn control(&mut self, control: Control) {
        if let Some(look) = controls::run(&mut self.editor, control) {
            self.navigation.focus(look.target, look.elevation);
        }
    }
    fn effects(&self) -> crate::render::Effects {
        self.editor.effects
    }
    fn owed(&self) -> Option<bool> {
        self.owed
    }
    fn present(
        &mut self,
        renderer: &mut Renderer,
        target: &Target,
        recording: &mut recording::Recorder,
    ) -> Option<(crate::DrawStats, bool)> {
        Workbench::present(self, renderer, target, recording)
    }
    fn last_frame(&self) -> &crate::render::Frame {
        &self.last_frame
    }
    fn surface_current(&self) -> f32 {
        self.geometry.as_ref().map_or(0., Scene::surface_current)
    }
    fn turning_pieces(&self) -> u32 {
        self.geometry.as_ref().map_or(0, Scene::turning_pieces)
    }
    fn playback(&self) -> &Playback {
        &self.playback
    }
    fn playback_mut(&mut self) -> &mut Playback {
        &mut self.playback
    }
    fn brush(&self) -> Option<&crate::Stroke> {
        self.brush.as_ref()
    }
    fn stage_valley(&mut self, draft: valley::Draft) -> Result<(), String> {
        Workbench::stage_valley(self, draft)
    }
    fn valley_state(&self) -> Option<serde_json::Value> {
        self.editor
            .valley
            .as_ref()
            .map(|valley| serde_json::to_value(valley).expect("valley state serializes"))
    }
    fn can_switch(&self) -> bool {
        !self.editor.dragging()
    }
    fn invalidate(&mut self) {
        self.rendered = None;
        self.playback.advanced = None;
    }
    fn camera(&self) -> Option<Camera> {
        Some(self.navigation.camera())
    }
    fn traffic(&self) -> Option<&crate::traffic::Traffic> {
        self.editor.session.traffic()
    }
    fn error(&self) -> Option<&str> {
        self.editor.error.as_deref()
    }
}

impl SceneHost for Survey {
    fn stage(&mut self) -> &mut dyn Stage {
        self
    }
    fn shown(&self) -> &dyn Stage {
        self
    }
    fn control(&mut self, control: Control) {
        Survey::control(self, control);
    }
    fn effects(&self) -> crate::render::Effects {
        self.effects
    }
    fn owed(&self) -> Option<bool> {
        self.owed
    }
    fn present(
        &mut self,
        renderer: &mut Renderer,
        target: &Target,
        recording: &mut recording::Recorder,
    ) -> Option<(crate::DrawStats, bool)> {
        Survey::present(self, renderer, target, recording)
    }
    fn last_frame(&self) -> &crate::render::Frame {
        Survey::last_frame(self)
    }
    fn surface_current(&self) -> f32 {
        self.live.cache.scene().surface_current()
    }
    fn turning_pieces(&self) -> u32 {
        self.live.cache.scene().turning_pieces()
    }
    fn playback(&self) -> &Playback {
        &self.playback
    }
    fn playback_mut(&mut self) -> &mut Playback {
        &mut self.playback
    }
    fn brush(&self) -> Option<&crate::Stroke> {
        self.brush.as_ref()
    }
    fn stage_valley(&mut self, draft: valley::Draft) -> Result<(), String> {
        Survey::stage_valley(self, draft)
    }
    fn valley_state(&self) -> Option<serde_json::Value> {
        Survey::valley_state(self)
    }
    fn can_switch(&self) -> bool {
        self.ready()
    }
    fn invalidate(&mut self) {
        self.displayed = None;
        self.playback.advanced = None;
    }
    fn camera(&self) -> Option<Camera> {
        self.displayed
    }
    fn traffic(&self) -> Option<&crate::traffic::Traffic> {
        self.live.cache.delivery()
    }
    fn error(&self) -> Option<&str> {
        self.live.error.as_deref()
    }
}

impl Mode {
    fn edit(&self) -> Option<&Workbench> {
        match self {
            Self::Edit(w) => Some(w),
            Self::Survey(_) => None,
        }
    }

    fn survey(&self) -> Option<&Survey> {
        match self {
            Self::Survey(s) => Some(s),
            Self::Edit(_) => None,
        }
    }

    fn host(&self) -> &dyn SceneHost {
        match self {
            Self::Edit(w) => w.as_ref(),
            Self::Survey(s) => s.as_ref(),
        }
    }

    fn host_mut(&mut self) -> &mut dyn SceneHost {
        match self {
            Self::Edit(w) => w.as_mut(),
            Self::Survey(s) => s.as_mut(),
        }
    }

    fn stage(&mut self) -> &mut dyn Stage {
        self.host_mut().stage()
    }

    fn control(&mut self, control: Control) {
        self.host_mut().control(control);
    }

    fn effects(&self) -> crate::render::Effects {
        self.host().effects()
    }

    fn shown(&self) -> &dyn Stage {
        self.host().shown()
    }
}

struct DimLimits {
    id: String,
    world_gen: u64,
    site: crate::Site,
    size: [std::ops::RangeInclusive<f64>; 2],
    wall: Option<std::ops::RangeInclusive<f64>>,
    rise: Option<std::ops::RangeInclusive<f64>>,
}

struct Workbench {
    editor: Editor,
    navigation: Navigation,
    probe: Probe,
    playback: Playback,
    geometry: Option<Geometry>,
    rendered: Option<(Camera, Option<String>, u16)>,
    owed: Option<bool>,
    frame: Frame,
    last_frame: Frame,
    brush: Option<crate::Stroke>,
    world_gen: u64,
    dim_limits: Option<DimLimits>,
}

const SCENE_CONTROLS: f32 = 230.;

fn sidebar_panel() -> egui::Panel {
    egui::Panel::left("tools")
        .exact_size(244.)
        .resizable(false)
        .frame(egui::Frame::NONE.fill(INK).inner_margin(18))
}

fn heading_text(title: &str) -> RichText {
    RichText::new(title).strong()
}

fn heading(ui: &mut Ui, title: &str) {
    ui.label(heading_text(title));
    ui.add_space(6.);
}

// With the other dimensions fixed the valid steps are contiguous: a
// smaller span can foul the door, a larger footprint can crowd a neighbour.
// Search from each end towards the known-good (possibly off-grid) value.
fn kit_limits(
    site: &crate::Site,
    current: f64,
    range: std::ops::RangeInclusive<f64>,
    mut fits: impl FnMut(&mut crate::Site, f64) -> bool,
) -> std::ops::RangeInclusive<f64> {
    if site.construction.is_none() {
        return range;
    }
    let mut trial = site.clone();
    let mut limit = |end: f64| {
        let mut bad = (end * 10.).round() as i32;
        if fits(&mut trial, end) {
            return end;
        }
        let mut step = if end < current {
            (current * 10.).ceil() as i32
        } else {
            (current * 10.).floor() as i32
        };
        while (step - bad).abs() > 1 {
            let mid = (bad + step) / 2;
            let value = f64::from(mid) / 10.;
            if fits(&mut trial, value) {
                step = mid;
            } else {
                bad = mid;
            }
        }
        f64::from(step) / 10.
    };
    // egui rounds steps relative to the lower bound *after* clamping.
    // Keep both ends on the decimetre grid, even for an authored 4.03 m.
    let low = limit(*range.start());
    let high = limit(*range.end());
    if low > high {
        current..=current
    } else {
        low..=high
    }
}

#[cfg(test)]
fn dimensions(ui: &mut Ui, world: &crate::World, id: &str, site: &mut crate::Site) -> bool {
    let mut cache = None;
    dimensions_cached(ui, world, id, site, 0, true, &mut cache)
}

fn dimensions_cached(
    ui: &mut Ui,
    world: &crate::World,
    id: &str,
    site: &mut crate::Site,
    world_gen: u64,
    dirty: bool,
    cache: &mut Option<DimLimits>,
) -> bool {
    if site.defence() {
        ui.label(format!("{:.1} × {:.1} m · fixed", site.size.x, site.size.y));
        return false;
    }
    ui.spacing_mut().slider_width = 91.;
    let mut changed = false;
    let minimum = if site.landmark.is_some() || site.construction.is_some() {
        4.
    } else {
        1.
    };
    let hit = !dirty
        && cache
            .as_ref()
            .is_some_and(|c| c.id == id && c.world_gen == world_gen && c.site == *site);
    let (size_ranges, wall_range, rise_range) = if hit {
        let c = cache.as_ref().expect("just checked");
        (c.size.clone(), c.wall.clone(), c.rise.clone())
    } else {
        let size_ranges = std::array::from_fn(|axis| {
            kit_limits(site, site.size[axis], minimum..=20., |trial, value| {
                trial.size[axis] = value;
                world.prepare_site(id, trial.clone()).is_ok()
            })
        });
        let wall_range = site.door.is_some().then(|| {
            let wall = f64::from(site.wall_height.unwrap_or(3.));
            kit_limits(site, wall, 2.6..=6., |trial, value| {
                trial.wall_height = Some(value as f32);
                crate::validate_site(trial).is_ok()
            })
        });
        let rise_range = (site.door.is_some() && !site.open_roof()).then(|| {
            let rise = f64::from(site.rise());
            kit_limits(site, rise, 0.5..=4., |trial, value| {
                trial.roof_rise = Some(value as f32);
                crate::validate_site(trial).is_ok()
            })
        });
        if !dirty {
            *cache = Some(DimLimits {
                id: id.to_owned(),
                world_gen,
                site: site.clone(),
                size: size_ranges.clone(),
                wall: wall_range.clone(),
                rise: rise_range.clone(),
            });
        }
        (size_ranges, wall_range, rise_range)
    };
    for (axis, name) in ["Width", "Depth"].into_iter().enumerate() {
        let range = &size_ranges[axis];
        // A hip changes ridge direction at a square. Let the thumb move
        // freely across that boundary but commit only once, on release.
        let hip = site
            .construction
            .is_some_and(|c| c.roof == crate::Roof::Hip);
        let key = ui.make_persistent_id((id, name));
        let mut value = ui
            .data_mut(|d| d.remove_temp::<f64>(key))
            .unwrap_or(site.size[axis]);
        let slider = ui.add(
            egui::Slider::new(&mut value, range.clone())
                .clamping(egui::SliderClamping::Edits)
                .step_by(0.1)
                .suffix(" m")
                .text(name),
        );
        if hip && slider.dragged() {
            ui.data_mut(|d| d.insert_temp(key, value));
        } else if (slider.changed() || slider.drag_stopped()) && value != site.size[axis] {
            site.size[axis] = value.clamp(*range.start(), *range.end());
            changed = true;
        }
    }
    if site.door.is_some() {
        let mut wall = f64::from(site.wall_height.unwrap_or(3.));
        let range = wall_range.expect("door has wall limits");
        if ui
            .add(
                egui::Slider::new(&mut wall, range)
                    .clamping(egui::SliderClamping::Edits)
                    .step_by(0.1)
                    .suffix(" m")
                    .text("Wall"),
            )
            .changed()
        {
            site.wall_height = Some(wall as f32);
            changed = true;
        }
        if !site.open_roof() {
            let mut rise = f64::from(site.rise());
            let range = rise_range.expect("closed roof has rise limits");
            if ui
                .add(
                    egui::Slider::new(&mut rise, range)
                        .clamping(egui::SliderClamping::Edits)
                        .step_by(0.1)
                        .suffix(" m")
                        .text("Roof rise"),
                )
                .changed()
            {
                site.roof_rise = Some(rise as f32);
                changed = true;
            }
        }
        let mut angle = site.door_angle.unwrap_or(0.);
        if ui
            .add(
                egui::Slider::new(&mut angle, 0.0..=90.0)
                    .clamping(egui::SliderClamping::Edits)
                    .step_by(1.)
                    .suffix("°")
                    .text("Hinge"),
            )
            .changed()
        {
            site.door_angle = Some(angle);
            changed = true;
        }
        changed |= ui
            .checkbox(&mut site.disconnected, "Disconnect from roads")
            .changed();
    }
    changed
}

fn road_label(world: &crate::World, id: &str) -> String {
    if world.spans.is_empty() {
        id.to_owned()
    } else {
        format!("{id} · {}", world.roads[id].level())
    }
}

// Focus and selection share the site's support. On unlevelled terrain
// keep sampling the local height at each corner.
fn site_elevation(world: &crate::World, id: &str, at: glam::DVec2) -> f32 {
    world.sites[id]
        .support
        .as_ref()
        .map_or_else(|| world.surface(at).0, |s| s.elevation) as f32
}

fn sidebar(ui: &mut Ui, workbench: &mut Workbench, recording: &mut recording::Recorder) {
    ui.spacing_mut().item_spacing = egui::vec2(8., 6.);
    heading(ui, "STRATEGY ENGINE");
    ui.label(
        RichText::new(workbench.editor.title)
            .size(30.)
            .strong()
            .color(Color32::WHITE),
    );
    if let Some(saved) = &workbench.editor.saved {
        ui.label(format!(
            "{} / {} · rev {}",
            saved.scenario_revision, saved.slot, saved.revision
        ));
        ui.label(format!(
            "Saved tick {} · {} checked",
            saved.report.target.tick, saved.report.checked
        ));
        ui.colored_label(MUTED, "Local changes aren't saved");
        if ui
            .add_enabled(
                !workbench.playback.playing() && !workbench.editor.dragging(),
                egui::Button::new("Reload slot"),
            )
            .on_hover_text("Discard local changes and reopen the latest save paused")
            .clicked()
        {
            // A manual, paused barrier. Never change presentation or the
            // live trial before the entire new candidate has verified.
            match saved.reload() {
                Ok(editor) => *workbench = Workbench::new(editor),
                Err(error) => workbench.editor.error = Some(error),
            }
            ui.ctx().request_repaint();
            return;
        }
    }
    // Scenes without a resident river get no space for valley controls.
    if workbench.editor.valley.is_some() {
        ui.add_enabled_ui(workbench.editor.road_draft.is_none(), |ui| {
            workbench.valley_controls(ui);
        });
    }
    // Presentation only, so it stays while a valley preview holds the rest.
    if let Some(control) = controls::heatmap_row(ui, &workbench.editor) {
        controls::run(&mut workbench.editor, control);
    }
    if workbench.editor.valley_busy() {
        return;
    }
    let Workbench {
        editor,
        navigation: nav,
        probe,
        playback,
        world_gen,
        dim_limits,
        ..
    } = workbench;
    let terrain_label;
    ui.colored_label(
        MUTED,
        if editor.session.traffic().is_some_and(|t| t.supply.is_some()) {
            "Map edits clear supplies"
        } else if let Some(field) = &editor.session.world.relief {
            terrain_label = format!("{} m terrain · 1 m cells", field.plan.side);
            &terrain_label
        } else if editor.session.world.terrace.is_some() {
            "Drag stairs along the wall"
        } else if editor.session.world.auto_roads {
            "Automatic roads"
        } else {
            "Placement sandbox"
        },
    );
    #[cfg(feature = "luau-dispatch")]
    if matches!(
        editor.session.dispatcher,
        crate::traffic::Dispatcher::Luau(_)
    ) {
        if ui
            .add_enabled(!editor.dragging(), egui::Button::new("Apply dispatch"))
            .clicked()
        {
            playback.pause();
            editor.error = editor.session.reapply_dispatch().err();
        }
        if let crate::traffic::Dispatcher::Luau(draft) = &editor.session.dispatcher
            && let Some(source) = &draft.rejected
        {
            ui.collapsing("Rejected script (rule kept)", |ui| {
                ui.add(egui::Label::new(egui::RichText::new(source).monospace()).wrap());
            });
        }
    }
    if editor.valley.is_none() {
        village::recipe(ui, editor, playback, nav);
    }
    village::relief(ui, editor, playback, nav);
    let mut control = None;
    for id in editor.session.world.spans.keys() {
        let lifted = editor.cutaway.as_ref() == Some(id);
        let action = if lifted { "Restore" } else { "Reveal tunnel" };
        if ui.button(format!("{action}: {id}")).clicked() {
            control = Some(Control::Cutaway {
                id: (!lifted).then(|| id.clone()),
            });
        }
    }
    playback.controls(ui, editor, probe, recording);
    ui.add_space(10.);
    ui.separator();
    ui.add_space(6.);
    // The button sits on the heading row so the site list keeps its place.
    let title = ui.label(heading_text("SITES"));
    ui.add_space(6.);
    let row = egui::Rect::from_min_max(
        egui::pos2(ui.max_rect().right() - 96., title.rect.top() - 2.),
        egui::pos2(ui.max_rect().right(), title.rect.bottom() + 4.),
    );
    let label = if editor.wall.is_some() {
        "Cancel wall"
    } else {
        "Draw wall"
    };
    let enabled = !editor.dragging() && editor.road_draft.is_none();
    if ui
        .place(row, |ui: &mut Ui| {
            ui.add_enabled(enabled, egui::Button::new(label).small())
        })
        .clicked()
    {
        playback.pause();
        editor.error = None;
        editor.opening = None;
        editor.wall = editor.wall.is_none().then(Vec::new);
    }
    if let Some(points) = &editor.wall {
        let next = ["start", "tower", "end"][points.len()];
        ui.colored_label(GOLD, format!("Click {next} · 4–82 m per arm · Esc cancels"));
        ui.checkbox(&mut editor.wall_gates, "Gates at road crossings");
        ui.horizontal_wrapped(|ui| {
            ui.label("Kit");
            for name in crate::barrier::kit_names() {
                let kit = crate::barrier::KitName::named(name).expect("listed kit");
                ui.selectable_value(&mut editor.wall_kit, kit, name);
            }
        });
    } else if let Some(line) = &editor.opening {
        ui.colored_label(
            GOLD,
            format!("Click a metre on an arm of {line} · Esc cancels"),
        );
    } else {
        if let Some(line) = editor.selected_line()
            && ui
                .add_enabled(
                    !editor.dragging(),
                    egui::Button::new(format!("Fit opening: {line}")),
                )
                .clicked()
        {
            playback.pause();
            editor.error = None;
            editor.opening = Some(line);
        }
        let mut toggle = None;
        let world = &editor.session.world;
        for (id, gate) in world.sites.iter().filter(|(_, s)| s.gate()) {
            let (verb, action) = if gate.gate_closed() {
                ("Open", crate::ClosureAction::Open)
            } else {
                ("Close", crate::ClosureAction::Close)
            };
            if ui
                .add_enabled(
                    !editor.dragging(),
                    egui::Button::new(format!("{verb} gate: {id}")),
                )
                .clicked()
            {
                toggle = Some(crate::Command::GateClosure {
                    id: id.clone(),
                    action,
                });
            }
        }
        if let Some(cmd) = toggle {
            editor.edit(cmd);
        }
    }
    let large = editor.large_map();
    if large {
        if ui.button("Frame sites").clicked() {
            nav.frame_sites(&editor.session.world);
        }
        ui.label("Click a site in the scene to inspect.");
    }
    for (id, site) in &editor.session.world.sites {
        let selected = editor.selected.as_ref() == Some(id);
        if (large || site.prop.is_some() || site.defence()) && !selected {
            continue;
        }
        let button = egui::Button::new(RichText::new(id).size(16.).color(if selected {
            INK
        } else {
            Color32::WHITE
        }))
        .fill(if selected {
            GOLD
        } else {
            Color32::from_rgb(44, 58, 61)
        })
        .min_size(egui::vec2(ui.available_width(), 32.));
        if ui.add(button).clicked() && !editor.dragging() {
            control = Some(Control::Select {
                id: Some(id.clone()),
            });
        }
    }
    ui.add_space(10.);
    heading(ui, "INSPECTOR");
    if editor.recipe.is_some()
        || editor
            .selection()
            .is_some_and(|(_, site)| site.prop.is_some() || site.defence())
    {
        village::variation(ui, editor);
    }
    if let Some((id, site)) = editor.selection() {
        let id = id.to_owned();
        let can_rotate = !site.defence() && (site.door.is_some() || site.size.x != site.size.y);
        let room = site.door.map(|_| site.size.length() as f32);
        let open = site.open_roof();
        let target = site.center.as_vec2().to_array();
        let elevation = site_elevation(&editor.session.world, &id, site.center);
        let mut candidate = site.clone();
        control = controls::inspector(ui, &*editor, &id).or(control.take());
        if ui
            .add_enabled_ui(!editor.dragging(), |ui| {
                dimensions_cached(
                    ui,
                    &editor.session.world,
                    &id,
                    &mut candidate,
                    *world_gen,
                    editor.dirty,
                    dim_limits,
                )
            })
            .inner
        {
            editor.apply(id.clone(), candidate);
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    can_rotate && !editor.dragging(),
                    egui::Button::new("Rotate 90°   R"),
                )
                .clicked()
            {
                editor.rotate();
            }
            if let Some(diagonal) = room
                && ui.button("Frame room").clicked()
            {
                nav.frame_room(target, elevation, diagonal);
            }
        });
        if room.is_some() {
            ui.add_enabled_ui(!editor.dragging(), |ui| {
                use crate::Landmark;
                if open {
                    return;
                }
                let (id, site) = editor.selection().unwrap();
                let mut kit = site.landmark;
                heading(ui, "ROOF LANDMARK");
                ui.horizontal_wrapped(|ui| {
                    for (label, value) in [
                        ("Plain", None),
                        ("Sails", Some(Landmark::Sails)),
                        ("Twin stacks", Some(Landmark::TwinStacks)),
                        ("Lantern", Some(Landmark::Lantern)),
                    ] {
                        ui.selectable_value(&mut kit, value, label);
                    }
                });
                if let Some(c) = site.construction {
                    let lip = crate::kit::kit().expect("validated site").eaves(c);
                    let clearance = match c.crown_clearance {
                        crate::CrownClearance::Model => "actual model",
                        crate::CrownClearance::Setback => "0.75 m setback",
                    };
                    ui.label(format!("Eave lip   {lip:.2} m from wall"));
                    ui.label(format!("Crowns   {clearance}"));
                }
                if kit != site.landmark {
                    let mut candidate = site.clone();
                    candidate.landmark = kit;
                    editor.apply(id.to_owned(), candidate);
                }
            });
        }
    } else if let Some(t) = editor.session.world.terrace {
        ui.label(format!("Stairs   x = {:.2} m", t.stair_x));
        ui.colored_label(
            MUTED,
            format!("{} steps   ·   {:.2} m climb", t.steps, t.rise()),
        );
    } else {
        ui.colored_label(MUTED, "Select a site to inspect it.");
    }
    control = controls::lower_other_roof(ui, editor).or(control);
    if let Some(control) = control
        && let Some(look) = controls::run(editor, control)
    {
        nav.focus(look.target, look.elevation);
    }
    let world = &editor.session.world;
    if !world.spans.is_empty() && !world.roads.is_empty() {
        heading(ui, "ROADS · LEVEL");
        for id in world.roads.keys() {
            ui.label(road_label(world, id));
        }
    }
    if editor.valley.is_none() {
        workbench.copy_map(ui);
    }
    let Workbench {
        editor,
        navigation: nav,
        playback,
        probe,
        ..
    } = workbench;
    ui.horizontal(|ui| {
        if ui.button("Home view").clicked() {
            nav.home();
        }
        if (editor.recipe.is_none() || editor.valley.is_some())
            && ui
                .button("Reset layout")
                .on_hover_text("Discard all edits and return to the file as opened")
                .clicked()
        {
            playback.pause();
            playback.comparison = None;
            editor.reset();
            nav.home();
        }
    });
    if editor.recipe.is_none()
        && editor
            .selection()
            .is_some_and(|(_, site)| site.door.is_some())
    {
        village::variation(ui, editor);
    }
    if editor
        .selection()
        .is_some_and(|(_, site)| site.door.is_some())
    {
        probe.controls(ui);
    }
    ui.add_space(8.);
    ui.separator();
    ui.add_space(6.);
    heading(ui, "CONTROLS");
    egui::Grid::new("controls")
        .spacing([16., 6.])
        .show(ui, |ui| {
            for (name, key) in [
                ("Move site", "Left drag"),
                ("Pan", "Right drag / WASD"),
                ("Orbit", "Q / E"),
                ("Zoom", "Scroll / pinch"),
                ("Cancel", "Esc"),
                ("Profiler", "F4"),
            ] {
                ui.colored_label(MUTED, name);
                ui.colored_label(Color32::WHITE, key);
                ui.end_row();
            }
        });
}

/// Map the logical egui viewport to the physical texture, including high DPI
/// and downsampling when either side exceeds the host's resolution limit.
fn viewport_size(rect: Rect, pixels_per_point: f32, limit: u32) -> [u32; 2] {
    let limit = limit as f32;
    let scale = pixels_per_point.min(limit / rect.width().max(rect.height()));
    [rect.width(), rect.height()].map(|n| (n * scale).round().clamp(64., limit) as u32)
}

fn pressed_once(input: &egui::InputState, wanted: Key) -> bool {
    input.events.iter().any(|e| {
        matches!(e, egui::Event::Key { key, pressed: true, repeat: false, .. } if *key == wanted)
    })
}

fn interact(response: &egui::Response, editor: &mut Editor, nav: &mut Navigation) {
    let rect = response.rect;
    let camera = nav.camera();
    let scale = Vec2::new(
        camera.size[0] as f32 / rect.width(),
        camera.size[1] as f32 / rect.height(),
    );
    let (pos, press, down, released, cancel, rotate, home) = response.ctx.input(|input| {
        let p = &input.pointer;
        (
            p.interact_pos(),
            p.button_pressed(PointerButton::Primary),
            p.primary_down(),
            p.primary_released(),
            !input.focused || input.key_pressed(Key::Escape),
            pressed_once(input, Key::R),
            input.key_pressed(Key::Home),
        )
    });
    let pixel = pos
        .filter(|&p| rect.contains(p) && p.x < rect.max.x && p.y < rect.max.y)
        .map(|p| {
            let local = p - rect.min;
            Vec2::new(local.x, local.y) * scale
        });
    if cancel {
        if editor.wall.take().is_some()
            || editor.road_draft.take().is_some()
            || editor.opening.take().is_some()
        {
            editor.error = None;
        }
        editor.finish(true);
        nav.stop();
        return;
    }
    if editor.valley_busy() {
        nav.input(
            response,
            pixel,
            scale,
            editor.displayed_world(),
            editor.cutaway.as_deref(),
        );
        return;
    }
    if press
        && response.contains_pointer()
        && let Some(pixel) = pixel
    {
        nav.stop();
        editor.select(camera, pixel);
    }
    if editor.dragging() {
        if let Some(pixel) = pixel
            && (down || released)
        {
            editor.preview(camera, pixel);
        }
        if !down || released {
            editor.finish(pixel.is_none() || !released);
        }
        response.ctx.request_repaint();
    } else {
        if rotate {
            editor.rotate();
            response.ctx.request_repaint();
        }
        if home {
            nav.home();
        }
        nav.input(
            response,
            pixel,
            scale,
            &editor.session.world,
            editor.cutaway.as_deref(),
        );
    }
}

fn overlay(
    ui: &Ui,
    rect: Rect,
    editor: &Editor,
    brush: Option<&crate::Stroke>,
    camera: Camera,
    probe: &Probe,
    playback: &Playback,
) {
    let painter = ui.painter_at(rect);
    if let Some(id) = &editor.heatmap.field {
        editor.land().paint(&painter, rect, camera, id);
    }
    if let Some(brush) = brush {
        editor.land().footprint(&painter, rect, camera, brush);
    }
    let projector = geometry::ViewportProjector::new(camera, rect);
    let project = |point| projector.at(point);
    if let Some(points) = &editor.wall {
        let cursor = ui
            .ctx()
            .pointer_hover_pos()
            .filter(|&p| rect.contains(p))
            .map(|p| {
                let uv = (p - rect.min) / rect.size();
                editor.wall_point(
                    camera,
                    Vec2::new(uv.x * camera.size[0] as f32, uv.y * camera.size[1] as f32),
                )
            });
        let mut last = None;
        for (i, [x, z]) in points.iter().copied().chain(cursor).enumerate() {
            let h = editor
                .session
                .world
                .surface(glam::DVec2::new(x as f64, z as f64))
                .0;
            let p = project(Vec3::new(x as f32, h as f32, z as f32));
            if let Some(a) = last {
                painter.line_segment([a, p], Stroke::new(6., INK));
                painter.line_segment([a, p], Stroke::new(3., GOLD));
            }
            painter.circle_filled(p, if i == 1 { 8. } else { 4. }, GOLD);
            last = Some(p);
        }
    } else if let Some(points) = &editor.road_draft
        && !points.is_empty()
        && let Some(field) = &editor.session.world.relief
    {
        let knots: Vec<_> = points
            .iter()
            .map(|&[x, z]| glam::DVec3::new(x, field.height([x, z].into()), z))
            .collect();
        let ribbon = glam::DVec2::splat(crate::routes::CART_WIDTH);
        if let Ok(profile) = field.profile(knots.clone(), 0., ribbon) {
            for segment in profile.windows(2) {
                let line = [project(segment[0].as_vec3()), project(segment[1].as_vec3())];
                painter.line_segment(line, Stroke::new(4., INK));
                painter.line_segment(line, Stroke::new(2., GOLD));
            }
        }
        for knot in knots {
            painter.circle_filled(project(knot.as_vec3()), 4., GOLD);
        }
    }
    if let Some((id, site)) = editor.selection() {
        let to_screen = |corner: Vec2| {
            let reach = corner.as_dvec2() * (site.size * 0.5 + 0.23);
            let v = (site.center + site.frame().turn(reach)).as_vec2();
            project(Vec3::new(
                v.x,
                site_elevation(editor.displayed_world(), id, v.as_dvec2()),
                v.y,
            ))
        };
        for x in [-1., 1.] {
            for z in [-1., 1.] {
                let p = to_screen(Vec2::new(x, z));
                for q in [to_screen(Vec2::new(-x, z)), to_screen(Vec2::new(x, -z))] {
                    let end = p + (q - p).normalized() * 12.;
                    painter.line_segment([p, end], Stroke::new(4., INK));
                    painter.line_segment([p, end], Stroke::new(2., GOLD));
                }
            }
        }
    }
    // Live paths belong to the committed terrain.
    if editor.candidate().is_none() {
        if let Some(route) = editor
            .session
            .traffic()
            .and_then(|t| t.convoy(playback.lane))
            .filter(|r| r.held || r.yield_to.is_some())
        {
            if let Some((_, original)) = route.detour {
                comparison::draw_route(&painter, &project, original, 2., GOLD);
            }
            comparison::draw_route(&painter, &project, route.current, 3.2, comparison::CLEAR);
        } else if let Some(trip) = &playback.comparison {
            trip.paint(&painter, rect, project);
        } else {
            probe.paint(&painter, rect, project);
        }
    }
    let status = editor.error.clone().unwrap_or_else(|| {
        if editor.candidate().is_some() {
            "Valley preview   /   Esc to cancel".to_owned()
        } else if editor.dragging() {
            "Release to place   /   Esc to cancel".to_owned()
        } else {
            format!(
                "{:.1} m wide     /     {:.0}° orbit",
                camera.span, camera.yaw
            )
        }
    });
    let text = painter.layout_no_wrap(
        status,
        egui::FontId::proportional(hud::BODY),
        if editor.error.is_some() {
            GOLD
        } else {
            Color32::WHITE
        },
    );
    let pos = rect.left_bottom() + egui::vec2(22., -22. - text.size().y);
    painter.rect_filled(
        Rect::from_min_size(pos, text.size()).expand2(egui::vec2(10., 6.)),
        5.,
        INK,
    );
    painter.galley(pos, text, Color32::WHITE);
}

impl Viewer {
    fn new(
        source: Source,
        renderer: Renderer,
        registry: Registry,
        viewport_limit: u32,
        host: scenes::Host,
    ) -> Result<Self, String> {
        let scenes = matches!(source, Source::Valley).then(scenes::Scenes::new);
        let mode = match source {
            Source::Valley => Mode::Survey(Box::new(Survey::valley(&renderer, host)?)),
            Source::Editor(editor) => Mode::Edit(Box::new(Workbench::new(*editor))),
            Source::Regions(path) => Mode::Survey(Box::new(Survey::new(&path, &renderer)?)),
        };
        Ok(Self {
            renderer,
            viewport_limit,
            registry,
            mode,
            scenes,
            rebase: false,
            daylight_panel: false,
            graphics_panel: false,
            profiler: Profiler::default(),
            sound: sound::Sound::default(),
            recording: recording::Recorder::default(),
            stats: crate::DrawStats::default(),
            surface: None,
            screenshot: None,
            at_tick: false,
            holding: false,
        })
    }

    fn keeps_owed(&self) -> bool {
        self.mode.host().owed() == Some(false)
    }

    fn present(&mut self) -> bool {
        let Some((target, _)) = &self.surface else {
            return false;
        };
        let drawn = self
            .mode
            .host_mut()
            .present(&mut self.renderer, target, &mut self.recording);
        if let Some((stats, last)) = drawn {
            self.stats = if last {
                stats
            } else {
                crate::DrawStats {
                    last_static: stats.last_static,
                    last_upload: stats.last_upload,
                    lamps: stats.lamps,
                    ..self.stats
                }
            };
            true
        } else {
            false
        }
    }

    fn surface_current(&self) -> f32 {
        self.mode.host().surface_current()
    }

    fn turning_pieces(&self) -> u32 {
        self.mode.host().turning_pieces()
    }

    fn last_frame(&self) -> &crate::render::Frame {
        self.mode.host().last_frame()
    }

    fn surface_moves(&self) -> bool {
        self.last_frame().surface_moves
    }

    fn off_tick(&self) -> bool {
        let trial = self.mode.shown().trial();
        let seconds = trial.map(|t| (t.seconds() % crate::render::MOTION_PERIOD) as f32);
        self.surface_moves() && seconds.is_some_and(|s| s != self.last_frame().seconds)
    }

    fn set_target(&mut self, camera: Camera) {
        if self
            .surface
            .as_ref()
            .is_none_or(|(t, _)| [t.output.width(), t.output.height()] != camera.size)
        {
            let mut registry = self.registry.write();
            let target = self.renderer.target(camera.size);
            let view = target.output.create_view(&wgpu::TextureViewDescriptor {
                format: Some(wgpu::TextureFormat::Rgba8Unorm),
                ..Default::default()
            });
            if let Some((_, id)) = self.surface.take() {
                registry.free_texture(&id);
            }
            let id = registry.register_native_texture(
                &self.renderer.device,
                &view,
                wgpu::FilterMode::Linear,
            );
            self.surface = Some((target, id));
        }
    }

    fn show(&mut self, ui: &mut Ui) -> Result<Rect, String> {
        // Measure the native window in points, not already-scaled egui
        // points. Keep the two strips usable even in a tall, narrow window.
        // The resident viewer's fixed sidebar keeps its size.
        let window = ui.ctx().content_rect().size() * ui.ctx().zoom_factor();
        let zoom = match self.mode {
            Mode::Survey(_) => (window.y / 820.)
                .min(window.x / MIN_WINDOW_SIZE[0] as f32)
                .max(1.),
            Mode::Edit(_) => 1.,
        };
        if (ui.ctx().zoom_factor() - zoom).abs() > 0.001 {
            ui.ctx().set_zoom_factor(zoom);
        }
        self.recording.lap(|p| &mut p.ui_ns);
        // The scene being left gets no frame, no input and no control until
        // the switch or load succeeds, fails or is cancelled.
        if let Some(rect) = self.show_waiting(ui)? {
            return Ok(rect);
        }
        let shown = !matches!(&self.mode, Mode::Survey(s) if s.interface_hidden());
        let start = self.profiler.begin(ui, shown).then(Instant::now);
        // Consume due simulation ticks on pass 0 before the time panel reads
        // the minute, so its label and the light describe the same frame.
        // A sizing pass must not reset the frame's accumulated step time.
        if ui.ctx().current_pass_index() == 0 {
            // Pass timings are taken only while F4 shows them. Active frames
            // collect them in renderer.draw(); reused frames settle below.
            self.renderer.show_passes(self.profiler.enabled());
            if std::mem::take(&mut self.rebase) {
                self.mode.host_mut().playback_mut().hold(ui);
            }
            match &mut self.mode {
                Mode::Edit(w) => {
                    w.poll_valley(std::time::Duration::ZERO)?;
                    w.playback
                        .begin_frame(ui, &mut w.editor, &mut self.recording);
                }
                Mode::Survey(s) => s.begin_frame(ui, &mut self.recording),
            }
            if matches!(self.mode, Mode::Edit(_)) && ui.input(|i| hud::CLOCK.hit(i)) {
                self.daylight_panel = !self.daylight_panel;
            }
            if matches!(self.mode, Mode::Edit(_)) && ui.input(|i| hud::VIEW.hit(i)) {
                self.graphics_panel = !self.graphics_panel;
            }
            if self.scenes.is_some() && shown && ui.input(|i| hud::SCENES.hit(i)) {
                self.toggle_scenes()?;
            }
            // The live valley reads its own, as it can hide its controls.
            if matches!(self.mode, Mode::Edit(_)) {
                controls::keys(ui, self.mode.stage());
            }
        }
        if let Mode::Survey(s) = &mut self.mode {
            if let Some(scene) = s.strips(
                ui,
                &mut self.recording,
                &mut self.profiler,
                &mut self.sound,
                self.scenes.as_ref(),
            ) {
                self.select_scene(scene)?;
                ui.ctx().request_repaint();
            }
        } else {
            sidebar_panel().show(ui, |ui| {
                self.scene_controls(ui);
                let mut clock = None;
                // However many rows they have, these leave the scene's own
                // controls below them in reach.
                let room = (ui.available_height() - SCENE_CONTROLS).max(100.);
                egui::ScrollArea::vertical()
                    .id_salt("panels")
                    .max_height(room)
                    .show(ui, |ui| {
                        if self.daylight_panel {
                            clock = Some(controls::environment(ui, self.mode.stage()));
                            self.sound.rows(ui);
                            ui.separator();
                        }
                        if self.graphics_panel {
                            controls::graphics(ui, self.mode.stage());
                            ui.separator();
                        }
                    });
                egui::ScrollArea::vertical()
                    .id_salt(self.scene())
                    .show(ui, |ui| match &mut self.mode {
                        Mode::Survey(_) => ui.ctx().request_repaint(),
                        Mode::Edit(w) => sidebar(ui, w, &mut self.recording),
                    });
                if let Some(refresh) = clock {
                    refresh(ui, self.mode.stage().environment().minute());
                }
            });
        }
        let (rect, response) =
            ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        if !rect.is_positive() {
            if ui.ctx().current_pass_index() == 0 {
                self.renderer.settle_passes();
            }
            self.recording.lap(|p| &mut p.update_ns);
            return Ok(rect);
        }
        let size = viewport_size(rect, ui.ctx().pixels_per_point(), self.viewport_limit);
        let camera = match &mut self.mode {
            Mode::Edit(w) => {
                w.navigation.resize(size);
                interact(&response, &mut w.editor, &mut w.navigation);
                valley::aim(&mut w.brush, w.navigation.camera());
                if let Some(trip) = &mut w.playback.comparison {
                    trip.refresh(&w.editor);
                }
                w.probe.refresh(&w.editor);
                Some(w.navigation.camera())
            }
            Mode::Survey(s) => s.prepare(
                &self.renderer,
                &response,
                size,
                self.recording.uploads().map(|u| &mut u.region_pages),
            )?,
        };
        self.recording.lap(|p| &mut p.update_ns);
        let render_start = start.map(|_| Instant::now());
        let mut sample = Sample::default();
        let at_tick = self.at_tick || self.screenshot.is_some();
        let trial = self.mode.shown().trial().filter(|_| at_tick);
        let seconds = trial.map_or_else(
            || self.mode.host().playback().seconds(ui),
            crate::Trial::seconds,
        );
        let mut presented = false;
        if let Some(camera) = camera {
            self.set_target(camera);
            let target = &self.surface.as_ref().unwrap().0;
            match &mut self.mode {
                Mode::Edit(w) => {
                    sample.step = w.playback.step_time;
                    sample.rebuilt = w.editor.dirty;
                    self.stats = w.lay_out(
                        &mut self.renderer,
                        camera,
                        self.stats,
                        &mut self.recording,
                        seconds,
                    )?;
                }
                Mode::Survey(s) => {
                    self.stats = s.lay_out(&self.renderer, camera, target, self.stats, seconds);
                }
            }
            if !self.holding {
                presented = self.present();
            }
        } else if let Mode::Survey(s) = &mut self.mode
            && ui.ctx().current_pass_index() == 0
        {
            // Keep the previous complete texture, even if its regions were
            // evicted or the viewport resized while the worker was busy.
            self.stats = s.held(
                &self.renderer,
                self.surface.as_ref().map(|(t, _)| t),
                self.stats,
            );
        }
        if !presented && ui.ctx().current_pass_index() == 0 {
            self.renderer.settle_passes();
        }
        // Flowing water in view keeps moving between input events, paused
        // or not.
        if self.surface_moves() && ui.input(|i| i.focused) {
            ui.ctx().request_repaint();
        }
        // Until a scene has drawn, the picture of the one just left stays up.
        let blank = matches!(&self.mode, Mode::Survey(s) if s.displayed.is_none());
        self.paint_picture(ui, rect, blank.then(|| scenes::opening_text(self.scene())));
        self.recording.lap(|p| &mut p.prepare_ns);
        let render = render_start.map(|t| t.elapsed());
        match &mut self.mode {
            Mode::Edit(w) => overlay(
                ui,
                rect,
                &w.editor,
                w.brush.as_ref(),
                w.navigation.camera(),
                &w.probe,
                &w.playback,
            ),
            Mode::Survey(s) => {
                s.overlay(ui, rect);
                sample.step = s.playback.step_time;
                sample.streaming = s
                    .status
                    .as_ref()
                    .map(|s| (s.resident.len(), s.missing.len()));
            }
        }
        if let (Some(start), Some(render)) = (start, render) {
            sample.update = start.elapsed() - render;
            sample.render = render;
            sample.draws = self.stats;
            sample.gpu = Some(self.renderer.gpu_passes());
            sample.msaa = Some(self.renderer.msaa);
            if !matches!(&self.mode, Mode::Survey(s) if s.interface_hidden()) {
                self.profiler.paint(ui, rect, sample);
            }
        }
        Ok(rect)
    }
}

impl Workbench {
    fn new(editor: Editor) -> Self {
        Self {
            navigation: Navigation::for_world(&editor.session.world),
            editor,
            probe: Probe::default(),
            playback: Playback::default(),
            geometry: None,
            rendered: None,
            frame: Frame::default(),
            last_frame: Frame::default(),
            brush: None,
            owed: None,
            world_gen: 0,
            dim_limits: None,
        }
    }

    fn present(
        &mut self,
        renderer: &mut Renderer,
        target: &Target,
        recording: &mut recording::Recorder,
    ) -> Option<(crate::DrawStats, bool)> {
        let last = self.owed.take()?;
        let (camera, cutaway, _) = self.rendered.as_ref()?;
        let geometry = self.geometry.as_ref()?;
        let frame = &self.last_frame;
        let stats =
            recording.scene(|| renderer.draw(geometry, *camera, target, cutaway.as_deref(), frame));
        Some((stats, last))
    }

    fn lay_out(
        &mut self,
        renderer: &mut Renderer,
        camera: Camera,
        previous: crate::DrawStats,
        recording: &mut recording::Recorder,
        seconds: f64,
    ) -> Result<crate::DrawStats, String> {
        if self.editor.dirty {
            self.rendered = None;
            let geometry = renderer.upload_at(
                self.editor.displayed_world(),
                self.geometry.as_ref(),
                (seconds % crate::render::MOTION_PERIOD) as f32,
            )?;
            if let Some(bytes) = recording.uploads() {
                bytes.static_scene += geometry.upload.geometry_bytes();
            }
            self.geometry = Some(geometry);
            self.editor.dirty = false;
            self.world_gen += 1;
        }
        let cutaway = self.editor.cutaway.as_deref();
        let geometry = self.geometry.as_ref().unwrap();
        if let Some(world) = self.editor.candidate() {
            self.frame.prepare(world.environment.sample());
        } else {
            self.editor
                .session
                .prepare_frame(&mut self.frame, camera, geometry.height_bounds()[0]);
        }
        self.frame.effects = self.editor.effects;
        self.frame.set_clock(geometry, camera, seconds);
        // A saved minute can change under a steady moon without changing
        // the light in Frame. Key the picture on it, not the geometry.
        let minute = self.editor.session.world.environment.minute();
        if self.rendered.as_ref().is_none_or(|(last, roof, shown)| {
            *last != camera
                || roof.as_deref() != cutaway
                || *shown != minute
                || self.frame != self.last_frame
        }) {
            self.owed = Some(true);
            std::mem::swap(&mut self.frame, &mut self.last_frame);
            self.rendered = Some((camera, self.editor.cutaway.clone(), minute));
        } else {
            self.owed = self.owed.map(|_| false);
        }
        Ok(previous.cached())
    }
}

impl eframe::App for Viewer {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if let Err(error) = self.show(ui) {
            if let Some(send) = self.screenshot.take() {
                let _ = send.send(Err(error));
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            ui.painter().text(
                ui.max_rect().center(),
                egui::Align2::CENTER_CENTER,
                error,
                egui::FontId::proportional(hud::BODY),
                GOLD,
            );
            return;
        }
        if self.screenshot.is_none() {
            self.sound.play(self.mode.shown().levels());
        }
        if matches!(&self.mode, Mode::Survey(s) if !s.ready()) {
            return;
        }
        if let Some(send) = self.screenshot.take() {
            let ctx = ui.ctx().clone();
            ui.ctx().request_screenshot(move |image| {
                let _ = send.send(Ok(image));
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            });
            ui.ctx().request_repaint();
        }
    }
}
