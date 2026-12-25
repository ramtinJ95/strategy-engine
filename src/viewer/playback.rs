//! The viewer supplies time, never a variable physics delta. A trace opens
//! paused at its recorded tick. Losing focus never queues a burst of ticks.
pub(super) mod custody;
#[cfg(test)]
mod slot;

use super::{
    Editor, GOLD, Probe, comparison::Comparison, drive::DisplayTime, pressed_once,
    recording::Recorder,
};
use crate::traffic::custody::Ordered;
use crate::{
    Command, MotionStatus, PersonId, Route, TICK_HZ, Trial,
    traffic::{Stock, TrafficStatus},
};
use eframe::egui::{self, Key, Ui};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
enum Time {
    Native(f64),
    Driven(DisplayTime),
}

impl Time {
    fn ticks_since(self, origin: Self) -> u64 {
        match (self, origin) {
            (Self::Driven(now), Self::Driven(start)) => now.ticks_since(start),
            // Subtracting two frame times in seconds can land a few ulps
            // below an integer tick.
            (Self::Native(now), Self::Native(start)) => {
                ((now - start) * f64::from(TICK_HZ) + 1e-9).floor() as u64
            }
            _ => unreachable!("a viewer never switches time sources"),
        }
    }
}

// Both viewers drive the same clock, including stall/focus pauses and
// partial steps. Each target owns the typed commands and its error display.
pub(super) trait PlaybackTarget {
    fn trial(&self) -> Option<&Trial>;
    fn dragging(&self) -> bool {
        false
    }
    /// Whether there is a clock to run, which the player starts and pauses.
    fn has_clock(&self) -> bool;
    fn step(&mut self, ticks: u32) -> Result<(), String>;
    fn restock(&mut self, stock: Stock);
    fn reorder(&mut self, request: usize);
    fn clear(&mut self);
    fn show_error(&mut self, error: String);
    /// The orders the delivery took, oldest first, where they are kept.
    fn orders(&self) -> Vec<Ordered<'_>> {
        Vec::new()
    }
}

impl PlaybackTarget for Editor {
    fn trial(&self) -> Option<&Trial> {
        self.session.trial.as_ref()
    }
    fn dragging(&self) -> bool {
        self.dragging()
    }
    // A resident scene shows its clock with a trial only.
    fn has_clock(&self) -> bool {
        self.session.trial.is_some()
    }
    fn step(&mut self, ticks: u32) -> Result<(), String> {
        self.session.execute(Command::Step { ticks }).map(|_| ())
    }
    fn restock(&mut self, stock: Stock) {
        self.error = self.session.execute(Command::Restock { stock }).err();
    }
    fn reorder(&mut self, request: usize) {
        self.error = self
            .session
            .execute(Command::Reorder { request, units: 1 })
            .err();
    }
    fn clear(&mut self) {
        self.session.execute(Command::ClearMotion {}).unwrap();
        self.error = None;
    }
    fn show_error(&mut self, error: String) {
        self.error = Some(error);
    }
}

/// Ticks played for each tick of display time. The tick itself never
/// changes, so every rate plays the same delivery.
#[derive(Clone, Copy)]
struct Rate(u32);

impl Default for Rate {
    fn default() -> Self {
        Self(1)
    }
}

const RATES: [u32; 3] = [1, 2, 4];

#[derive(Default)]
pub(super) struct Playback {
    // Time at resume, and the ticks played since. Compute the number due from
    // the total elapsed time so fractional ticks aren't lost at high display
    // refresh rates. The count is of play itself: a delivery that starts or
    // ends meanwhile has a tick of its own and changes nothing here.
    started: Option<(Time, u64)>,
    rate: Rate,
    /// Display time of the frame being built.
    seen: Option<Time>,
    pub(super) display_time: Option<DisplayTime>,
    pub step_time: Duration,
    pub advanced: Option<[u64; 2]>,
    pub comparison: Option<Comparison>,
    pub lane: usize,
    request: usize,
    carrier: usize,
}

#[test]
fn dispatch_refusal_pauses_at_the_accepted_prefix_and_shows_the_error() {
    let source = include_str!("../../tests/dispatch/working-street.jsonl")
        .lines()
        .take(4)
        .collect::<Vec<_>>()
        .join("\n");
    let mut editor = Editor::load(&source).unwrap();
    editor
        .session
        .execute(Command::Step { ticks: 2226 })
        .unwrap();
    let Some(Trial::Traffic(t)) = &mut editor.session.trial else {
        unreachable!()
    };
    t.supply.as_mut().unwrap().refuse_crew = Some(0);
    let mut playback = Playback {
        started: Some((Time::Native(0.), 0)),
        ..Playback::default()
    };
    let mut recording = Recorder::default();
    playback.advance(&mut editor, Time::Native(0.05), &mut recording);
    assert!(!playback.playing());
    assert_eq!(editor.session.traffic().unwrap().tick, 2227);
    assert_eq!(editor.error.as_deref(), Some("crew 0: rule refused"));

    // Even when the fault disappears, only a new Play or Step may resume.
    let Some(Trial::Traffic(t)) = &mut editor.session.trial else {
        unreachable!()
    };
    t.supply.as_mut().unwrap().refuse_crew = None;
    playback.advance(&mut editor, Time::Native(0.1), &mut recording);
    assert_eq!(editor.session.traffic().unwrap().tick, 2227);
}

#[test]
fn a_stall_and_a_lost_focus_pause_without_playing_the_gap() {
    let source = include_str!("../../tests/dispatch/working-street.jsonl")
        .lines()
        .take(4)
        .collect::<Vec<_>>()
        .join("\n");
    let mut editor = Editor::load(&source).unwrap();
    let ctx = egui::Context::default();
    // Play from a display time, show one later frame, and say where it got.
    let mut frame = |from: f64, to: f64, focused| {
        let mut playback = Playback {
            started: Some((Time::Native(from), 0)),
            ..Playback::default()
        };
        let input = egui::RawInput {
            time: Some(to),
            focused,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            playback.begin_frame(ui, &mut editor, &mut Recorder::default());
        });
        out.textures_delta.clear(); // No renderer in this test.
        (playback.playing(), editor.session.traffic().unwrap().tick)
    };
    let (playing, tick) = frame(0., 0.05, true);
    assert!(playing && tick > 0);
    assert_eq!(frame(1., 9., true), (false, tick));
    assert_eq!(frame(10., 10.05, false), (false, tick));
}

/// The orders that still take units, by their place in the plan.
fn open_orders(board: &crate::traffic::Supply) -> Vec<usize> {
    let open = (board.requests.iter().enumerate()).filter(|(_, r)| !r.closed);
    open.map(|(i, _)| i).collect()
}

fn order_buttons(ui: &mut Ui, source: &Stock, more: bool) -> (Option<Stock>, bool) {
    ui.horizontal(|ui| {
        let restock = ui
            .button("Restock +1")
            .on_hover_text(format!("Add one {} at the source", source.good))
            .clicked()
            .then(|| Stock {
                units: 1,
                ..source.clone()
            });
        let reorder = ui
            .add_enabled(more, egui::Button::new("Order +1"))
            .on_hover_text("Request one more unit")
            .on_disabled_hover_text("Takes no more than it needs")
            .clicked();
        (restock, reorder)
    })
    .inner
}

impl Playback {
    pub fn playing(&self) -> bool {
        self.started.is_some()
    }

    pub fn play(&mut self, ui: &Ui) {
        self.started = Some((self.now(ui), 0));
    }

    pub fn pause(&mut self) {
        self.started = None;
    }

    pub fn rate(&self) -> u32 {
        self.rate.0
    }

    /// Play at a rate from this frame on, or pause with 0.
    pub fn set_rate(&mut self, rate: u32) -> Result<(), String> {
        if rate == 0 {
            self.pause();
            return Ok(());
        }
        if !RATES.contains(&rate) {
            return Err(format!("no speed of {rate}, only 0 to pause and {RATES:?}"));
        }
        let now = self.seen.ok_or("the valley is not on screen yet")?;
        self.rate = Rate(rate);
        self.started = Some((now, 0));
        Ok(())
    }

    /// The top bar's button: the rate now, and the next one when clicked.
    pub fn rate_button(&self, ui: &mut Ui) -> Option<u32> {
        let at = RATES.iter().position(|r| *r == self.rate.0).unwrap_or(0);
        let next = RATES[(at + 1) % RATES.len()];
        let button = egui::Button::new(format!("{}x", self.rate.0));
        ui.add_enabled(self.playing(), button.min_size(egui::vec2(44., 32.)))
            .on_hover_text(format!("Play speed · Click for {next}x"))
            .on_disabled_hover_text("Play speed · Press play first")
            .clicked()
            .then_some(next)
    }

    fn advance(&mut self, target: &mut impl PlaybackTarget, now: Time, recording: &mut Recorder) {
        let Some((origin, played)) = self.started else {
            return;
        };
        if !target.has_clock() {
            return self.pause();
        }
        let rate = u64::from(self.rate.0);
        let ticks = (now.ticks_since(origin) * rate).saturating_sub(played);
        if ticks > 15 * rate {
            // An OS sleep or a stalled renderer is a pause, not fast forward.
            self.pause();
        } else if ticks > 0 {
            self.started = Some((origin, played + ticks));
            self.step(target, ticks as u32, recording);
        }
    }

    fn step(&mut self, target: &mut impl PlaybackTarget, ticks: u32, recording: &mut Recorder) {
        let tick = |target: &_| PlaybackTarget::trial(target).map(Trial::tick);
        let before = tick(target);
        let start = Instant::now();
        recording.step(|| {
            if let Err(error) = target.step(ticks) {
                self.pause();
                target.show_error(error);
            }
        });
        self.step_time += start.elapsed();
        // A refusal can still have committed an earlier part of the batch.
        if let (Some(before), Some(after)) = (before, tick(target))
            && self.display_time.is_some()
            && after > before
        {
            self.advanced.get_or_insert([before + 1, after])[1] = after;
        }
    }

    fn now(&self, ui: &Ui) -> Time {
        self.display_time
            .map_or_else(|| Time::Native(ui.input(|i| i.time)), Time::Driven)
    }

    /// Presentation seconds on the same display clock that paces play.
    /// Moving surfaces read it; it never steps the simulation.
    pub fn seconds(&self, ui: &Ui) -> f64 {
        match self.now(ui) {
            Time::Native(seconds) => seconds,
            Time::Driven(time) => time.seconds(),
        }
    }

    // A worker is checking an edit against this exact tick. Preserve play
    // intent, but never catch up the wall time spent preparing the edit.
    pub fn hold(&mut self, ui: &Ui) {
        self.seen = Some(self.now(ui));
        self.step_time = Duration::ZERO;
        if !ui.input(|i| i.focused) {
            self.pause();
        } else if self.playing() {
            self.started = Some((self.now(ui), 0));
        }
    }

    pub fn begin_frame(
        &mut self,
        ui: &Ui,
        target: &mut impl PlaybackTarget,
        recording: &mut Recorder,
    ) {
        self.step_time = Duration::ZERO;
        self.seen = Some(self.now(ui));
        if !ui.input(|i| i.focused) || target.dragging() {
            self.pause();
        }
        self.advance(target, self.now(ui), recording);
    }

    pub fn controls(
        &mut self,
        ui: &mut Ui,
        editor: &mut Editor,
        probe: &Probe,
        recording: &mut Recorder,
    ) {
        let enabled = ui.input(|i| i.focused) && !editor.dragging();
        let building = editor.selection().filter(|(_, s)| s.door.is_some());
        if building.is_none() && editor.session.trial.is_none() && self.comparison.is_none() {
            return;
        }
        ui.add_space(6.);
        ui.separator();
        if let Some((id, origin)) = building
            && !editor.session.traffic().is_some_and(|t| t.supply.is_some())
        {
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
        let tick = trial.tick();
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
                                Some(Comparison::pin(&editor.session, m))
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
            Trial::Traffic(t) => self.traffic_status(ui, t, false),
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
        self.transport(ui, editor, recording);
        self.supply_controls(ui, editor, enabled, &Default::default());
        if !self.playing() && enabled {
            self.carrier_controls(ui, editor);
        }
        self.convoy_controls(ui, editor, enabled);
    }

    fn carrier_controls(&mut self, ui: &mut Ui, editor: &mut Editor) {
        let Some(t) = editor.session.traffic() else {
            return;
        };
        let reservations = t.reservations();
        let Some((id, request)) = reservations
            .clone()
            .find(|&(id, _)| id == self.carrier)
            .or_else(|| reservations.clone().next())
        else {
            return;
        };
        self.carrier = id;
        let board = t.supply.as_ref().expect("reserved cargo");
        let label = |id, request: usize| {
            let d = &board.requests[request].demand;
            format!("R{id} · {} to {}", d.good, d.to)
        };
        ui.colored_label(GOLD, "Before pickup");
        egui::ComboBox::from_id_salt("before_pickup")
            .selected_text(label(id, request))
            .show_ui(ui, |ui| {
                for (id, request) in reservations {
                    ui.selectable_value(&mut self.carrier, id, label(id, request));
                }
            });
        let mut order = None;
        ui.horizontal(|ui| {
            if ui
                .button("Sit out trip")
                .on_hover_text("Release the reservation at home")
                .clicked()
            {
                order = Some(Command::Reassign {
                    resident: id,
                    request: None,
                });
            }
            let assign = egui::Button::new(format!("Assign request {}", self.request + 1));
            if ui
                .add_enabled(request != self.request, assign)
                .on_disabled_hover_text("Select a different delivery request above")
                .on_hover_text(
                    "Switch the only active carrier in this crew to another request at home",
                )
                .clicked()
            {
                order = Some(Command::Reassign {
                    resident: id,
                    request: Some(self.request),
                });
            }
        });
        if let Some(cmd) = order {
            editor.error = editor.execute(cmd).err();
            ui.ctx().request_repaint();
        }
    }

    pub fn traffic_status(&self, ui: &mut Ui, t: &crate::traffic::Traffic, preview: bool) {
        let tick = t.tick;
        let c = t.census();
        let label = match t.status {
            TrafficStatus::Complete => "Complete",
            TrafficStatus::Shortage => "Out of stock",
            TrafficStatus::Stalled => "Stalled",
            TrafficStatus::Running if preview => "Held for preview",
            TrafficStatus::Running if self.playing() => "Running",
            TrafficStatus::Running => "Paused",
        };
        if let Some(s) = &c.supply {
            if t.supply.as_ref().is_some_and(|board| !board.right_of_way) {
                ui.colored_label(GOLD, "Right of way off");
            } else if s.yielding_crews > 0 {
                ui.colored_label(GOLD, format!("Yielding convoys: {}", s.yielding_crews));
            }
            ui.colored_label(GOLD, format!("{label} · {} / {} idle", s.idle, c.total));
            ui.label(format!("{} reserved · {} carried", s.reserved, s.carried));
            ui.label(format!(
                "{} delivered · {} unclaimed",
                s.delivered, s.unclaimed
            ));
        } else {
            ui.colored_label(
                GOLD,
                format!("{label} · {} / {} arrived", t.arrived, t.agents.len()),
            );
        }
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
        if let Some(total) = c.cargo.filter(|_| c.supply.is_none()) {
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
        ui.monospace(format!("Tick {tick} · {} stopped", c.waiting + c.blocked));
        if let Some(hit) = t.first_blocker() {
            ui.colored_label(GOLD, format!("Blocked · {} / {:?}", hit.site, hit.part));
        } else if t.status == TrafficStatus::Stalled {
            ui.colored_label(GOLD, "Traffic cannot pass");
        }
    }

    pub fn clock_controls(
        &mut self,
        ui: &mut Ui,
        target: &mut impl PlaybackTarget,
        recording: &mut Recorder,
    ) {
        use super::hud::{PLAY, STEP};
        let enabled = ui.is_enabled() && ui.input(|i| i.focused) && target.has_clock();
        let verb = if self.playing() { "Pause" } else { "Play" };
        let toggle = ui
            .add_enabled(
                enabled,
                egui::Button::new(PLAY.label(verb))
                    .min_size(egui::vec2(104., 32.))
                    .fill(ui.visuals().selection.bg_fill),
            )
            .on_hover_text(PLAY.label(verb))
            .clicked();
        let next = ui
            .add_enabled(
                enabled,
                egui::Button::new(STEP.label("Step")).min_size(egui::vec2(70., 32.)),
            )
            .on_hover_text(STEP.label("Pause and advance one step"))
            .clicked();
        if next || toggle {
            self.playback_input(ui, target, recording, next, toggle);
        } else if enabled {
            self.clock_keys(ui, target, recording);
        }
    }

    /// The play and step keys, with or without their buttons on screen.
    pub fn clock_keys(
        &mut self,
        ui: &Ui,
        target: &mut impl PlaybackTarget,
        recording: &mut Recorder,
    ) {
        use super::hud::{PLAY, STEP};
        if ui.memory(|m| m.focused().is_none()) {
            let (step, play) = ui.input(|i| (STEP.hit(i), PLAY.hit(i)));
            self.playback_input(ui, target, recording, step, play);
        }
    }

    fn playback_input(
        &mut self,
        ui: &Ui,
        target: &mut impl PlaybackTarget,
        recording: &mut Recorder,
        step: bool,
        play: bool,
    ) {
        if ui.ctx().current_pass_index() == 0 && target.has_clock() {
            if step {
                self.pause();
                self.step(target, 1, recording);
                ui.ctx().request_repaint();
            } else if play {
                if self.playing() {
                    self.pause();
                } else {
                    self.play(ui);
                }
            }
        }
        if self.playing() {
            ui.ctx().request_repaint();
        }
    }

    pub fn transport(
        &mut self,
        ui: &mut Ui,
        target: &mut impl PlaybackTarget,
        recording: &mut Recorder,
    ) {
        if target.trial().is_none() {
            return;
        }
        use super::hud::{PLAY, STEP};
        let (focused, play, single) = ui.input(|i| (i.focused, PLAY.hit(i), STEP.hit(i)));
        let enabled = focused && !target.dragging();
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                let label = if self.started.is_some() {
                    "Pause P"
                } else {
                    "Play P"
                };
                let toggle = ui.button(label).clicked();
                let next = ui.button("+1 N").clicked();
                if ui.button("Clear").clicked() {
                    self.pause();
                    self.comparison = None;
                    target.clear();
                } else if enabled {
                    self.playback_input(ui, target, recording, next || single, toggle || play);
                }
            });
        });
    }

    /// The player picks a delivery by its goods and destination. The full
    /// request ledger and custody trace are developer tools.
    pub fn orders<'a>(
        &mut self,
        ui: &mut Ui,
        player: &mut impl PlaybackTarget,
        name: impl Fn(&str) -> &'a str,
        who: impl Fn(&PersonId) -> String,
    ) {
        let Some(Trial::Traffic(t)) = player.trial() else {
            return;
        };
        let Some(board) = &t.supply else { return };
        let open = open_orders(board);
        if !open.contains(&self.request) {
            let Some(&first) = open.first() else {
                ui.label("No order is open");
                return;
            };
            self.request = first;
        }
        let label = |i: usize| {
            let r = &board.requests[i];
            format!(
                "{} to {} · {}/{}",
                r.demand.good,
                name(&r.demand.to),
                r.delivered,
                r.demand.units
            )
        };
        egui::ComboBox::from_id_salt("order")
            .selected_text(label(self.request))
            .width(250.)
            .show_ui(ui, |ui| {
                for i in open {
                    ui.selectable_value(&mut self.request, i, label(i));
                }
            });
        let (source, target) = board.bins(self.request);
        ui.label(format!(
            "{} · {} in {} · {} in {}",
            source.good,
            source.units,
            name(&source.site),
            target.units,
            name(&target.site)
        ));
        let (mut stock, more) = order_buttons(ui, source, board.takes_more(self.request));
        ui.scope(|ui| {
            // Reserve two lines so the order controls and Clear stay put.
            ui.set_min_height(54.);
            if board.production.is_empty() {
                ui.label(format!(
                    "Delivered {} of {}",
                    board.requests[self.request].delivered,
                    board.requests[self.request].demand.units
                ));
            }
            for job in &board.production {
                let site = &job.process.site;
                if t.status == TrafficStatus::Shortage
                    && let Some(item) = job.missing(&board.stock)
                {
                    ui.horizontal(|ui| {
                        ui.colored_label(GOLD, format!("{} needs {}", name(site), item.good));
                        if ui.button(format!("Add 1 {}", item.good)).clicked() {
                            stock = Some(Stock {
                                site: site.clone(),
                                good: item.good.clone(),
                                units: 1,
                            });
                        }
                    });
                } else {
                    let state = station_state(job, board, t, &who);
                    ui.label(format!("{} · {state}", name(site)));
                }
            }
        });
        if let Some(stock) = stock {
            player.restock(stock);
            ui.ctx().request_repaint();
        } else if more {
            player.reorder(self.request);
            ui.ctx().request_repaint();
        }
    }

    pub fn supply_controls(
        &mut self,
        ui: &mut Ui,
        player: &mut impl PlaybackTarget,
        enabled: bool,
        names: &custody::Names,
    ) {
        let Some(Trial::Traffic(t)) = player.trial() else {
            return;
        };
        let Some(board) = &t.supply else {
            return;
        };
        let open = open_orders(board);
        if !open.contains(&self.request) {
            let Some(&first) = open.first() else {
                ui.label("No order is open");
                return;
            };
            self.request = first;
        }
        let mut restock = None;
        let mut reorder = false;
        ui.add_enabled_ui(enabled, |ui| {
            custody::heading(ui, t, &player.orders(), names);
            let label = |i: usize| {
                let r = &board.requests[i];
                format!(
                    "{} · {} to {} · {}/{}",
                    i + 1,
                    r.demand.good,
                    names.of(&r.demand.to),
                    r.delivered,
                    r.demand.units
                )
            };
            let selected = self.request;
            let choices = |ui: &mut Ui| {
                for &id in &open {
                    ui.selectable_value(&mut self.request, id, label(id));
                }
            };
            if open.len() > 3 {
                egui::ComboBox::from_id_salt("request")
                    .selected_text(label(selected))
                    .show_ui(ui, choices);
            } else {
                ui.vertical(choices);
            }
            let (source, target) = board.bins(self.request);
            ui.label(format!(
                "{} stock · {} {} · {} {}",
                source.good,
                names.of(&source.site),
                source.units,
                names.of(&target.site),
                target.units
            ));
            (restock, reorder) = order_buttons(ui, source, board.takes_more(self.request));
            if !board.production.is_empty() {
                ui.colored_label(GOLD, "Production");
                let mut stations = |ui: &mut Ui| {
                    for job in &board.production {
                        let process = &job.process;
                        let site = &process.site;
                        let missing = job.missing(&board.stock);
                        let name = names.of(site);
                        let who = |id: &PersonId| names.of(&id.to_string()).to_owned();
                        ui.label(format!("{name} · {}", station_state(job, board, t, who)))
                            .on_hover_text(format!(
                                "{} ticks per batch · {} {} produced per batch",
                                process.ticks, process.output.units, process.output.good
                            ));
                        if let Some(item) = missing
                            && t.status == TrafficStatus::Shortage
                            && ui
                                .button(format!("Add 1 {} at {name}", item.good))
                                .clicked()
                        {
                            restock = Some(Stock {
                                site: site.clone(),
                                good: item.good.clone(),
                                units: 1,
                            });
                        }
                    }
                };
                if board.production.len() > 3 {
                    egui::ScrollArea::vertical()
                        .id_salt("production")
                        .max_height(130.)
                        .show(ui, stations);
                } else {
                    stations(ui);
                }
            }
            if matches!(t.status, TrafficStatus::Complete | TrafficStatus::Shortage)
                && ui.button("Copy supply plan").clicked()
            {
                let plan = t.supply_plan().expect("crews are home");
                ui.ctx()
                    .copy_text(serde_json::to_string(&plan).expect("serializable supply plan"));
            }
        });
        if let Some(stock) = restock {
            player.restock(stock);
            ui.ctx().request_repaint();
        } else if reorder {
            player.reorder(self.request);
            ui.ctx().request_repaint();
        }
    }

    fn convoy_controls(&mut self, ui: &mut Ui, editor: &mut Editor, enabled: bool) {
        use crate::traffic::Control;
        let running = |t: &&crate::Traffic| t.status == TrafficStatus::Running;
        let Some(t) = editor.session.traffic().filter(running) else {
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
            if let Some(board) = &t.supply
                && let Some(id) = route.request
            {
                let job = &board.requests[id].demand;
                let label = if let Some(other) = route.yield_to {
                    format!("Waiting for convoy {}", other + 1)
                } else if route.returning {
                    format!("Returning to {}", job.from)
                } else {
                    format!("Hauling {} to {}", job.good, job.to)
                };
                ui.colored_label(GOLD, label);
            }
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
                let label = super::road_label(&editor.session.world, avoid);
                ui.colored_label(GOLD, format!("Avoiding {label}"));
                ui.label(format!(
                    "{:.1} m to {:.1} m",
                    old.distance, route.current.distance
                ));
            } else {
                let roads = &editor.session.world.roads;
                let mut options = |ui: &mut Ui| {
                    for id in roads.keys() {
                        let label = super::road_label(&editor.session.world, id);
                        if ui.button(format!("Avoid {label}")).clicked() {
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

/// Of the processes at a site the one that says most about it: one that
/// waits for somebody, then one at work, then one short of a good.
pub(super) fn station_at<'a>(
    site: &str,
    t: &'a crate::traffic::Traffic,
) -> Option<&'a crate::traffic::Station> {
    let board = t.supply.as_ref()?;
    (board
        .production
        .iter()
        .filter(|job| job.process.site == site))
    .min_by_key(|job| {
        (
            t.waits_for(job).is_empty(),
            job.batch.is_none(),
            job.missing(&board.stock).is_none(),
        )
    })
}

/// Whom a process waits for, as `who` calls them, or who fell and leaves it
/// standing still.
pub(super) fn missing_hands(
    job: &crate::traffic::Station,
    t: &crate::traffic::Traffic,
    who: impl Fn(&PersonId) -> String,
) -> Option<String> {
    let names = |seats: &[usize]| {
        let name = |&i: &usize| {
            let a = &t.agents[i];
            a.person.as_ref().map_or_else(|| a.who(i), &who)
        };
        seats.iter().map(name).collect::<Vec<_>>().join(", ")
    };
    let missing = t.waits_for(job);
    if missing.iter().any(|&i| t.agents[i].person.is_none()) {
        return Some("stands still · nobody has the work".into());
    }
    let fallen = |i: &usize| t.agents[*i].fallen.is_some();
    let fallen: Vec<_> = missing.iter().copied().filter(fallen).collect();
    if !fallen.is_empty() {
        return Some(format!("stands still · {} fell", names(&fallen)));
    }
    (!missing.is_empty()).then(|| format!("waits for {}", names(&missing)))
}

/// What a station is doing, in the words every text about it uses.
pub(super) fn activity(
    job: &crate::traffic::Station,
    board: &crate::traffic::Supply,
    t: &crate::traffic::Traffic,
    who: impl Fn(&PersonId) -> String,
) -> String {
    use crate::traffic::Does;
    match job.does(&board.stock, &t.agents) {
        Does::WaitsForHands => missing_hands(job, t, who).expect("somebody is away"),
        Does::Works => "working".into(),
        Does::Lacks(bin) => format!("waits for {}", board.stock[bin].good),
        Does::Starts => "ready".into(),
        Does::Rests => "nothing asked".into(),
    }
}

/// One station's batch count and what it is doing, as every panel shows it.
pub(super) fn station_state(
    job: &crate::traffic::Station,
    board: &crate::traffic::Supply,
    t: &crate::traffic::Traffic,
    who: impl Fn(&PersonId) -> String,
) -> String {
    let units = u64::from(job.process.output.units);
    let more = match u64::from(job.asked) * units {
        0 => String::new(),
        n => format!(" · {n} more to make"),
    };
    format!(
        "{} · {} made{more} · {}",
        job.process.output.good,
        u64::from(job.finished) * units,
        activity(job, board, t, who)
    )
}
