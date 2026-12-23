//! What the buildings use up: the marks over their roofs, the rows on their
//! card and the words for a lack. Goods and sites are the delivery's data.
use super::{GOLD, INK, MUTED, Survey, Ui, controls::Control, controls::Stage, egui};
use crate::{
    TICK_HZ,
    traffic::{
        Schedule,
        needs::{Cause, MissRow, Use},
    },
};
use egui::{Color32, Pos2, Rect, Stroke, Vec2};

/// Periods to choose from, in ticks.
const PERIODS: [u32; 5] = [600, 1200, 1800, 3600, 7200];
/// Units drawn over a roof before they are only counted as many.
const PIPS: u32 = 5;
const PIP: f32 = 4.;
const HELD: Color32 = Color32::from_rgb(232, 206, 158);

/// Ticks as a player reads them, at normal speed.
fn time(ticks: u64) -> String {
    let seconds = ticks.div_ceil(u64::from(TICK_HZ));
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

/// What a missing good waits for now, or waited for when it was missed, with
/// each site by its name.
pub(in crate::viewer) fn cause(
    miss: &MissRow<'_>,
    now: bool,
    name: impl Fn(&str) -> String,
) -> String {
    let (good, site) = (miss.cause_good, name(miss.cause_site));
    let (is, waits) = match now {
        true => ("is", "waits"),
        false => ("was", "waited"),
    };
    match miss.cause {
        Cause::NothingComing => format!("no {good} {is} coming to {site}"),
        Cause::NoCarrier => format!("{good} at {site} {waits} for a carrier"),
        Cause::OnTheWay => format!("{good} {is} on the way to {site}"),
        Cause::Making => format!("{site} {is} making {good}"),
        Cause::NoWorker => format!("{site} {waits} for someone to make {good}"),
    }
}

/// What a site holds of the goods it uses up.
#[derive(Clone, Copy)]
pub(super) struct Larder {
    units: u32,
    short: bool,
}

impl Larder {
    pub fn size(self) -> Vec2 {
        let n = self.units.clamp(1, PIPS) as f32;
        Vec2::new(n * 2.5 * PIP + PIP + 4., 2. * PIP + 8.)
    }

    /// One filled pip for each unit there, an empty one for none, and a
    /// gold edge when the site went short.
    pub fn paint(self, p: &egui::Painter, plate: Rect) {
        p.rect_filled(plate, plate.height() * 0.5, INK);
        if self.short {
            let edge = Stroke::new(2., GOLD);
            p.rect_stroke(plate, plate.height() * 0.5, edge, egui::StrokeKind::Outside);
        }
        let n = self.units.clamp(1, PIPS);
        for i in 0..n {
            let x = (i as f32 - 0.5 * (n - 1) as f32) * 2.5 * PIP;
            let at: Pos2 = plate.center() + Vec2::new(x, 0.);
            if self.units == 0 {
                let color = if self.short { GOLD } else { MUTED };
                p.circle_stroke(at, PIP, Stroke::new(1.5, color));
            } else {
                p.circle_filled(at, PIP, HELD);
            }
        }
    }
}

/// The lacks of a delivery in a driver reply.
#[derive(serde::Serialize)]
pub(in crate::viewer) struct Unmet<'a> {
    /// How many came before the latest.
    older: u64,
    latest: Vec<MissRow<'a>>,
}

impl Survey {
    fn board(&self) -> Option<&crate::traffic::Supply> {
        self.live.cache.delivery()?.supply.as_deref()
    }

    /// The good a site went short of and still lacks.
    pub(super) fn short_of(&self, id: &str) -> Option<&str> {
        let mut uses = self.board()?.uses(id);
        uses.find(|u| u.3).map(|(need, ..)| need.good.as_str())
    }

    /// What a site holds of all it uses up, if it uses up anything.
    pub(super) fn larder(&self, id: &str) -> Option<Larder> {
        (self.board()?.uses(id)).fold(None, |sum, (_, _, units, short)| {
            let sum = sum.unwrap_or(Larder {
                units: 0,
                short: false,
            });
            Some(Larder {
                units: sum.units.saturating_add(units),
                short: sum.short || short,
            })
        })
    }

    pub fn unmet(&self) -> Option<Unmet<'_>> {
        let (older, latest) = self.board()?.miss_rows(8);
        (!latest.is_empty()).then_some(Unmet { older, latest })
    }

    /// What a short need lacks and what that waits for, both as of now, and
    /// the order that brings it.
    fn lack(&self, need: &Use) -> Option<(String, Option<usize>)> {
        let t = self.live.cache.delivery()?;
        let (row, coming) = t.supply.as_deref()?.lack(t.tick, need);
        let ordered = match coming {
            0 => String::new(),
            n => format!("{n} on order · "),
        };
        let why = cause(&row, true, |id| self.site_name(id));
        Some((
            format!("short of {} · {ordered}{why}", need.good),
            row.order,
        ))
    }

    /// The first site that is short, and what it waits for.
    pub(super) fn shortfall(&self) -> Option<String> {
        let board = self.board()?;
        let need = board.needs.iter().find(|n| {
            let mut uses = board.uses(&n.site);
            uses.any(|(u, _, _, short)| short && u.good == n.good)
        })?;
        let site = self.site_name(&need.site);
        Some(format!("{site} is {}", self.lack(need)?.0))
    }

    /// Why time runs on when the work does not, or would if it were not
    /// paused.
    pub(super) fn time_runs_on(&self) -> Option<String> {
        use crate::traffic::TrafficStatus;
        let t = self.live.cache.delivery()?;
        if t.status == TrafficStatus::Running {
            return None;
        }
        let mut needs = self.board()?.needs.iter().filter(|n| n.schedule.is_some());
        let first = needs.next()?;
        let site = self.site_name(&first.site);
        let clock = match self.playback.playing() {
            true => "Time runs on",
            false => "Paused",
        };
        Some(match needs.count() {
            0 => format!("{clock} · {site} uses up {}", first.good),
            n => format!("{clock} · {site} and {n} more use up goods"),
        })
    }

    /// What a building uses up, with the controls to change it.
    pub(super) fn needs_card(&self, ui: &mut Ui, id: &str) -> Option<Control> {
        let t = self.live.cache.delivery()?;
        let board = t.supply.as_deref()?;
        let mut chosen = None;
        let mut order = None;
        let mut set = |good: &str, schedule: Option<Schedule>| {
            chosen = Some(Control::SetNeed {
                site: id.into(),
                good: good.into(),
                schedule,
            });
        };
        for (need, schedule, units, short) in board.uses(id) {
            let Schedule {
                units: takes,
                ticks,
            } = schedule;
            let good = &need.good;
            ui.colored_label(
                Color32::WHITE,
                format!(
                    "Uses up {takes} {good} every {} · {units} here",
                    time(ticks.into())
                ),
            );
            let next = time(need.due - t.tick);
            let count = format!("Had it {} times, went without {}", need.met, need.missed);
            if short && let Some((lack, request)) = self.lack(need) {
                ui.colored_label(GOLD, format!("Now {lack}"));
                if let Some(request) = request
                    && ui
                        .button(format!("Order +1 {good}"))
                        .on_hover_text(format!("Add one unit to request {request}"))
                        .clicked()
                {
                    order = Some(Control::Reorder { request, units: 1 });
                }
                let rows = board.miss_rows(usize::MAX).1;
                let last = (rows.iter().rev()).find(|m| m.site == id && m.good == *good);
                if let Some(miss) = last {
                    let why = cause(miss, false, |id| self.site_name(id));
                    let from = miss.order.map_or("no order brought it".into(), |i| {
                        let from = &board.requests[i].demand.from;
                        format!("request {i} from {}", self.site_name(from))
                    });
                    ui.colored_label(
                        MUTED,
                        format!("Went short at tick {} · {from} · {why}", miss.tick),
                    );
                }
            }
            ui.colored_label(MUTED, format!("{count} · next in {next}"));
            ui.horizontal(|ui| {
                let less = egui::Button::new(format!("Less {good}"));
                if ui.add_enabled(takes > 1, less).clicked() {
                    set(
                        good,
                        Some(Schedule {
                            units: takes - 1,
                            ticks,
                        }),
                    );
                }
                if ui.button(format!("More {good}")).clicked() {
                    set(
                        good,
                        Some(Schedule {
                            units: takes.saturating_add(1),
                            ticks,
                        }),
                    );
                }
                ui.menu_button("How often", |ui| {
                    for ticks in PERIODS {
                        if ui.button(format!("Every {}", time(ticks.into()))).clicked() {
                            set(
                                good,
                                Some(Schedule {
                                    units: takes,
                                    ticks,
                                }),
                            );
                            ui.close();
                        }
                    }
                });
                if ui
                    .button("Stop")
                    .on_hover_text(format!("No longer use up {good}"))
                    .clicked()
                {
                    set(good, None);
                }
            });
        }
        let mut goods: Vec<_> = board.stock.iter().map(|bin| bin.good.as_str()).collect();
        goods.sort_unstable();
        goods.dedup();
        goods.retain(|good| board.uses(id).all(|(need, ..)| need.good != *good));
        if !goods.is_empty() {
            ui.menu_button("Use up…", |ui| {
                for good in goods {
                    if ui.button(good).clicked() {
                        set(
                            good,
                            Some(Schedule {
                                units: 1,
                                ticks: 1800,
                            }),
                        );
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text("Let this building use up a good from now on");
        }
        order.or(chosen)
    }
}
