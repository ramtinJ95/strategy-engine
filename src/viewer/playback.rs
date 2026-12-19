//! The viewer supplies time, never a variable physics delta. A trace opens
//! paused at its recorded tick. Losing focus never queues a burst of ticks.
use super::{Editor, GOLD, Probe, comparison::Comparison, pressed_once};
use crate::{Command, MotionStatus, Route, TICK_HZ, Trial, traffic::TrafficStatus};
use eframe::egui::{self, Key, Ui};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Playback {
    // Time and tick at resume. Compute the number due from the total elapsed
    // time so fractional ticks aren't lost at high display refresh rates.
    started: Option<(f64, u64)>,
    pub step_time: Duration,
    pub comparison: Option<Comparison>,
    pub lane: usize,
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
        let Some((tick, true)) = editor.session.trial.as_ref().map(Trial::clock) else {
            return self.pause();
        };
        // Subtracting two exact frame times represented as seconds can
        // land a few ulps below an integer tick.
        let goal = start + ((now - origin) * f64::from(TICK_HZ) + 1e-9).floor() as u64;
        let ticks = goal.saturating_sub(tick);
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
        if !editor.session.trial.as_ref().unwrap().clock().1 {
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
        if building.is_none() && editor.session.trial.is_none() && self.comparison.is_none() {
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
                    let mut destinations = |ui: &mut Ui| {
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
                                if editor.large_map() {
                                    ui.close();
                                }
                            }
                        }
                    };
                    if editor.large_map() {
                        egui::ComboBox::from_id_salt("destinations")
                            .selected_text("To…")
                            .show_ui(ui, destinations);
                    } else {
                        destinations(ui);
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
        let Some(trial) = editor.session.trial.as_ref() else {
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
        let (tick, moving) = trial.clock();
        let mut dispatch = None;
        match trial {
            Trial::Solo(m) => {
                let state = match &m.status {
                    MotionStatus::Moving if self.started.is_some() => "Walking".to_owned(),
                    MotionStatus::Moving => "Paused".to_owned(),
                    MotionStatus::Arrived => "Arrived".to_owned(),
                    MotionStatus::Blocked { hit } => {
                        format!("Blocked · {} / {:?}", hit.site, hit.part)
                    }
                };
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(GOLD, state);
                    ui.monospace(format!("Tick {tick} · {:.2} m", m.distance));
                });
                if let Some([from, to]) = &m.between {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().button_padding.x = 3.;
                        ui.spacing_mut().item_spacing.x = 5.;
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
                        for (label, hint, count, cargo) in [
                            ("Send 50", "50 standard walkers, 0.4 s apart", 50, None),
                            (
                                "Haul 12",
                                "12 crates, one per carrier · needs 0.8 m clearance",
                                12,
                                Some(crate::traffic::Cargo::Crate),
                            ),
                        ] {
                            if ui
                                .add_enabled(enabled, egui::Button::new(label))
                                .on_hover_text(hint)
                                .clicked()
                            {
                                dispatch = Some(crate::traffic::Flow {
                                    from: from.clone(),
                                    to: to.clone(),
                                    count,
                                    interval_ticks: 24,
                                    trips: 1,
                                    cargo,
                                    orders: Vec::new(),
                                });
                            }
                        }
                    });
                }
            }
            Trial::Traffic(t) => {
                let c = t.census();
                let label = match t.status {
                    TrafficStatus::Complete => "Complete",
                    TrafficStatus::Stalled => "Stalled",
                    TrafficStatus::Running if self.playing() => "Running",
                    TrafficStatus::Running => "Paused",
                };
                ui.colored_label(
                    GOLD,
                    format!("{label} · {} / {} arrived", t.arrived, t.agents.len()),
                );
                ui.label(format!("{} on road · {} queued", c.on_road, c.queued));
                if c.held_lanes > 0 {
                    ui.colored_label(GOLD, format!("Convoys on hold: {}", c.held_lanes));
                }
                if let Some(work) = c.work {
                    ui.label(format!(
                        "{} preparing · {} working",
                        work.preparing, work.working
                    ));
                    ui.colored_label(
                        GOLD,
                        format!(
                            "{} / {} jobs · {} units",
                            work.finished, work.assigned, work.units_done
                        ),
                    );
                }
                if c.total >= 2048 {
                    ui.label(format!(
                        "{} districts · {}/{} workers",
                        c.districts, c.workers_last_tick, c.worker_limit
                    ));
                }
                if let Some(first) = t.single_trip_progress() {
                    let direction = if first.returning {
                        "Return empty"
                    } else {
                        "Outbound"
                    };
                    ui.colored_label(
                        GOLD,
                        format!("Trip {} / {} · {direction}", first.trip, first.trips),
                    );
                } else if c.returning > 0 {
                    ui.label(format!("{} on return duty", c.returning));
                }
                if let Some(total) = c.cargo {
                    let count = t.shipments().count();
                    let title = if count == 1
                        && let Some((flow, _)) = t.shipments().next()
                    {
                        format!("Crates · {} to {}", flow.from, flow.to)
                    } else {
                        format!("Crates · {count} routes")
                    };
                    ui.colored_label(GOLD, title);
                    ui.label(format!(
                        "{} ready · {} carried · {} delivered",
                        total.at_source, total.carried, total.delivered
                    ));
                }
                ui.monospace(format!("Tick {tick} · {} waiting", c.waiting));
                if let Some(hit) = t.first_blocker() {
                    ui.colored_label(GOLD, format!("Blocked · {} / {:?}", hit.site, hit.part));
                } else if t.status == TrafficStatus::Stalled {
                    ui.colored_label(GOLD, "Traffic cannot pass");
                }
            }
        }
        if let Some(flow) = dispatch {
            editor.error = editor
                .session
                .execute(Command::Traffic { flows: vec![flow] })
                .err();
            if editor.error.is_none() {
                self.pause();
                self.comparison = None;
            }
            ui.ctx().request_repaint();
            return;
        }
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
        self.convoy_controls(ui, editor, enabled);
        if self.started.is_some() {
            ui.ctx().request_repaint();
        }
    }

    fn convoy_controls(&mut self, ui: &mut Ui, editor: &mut Editor, enabled: bool) {
        use crate::traffic::Control;
        let Some(t) = editor.session.traffic().filter(|t| t.moving()) else {
            return;
        };
        let count = t.flows().len();
        self.lane = self.lane.min(count - 1);
        let mut order = None;
        ui.add_enabled_ui(enabled, |ui| {
            if count > 1 {
                egui::ComboBox::from_id_salt("convoy")
                    .selected_text(format!("Convoy {} of {count}", self.lane + 1))
                    .show_ui(ui, |ui| {
                        for (i, flow) in t.flows().enumerate() {
                            ui.selectable_value(
                                &mut self.lane,
                                i,
                                format!("{} · {} to {}", i + 1, flow.from, flow.to),
                            );
                        }
                    });
            }
            let route = t.convoy(self.lane).expect("bounded lane");
            if route.arrived {
                return;
            }
            if !route.held {
                if ui
                    .button("Hold convoy")
                    .on_hover_text("Keep its cargo and position. Other work continues.")
                    .clicked()
                {
                    order = Some(Control::Hold);
                }
                return;
            }
            if ui.button("Release convoy").clicked() {
                order = Some(Control::Release);
            }
            if let Some((avoid, old)) = route.detour {
                ui.colored_label(GOLD, format!("Avoiding {avoid}"));
                ui.label(format!(
                    "{:.1} m to {:.1} m",
                    old.distance, route.current.distance
                ));
            } else {
                let roads = &editor.session.world.roads;
                let mut options = |ui: &mut Ui| {
                    for id in roads.keys() {
                        if ui.button(format!("Avoid {id}")).clicked() {
                            order = Some(Control::Avoid(id.clone()));
                            if roads.len() > 5 {
                                ui.close();
                            }
                        }
                    }
                };
                if roads.len() > 5 {
                    egui::ComboBox::from_id_salt("detour")
                        .selected_text("Avoid road…")
                        .show_ui(ui, options);
                } else {
                    ui.horizontal_wrapped(&mut options);
                }
            }
        });
        if let Some(action) = order {
            editor.error = editor
                .session
                .execute(Command::Convoy {
                    lane: self.lane,
                    action,
                })
                .err();
            ui.ctx().request_repaint();
        }
    }
}
