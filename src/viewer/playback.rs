//! The viewer supplies time, never a variable physics delta. A trace opens
//! paused at its recorded tick. Losing focus never queues a burst of ticks.
use super::{Editor, GOLD, Probe, comparison::Comparison, pressed_once};
use crate::{Command, MotionStatus, Route, TICK_HZ};
use eframe::egui::{self, Key, Ui};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Playback {
    // Time and tick at resume. Compute the number due from the total elapsed
    // time so fractional ticks aren't lost at high display refresh rates.
    started: Option<(f64, u64)>,
    pub step_time: Duration,
    pub comparison: Option<Comparison>,
}

impl Playback {
    pub fn playing(&self) -> bool {
        self.started.is_some()
    }

    pub fn pause(&mut self) {
        self.started = None;
    }

    fn advance(&mut self, editor: &mut Editor, now: f64) {
        let Some((origin, start)) = self.started else {
            return;
        };
        let Some(m) = editor.session.motion().filter(|m| m.moving()) else {
            return self.pause();
        };
        // Subtracting two exact frame times represented as seconds can
        // land a few ulps below an integer tick.
        let goal = start + ((now - origin) * f64::from(TICK_HZ) + 1e-9).floor() as u64;
        let ticks = goal.saturating_sub(m.tick);
        if ticks > 15 {
            // An OS sleep or a stalled renderer is a pause, not fast forward.
            self.pause();
        } else if ticks > 0 {
            self.step(editor, ticks as u32);
        }
    }

    fn step(&mut self, editor: &mut Editor, ticks: u32) {
        let start = Instant::now();
        editor
            .session
            .execute(Command::Step { ticks })
            .expect("active trial and bounded step");
        self.step_time += start.elapsed();
        if !editor.session.motion().unwrap().moving() {
            self.pause();
        }
    }

    pub fn controls(&mut self, ui: &mut Ui, editor: &mut Editor, probe: &Probe) {
        self.step_time = Duration::ZERO;
        let (now, focused, play, single) = ui.input(|i| {
            (
                i.time,
                i.focused,
                pressed_once(i, Key::P),
                pressed_once(i, Key::N),
            )
        });
        let enabled = focused && !editor.dragging();
        if !enabled {
            self.pause();
        }
        self.advance(editor, now);
        let building = editor.selection().filter(|(_, s)| s.door.is_some());
        if building.is_none() && editor.session.motion().is_none() && self.comparison.is_none() {
            return;
        }
        ui.add_space(6.);
        ui.separator();
        if let Some((id, origin)) = building {
            let mut route = None;
            ui.horizontal_wrapped(|ui| {
                ui.label("Walk");
                if ui
                    .button("Door")
                    .on_hover_text("Straight entry · 2 m/s")
                    .clicked()
                {
                    route = Some(Route::Doorway(id.into()));
                }
                if ui
                    .button("From road")
                    .on_hover_text("Follow this building's path · 2 m/s")
                    .clicked()
                {
                    route = Some(Route::Path(id.into()));
                }
                if !origin.disconnected {
                    for (to, site) in &editor.session.world.sites {
                        if to != id
                            && site.door.is_some()
                            && !site.disconnected
                            && ui.button(format!("To {to}")).clicked()
                        {
                            route = Some(Route::Between {
                                from: id.into(),
                                to: to.clone(),
                            });
                        }
                    }
                }
            });
            if let Some(route) = route.filter(|_| enabled) {
                let (width, height) = probe.dimensions();
                editor.error = editor
                    .session
                    .execute(Command::Travel {
                        route,
                        speed: 2.,
                        width,
                        height,
                    })
                    .err();
                if editor.error.is_none() {
                    self.pause();
                    self.comparison = None;
                }
            }
        }
        let toggle = enabled && ui.input(|input| pressed_once(input, Key::T));
        let Some(m) = editor.session.motion() else {
            if self.comparison.is_some()
                && (ui
                    .add_enabled(enabled, egui::Button::new("Unpin   T"))
                    .clicked()
                    || toggle)
            {
                self.comparison = None;
            }
            return;
        };
        let tick = m.tick;
        let moving = m.moving();
        let state = match &m.status {
            MotionStatus::Moving if self.started.is_some() => "Walking".to_owned(),
            MotionStatus::Moving => "Paused".to_owned(),
            MotionStatus::Arrived => "Arrived".to_owned(),
            MotionStatus::Blocked { hit } => format!("Blocked · {} / {:?}", hit.site, hit.part),
        };
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(GOLD, state);
            if m.between.is_some() {
                let label = if self.comparison.is_some() {
                    "Unpin   T"
                } else {
                    "Pin trip   T"
                };
                if ui
                    .add_enabled(enabled, egui::Button::new(label))
                    .on_hover_text("Compare this trip as you edit the layout")
                    .clicked()
                    || toggle
                {
                    self.comparison = if self.comparison.is_some() {
                        None
                    } else {
                        Some(Comparison::pin(&editor.session.world, m))
                    };
                }
            }
        });
        ui.monospace(format!("Tick {tick} · {:.2} m", m.distance));
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                let label = if self.started.is_some() {
                    "Pause P"
                } else {
                    "Play P"
                };
                let toggle = ui.add_enabled(moving, egui::Button::new(label)).clicked();
                let next = ui.add_enabled(moving, egui::Button::new("+1 N")).clicked();
                if ui.button("Clear").clicked() {
                    self.pause();
                    self.comparison = None;
                    editor.session.execute(Command::ClearMotion {}).unwrap();
                    editor.error = None;
                } else if moving && enabled && (next || single) {
                    self.pause();
                    self.step(editor, 1);
                    ui.ctx().request_repaint();
                } else if moving && enabled && (toggle || play) {
                    self.started = self.started.is_none().then_some((now, tick));
                }
            });
        });
        if self.started.is_some() {
            ui.ctx().request_repaint();
        }
    }
}
