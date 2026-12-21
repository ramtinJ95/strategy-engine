//! Native placement workbench. egui composites the scene texture on the GPU.
mod comparison;
pub mod drive;
mod editor;
mod navigation;
mod playback;
mod probe;
mod profiler;
mod recording;
#[cfg(test)]
pub(crate) use recording::Recorder;
mod scenes;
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
use eframe::egui::{self, Color32, Key, PointerButton, Pos2, Rect, RichText, Stroke, Ui};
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
    let options = eframe::NativeOptions {
        viewport,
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
            let renderer = Renderer::with_device(
                state.device.clone(),
                state.queue.clone(),
                format!("{:?}", state.adapter.get_info().backend),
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
    parked: Option<Mode>,
    rebase: bool,
    daylight_panel: bool,
    profiler: Profiler,
    recording: recording::Recorder,
    stats: crate::DrawStats,
    surface: Option<(Target, egui::TextureId)>,
    screenshot: Option<mpsc::Sender<Result<Arc<egui::ColorImage>, String>>>,
}

enum Mode {
    Edit(Box<Workbench>),
    Survey(Box<Survey>),
}

struct Workbench {
    editor: Editor,
    navigation: Navigation,
    probe: Probe,
    playback: Playback,
    geometry: Option<Geometry>,
    rendered: Option<(Camera, Option<String>)>,
    frame: Frame,
    last_frame: Frame,
}

fn heading_text(title: &str) -> RichText {
    RichText::new(title).color(GOLD).size(11.).strong()
}

fn heading(ui: &mut Ui, title: &str) {
    ui.label(heading_text(title));
    ui.add_space(6.);
}

// A single step is handled below the clock. Refresh just its text in
// place, preserving label order without replaying input or drawing twice.
fn clock_heading(ui: &mut Ui, current: u16) -> impl FnOnce(&Ui, u16) + use<> {
    let title = |m: u16| heading_text(&format!("TIME   {:02}:{:02}", m / 60, m % 60));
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

fn daylight_controls(ui: &mut Ui, mode: &mut Mode) -> Option<impl FnOnce(&Ui, u16) + use<>> {
    use crate::{Command, Environment};

    let Mode::Edit(w) = mode else {
        ui.colored_label(GOLD, "Streamed views support noon only");
        return None;
    };
    let editor = &mut w.editor;
    let current = editor.session.world.environment.minute();
    let mut minute = current;
    let refresh = clock_heading(ui, current);
    ui.add_enabled_ui(!editor.dragging() && !editor.valley_busy(), |ui| {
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
        editor.edit(Command::SetTime { minute });
        // A saved minute can change under a steady moon without changing
        // the light in Frame. Invalidate the image, not the geometry.
        w.rendered = None;
    }
    Some(refresh)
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

fn dimensions(ui: &mut Ui, world: &crate::World, id: &str, site: &mut crate::Site) -> bool {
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
    for (axis, name) in ["Width", "Depth"].into_iter().enumerate() {
        let range = kit_limits(site, site.size[axis], minimum..=20., |trial, value| {
            trial.size[axis] = value;
            world.prepare_site(id, trial.clone()).is_ok()
        });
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
        let range = kit_limits(site, wall, 2.6..=6., |trial, value| {
            trial.wall_height = Some(value as f32);
            crate::validate_site(trial).is_ok()
        });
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
            let range = kit_limits(site, rise, 0.5..=4., |trial, value| {
                trial.roof_rise = Some(value as f32);
                crate::validate_site(trial).is_ok()
            });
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
    ui.add_enabled_ui(workbench.editor.road_draft.is_none(), |ui| {
        workbench.valley_controls(ui);
    });
    if workbench.editor.valley_busy() {
        return;
    }
    let Workbench {
        editor,
        navigation: nav,
        probe,
        playback,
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
    for id in editor.session.world.spans.keys() {
        let lifted = editor.cutaway.as_ref() == Some(id);
        let action = if lifted { "Restore" } else { "Reveal tunnel" };
        if ui.button(format!("{action}: {id}")).clicked() {
            editor.cutaway = (!lifted).then(|| id.clone());
        }
    }
    playback.controls(ui, editor, probe, recording);
    ui.add_space(10.);
    ui.separator();
    ui.add_space(6.);
    ui.horizontal(|ui| {
        heading(ui, "SITES");
        let label = if editor.wall.is_some() {
            "Cancel wall"
        } else {
            "Draw wall"
        };
        if ui
            .add_enabled(
                !editor.dragging() && editor.road_draft.is_none(),
                egui::Button::new(label),
            )
            .clicked()
        {
            playback.pause();
            editor.error = None;
            editor.gate_road = None;
            editor.wall = editor.wall.is_none().then(Vec::new);
        }
    });
    if let Some(points) = &editor.wall {
        let next = ["start", "tower", "end"][points.len()];
        ui.colored_label(GOLD, format!("Click {next} · 4–82 m per arm · Esc cancels"));
        ui.menu_button(
            editor
                .gate_road
                .as_ref()
                .map_or_else(|| "No gate".into(), |id| format!("Gate: {id}")),
            |ui| {
                if ui
                    .selectable_value(&mut editor.gate_road, None, "No gate")
                    .clicked()
                {
                    ui.close();
                }
                for (id, road) in &editor.session.world.roads {
                    if !road.supports_gate() {
                        continue;
                    }
                    if ui
                        .selectable_value(
                            &mut editor.gate_road,
                            Some(id.clone()),
                            format!("Gate: {id}"),
                        )
                        .clicked()
                    {
                        ui.close();
                    }
                }
            },
        );
    } else if editor.session.world.sites.values().any(|site| site.gate()) {
        let mut toggle = None;
        let world = &editor.session.world;
        for (id, road) in &world.roads {
            if !world.sites.values().any(|site| site.admits(road)) {
                continue;
            }
            let closed = editor.session.closed_road.as_ref() == Some(id);
            let (verb, action) = if closed {
                ("Open", crate::ClosureAction::Open)
            } else {
                ("Close", crate::ClosureAction::Close)
            };
            if ui
                .add_enabled(
                    !editor.dragging() && (closed || editor.session.closed_road.is_none()),
                    egui::Button::new(format!("{verb} gate: {id}")),
                )
                .clicked()
            {
                toggle = Some(crate::Command::RoadClosure {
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
        if (large || site.prop.is_some()) && !selected {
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
            editor.selected = Some(id.clone());
            editor.error = None;
        }
    }
    ui.add_space(10.);
    heading(ui, "INSPECTOR");
    if editor.recipe.is_some()
        || editor
            .selection()
            .is_some_and(|(_, site)| site.prop.is_some())
    {
        village::variation(ui, editor);
    }
    if let Some((id, site)) = editor.selection() {
        let side = site
            .door
            .map(|door| format!("{door:?}"))
            .unwrap_or_else(|| "None".into());
        egui::Grid::new("details")
            .spacing([18., 6.])
            .show(ui, |ui| {
                for (field, value) in [
                    (
                        "Centre",
                        format!("{:.1}, {:.1} m", site.center.x, site.center.y),
                    ),
                    ("Door", side),
                ] {
                    ui.colored_label(MUTED, field);
                    ui.colored_label(Color32::WHITE, value);
                    ui.end_row();
                }
            });
        let can_rotate = !site.defence() && (site.door.is_some() || site.size.x != site.size.y);
        let room = site.door.map(|_| site.size.length() as f32);
        let supports_cutaway = site.supports_cutaway();
        let open = site.open_roof();
        let target = site.center.as_vec2().to_array();
        let elevation = site_elevation(&editor.session.world, id, site.center);
        let mut candidate = site.clone();
        if ui
            .add_enabled_ui(!editor.dragging(), |ui| {
                dimensions(ui, &editor.session.world, id, &mut candidate)
            })
            .inner
        {
            editor.apply(id.to_owned(), candidate);
        }
        ui.horizontal(|ui| {
            if ui.button("Focus").clicked() {
                nav.focus(target, elevation);
            }
            if ui
                .add_enabled(
                    can_rotate && !editor.dragging(),
                    egui::Button::new("Rotate 90°   R"),
                )
                .clicked()
            {
                editor.rotate();
            }
        });
        if supports_cutaway {
            ui.horizontal(|ui| {
                let lifted = editor.cutaway == editor.selected;
                if open {
                    ui.label("Open roof");
                } else if ui
                    .button(if lifted {
                        "Lower roof   L"
                    } else {
                        "Lift roof   L"
                    })
                    .clicked()
                {
                    editor.toggle_roof();
                }
                if let Some(diagonal) = room
                    && ui.button("Frame room").clicked()
                {
                    nav.frame_room(target, elevation, diagonal);
                }
            });
        }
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
    if editor.cutaway != editor.selected
        && let Some(id) = &editor.cutaway
        && !editor.session.world.spans.contains_key(id)
        && ui.button(format!("Lower roof: {id}")).clicked()
    {
        editor.cutaway = None;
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
    let (pos, press, down, released, cancel, rotate, lift, home) = response.ctx.input(|input| {
        let p = &input.pointer;
        (
            p.interact_pos(),
            p.button_pressed(PointerButton::Primary),
            p.primary_down(),
            p.primary_released(),
            !input.focused || input.key_pressed(Key::Escape),
            pressed_once(input, Key::R),
            pressed_once(input, Key::L),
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
        if editor.wall.take().is_some() || editor.road_draft.take().is_some() {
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
        if lift {
            editor.toggle_roof();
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
    camera: Camera,
    probe: &Probe,
    playback: &Playback,
) {
    let painter = ui.painter_at(rect);
    let project = |point| {
        let p = camera.project(point);
        rect.min
            + egui::vec2(
                p.x * rect.width() / camera.size[0] as f32,
                p.y * rect.height() / camera.size[1] as f32,
            )
    };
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
        if let Ok(profile) = field.profile(knots.clone(), 0.) {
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
            let v =
                site.center.as_vec2() + corner * (site.size.as_vec2() * 0.5 + Vec2::splat(0.23));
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
        egui::FontId::proportional(14.),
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
        let parked = matches!(source, Source::Valley)
            .then(|| Mode::Edit(Box::new(Workbench::new(Editor::terrace()))));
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
            parked,
            rebase: false,
            daylight_panel: false,
            profiler: Profiler::default(),
            recording: recording::Recorder::default(),
            stats: crate::DrawStats::default(),
            surface: None,
            screenshot: None,
        })
    }

    /// Mean resident surface speed in m/s, as uploaded.
    fn surface_current(&self) -> f32 {
        match &self.mode {
            Mode::Edit(w) => w.geometry.as_ref().map_or(0., Scene::surface_current),
            Mode::Survey(s) => s.live.cache.scene().surface_current(),
        }
    }

    /// Whether the last drawn view runs the surface clock.
    fn surface_moves(&self) -> bool {
        match &self.mode {
            Mode::Edit(w) => w.last_frame.surface_moves,
            Mode::Survey(s) => s.surface_moves(),
        }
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
        self.recording.lap(|p| &mut p.ui_ns);
        let start = self.profiler.begin(ui).then(Instant::now);
        // Consume due simulation ticks on pass 0 before the time panel reads
        // the minute, so its label and the light describe the same frame.
        // A sizing pass must not reset the frame's accumulated step time.
        if ui.ctx().current_pass_index() == 0 {
            if std::mem::take(&mut self.rebase) {
                match &mut self.mode {
                    Mode::Survey(s) => {
                        if let Some(t) = s.live.cache.delivery() {
                            s.playback.hold(ui, t.tick);
                        }
                    }
                    Mode::Edit(w) => {
                        if let Some(trial) = &w.editor.session.trial {
                            w.playback.hold(ui, trial.clock().0);
                        }
                    }
                }
            }
            match &mut self.mode {
                Mode::Edit(w) => {
                    w.poll_valley(std::time::Duration::ZERO)?;
                    w.playback
                        .begin_frame(ui, &mut w.editor, &mut self.recording);
                }
                Mode::Survey(s) => s.begin_frame(ui, &mut self.recording),
            }
            if ui.input(|i| pressed_once(i, Key::F6)) {
                self.daylight_panel = !self.daylight_panel;
            }
        }
        egui::Panel::left("tools")
            .exact_size(244.)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(INK).inner_margin(18))
            .show(ui, |ui| {
                self.scene_controls(ui);
                let mut clock = None;
                if self.daylight_panel {
                    clock = daylight_controls(ui, &mut self.mode);
                    ui.separator();
                }
                egui::ScrollArea::vertical()
                    .id_salt(self.scene())
                    .show(ui, |ui| match &mut self.mode {
                        Mode::Survey(s) => s.sidebar(ui, &mut self.recording),
                        Mode::Edit(w) => sidebar(ui, w, &mut self.recording),
                    });
                if let (Some(refresh), Mode::Edit(w)) = (clock, &self.mode) {
                    refresh(ui, w.editor.session.world.environment.minute());
                }
            });
        let (rect, response) =
            ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        if !rect.is_positive() {
            self.recording.lap(|p| &mut p.update_ns);
            return Ok(rect);
        }
        let size = viewport_size(rect, ui.ctx().pixels_per_point(), self.viewport_limit);
        let camera = match &mut self.mode {
            Mode::Edit(w) => {
                w.navigation.resize(size);
                interact(&response, &mut w.editor, &mut w.navigation);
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
        let seconds = match &self.mode {
            Mode::Edit(w) => w.playback.seconds(ui),
            Mode::Survey(s) => s.playback.seconds(ui),
        };
        if let Some(camera) = camera {
            self.set_target(camera);
            let target = &self.surface.as_ref().unwrap().0;
            match &mut self.mode {
                Mode::Edit(w) => {
                    sample.step = w.playback.step_time;
                    sample.rebuilt = w.editor.dirty;
                    self.stats = w.draw(
                        &mut self.renderer,
                        camera,
                        target,
                        self.stats,
                        &mut self.recording,
                        seconds,
                    )?;
                }
                Mode::Survey(s) => {
                    self.stats = s.draw(
                        &mut self.renderer,
                        camera,
                        target,
                        self.stats,
                        &mut self.recording,
                        seconds,
                    );
                }
            }
        } else if let Mode::Survey(s) = &self.mode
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
        // Flowing water in view keeps moving between input events, paused
        // or not.
        if self.surface_moves() && ui.input(|i| i.focused) {
            ui.ctx().request_repaint();
        }
        if matches!(&self.mode, Mode::Survey(s) if s.displayed.is_none()) {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Loading nearby regions…",
                egui::FontId::proportional(16.),
                GOLD,
            );
        } else if let Some((_, id)) = &self.surface {
            ui.painter().image(
                *id,
                rect,
                Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
        }
        self.recording.lap(|p| &mut p.prepare_ns);
        let render = render_start.map(|t| t.elapsed());
        match &self.mode {
            Mode::Edit(w) => overlay(
                ui,
                rect,
                &w.editor,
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
            self.profiler.paint(ui, rect, sample);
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
        }
    }

    fn draw(
        &mut self,
        renderer: &mut Renderer,
        camera: Camera,
        target: &Target,
        previous: crate::DrawStats,
        recording: &mut recording::Recorder,
        seconds: f64,
    ) -> Result<crate::DrawStats, String> {
        if self.editor.dirty {
            self.rendered = None;
            let geometry =
                renderer.upload(self.editor.displayed_world(), self.geometry.as_ref())?;
            if let Some(bytes) = recording.uploads() {
                bytes.static_scene += geometry.upload.geometry_bytes();
            }
            self.geometry = Some(geometry);
            self.editor.dirty = false;
        }
        let cutaway = self.editor.cutaway.as_deref();
        let geometry = self.geometry.as_ref().unwrap();
        if let Some(world) = self.editor.candidate() {
            self.frame.prepare(world.environment.sample(false));
        } else {
            self.editor
                .session
                .prepare_frame(&mut self.frame, camera, geometry.height_bounds()[0]);
        }
        self.frame.set_clock(geometry, camera, seconds);
        if self.rendered.as_ref().is_none_or(|(last, roof)| {
            *last != camera || roof.as_deref() != cutaway || self.frame != self.last_frame
        }) {
            let stats =
                recording.scene(|| renderer.draw(geometry, camera, target, cutaway, &self.frame));
            std::mem::swap(&mut self.frame, &mut self.last_frame);
            self.rendered = Some((camera, self.editor.cutaway.clone()));
            Ok(stats)
        } else {
            Ok(previous.cached())
        }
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
                egui::FontId::proportional(16.),
                GOLD,
            );
            return;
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
