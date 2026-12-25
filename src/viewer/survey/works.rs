//! What was ordered to be built and does not stand yet: its outline on the
//! land, the goods that lie there for it, whom or what it waits for, and the
//! controls of an order. It all comes from the delivery's own state.
use super::{
    Camera, GOLD, INK, MUTED, Rect, Survey, Ui,
    controls::{Control, Stage},
    egui,
    map::{Place, Sign, Thing},
    preview,
};
use crate::{
    Site,
    traffic::{
        build::{Build, Job, Phase},
        needs::Cause,
    },
};
use egui::{Color32, Stroke, Vec2};
use glam::Vec3Swizzles;

/// What lies ready of a good, and the part that will stand.
const LOG: Color32 = Color32::from_rgb(196, 146, 88);
const PLAN: Color32 = Color32::from_rgb(226, 238, 240);
/// How near to where an order is worked on somebody is there.
const BY: f64 = 5.;
const NO_ROOM: &str = "no room to set the goods down";
/// Said of an edit that would have made something new.
pub(super) const NOT_BUILT: &str = "Not built";
const LOST: &str = "What came for it is lost";
/// Units drawn at a site before the rest is only counted.
const LOGS: u32 = 8;

/// What an order has too little of: the line on its card, and its pin's.
struct Lack {
    line: String,
    sign: Sign,
}

/// Every broken part of a site that can stand again, with what comes up with
/// it: the repair clicked, to be ordered as work.
pub(super) fn repair_menu(ui: &mut Ui, id: &str, site: &Site) -> Option<Control> {
    if site.broken.is_empty() {
        return None;
    }
    let mut control = None;
    ui.menu_button("Order repair", |ui| {
        for part in &site.broken {
            let raised = site.clone().mend_part(part);
            let name = super::barriers::title(&site.part_called(part));
            let label = match raised.as_deref() {
                Ok([]) | Err(_) => name,
                Ok(raised) => {
                    let with: Vec<_> = raised.iter().map(|p| site.part_called(p)).collect();
                    format!("{name} · with {}", with.join(", "))
                }
            };
            let entry = ui.add_enabled(raised.is_ok(), egui::Button::new(label));
            if (entry.on_disabled_hover_text("What it rests on is broken too")).clicked() {
                let (id, part) = (id.into(), part.clone());
                control = Some(Control::OrderWork {
                    work: Job::Repair { id, part },
                    worker: None,
                });
                ui.close();
            }
        }
    });
    control
}

impl Build {
    /// Whose card shows it: that of the site under repair, or its own.
    pub(super) fn card(&self) -> &str {
        match &self.work {
            Job::Repair { id, .. } => id,
            _ => &self.id,
        }
    }

    /// Where its sign stands.
    fn at(&self, repaired: Option<&Site>) -> glam::DVec2 {
        match &self.work {
            Job::Repair { .. } => repaired.map_or(self.spot, |site| site.center),
            Job::Wall { points, .. } => glam::IVec2::from(points[1]).as_dvec2(),
            Job::FitOpening { at, .. } => glam::IVec2::from(*at).as_dvec2(),
            Job::Building { center, .. } => (*center).into(),
        }
    }
}

impl Survey {
    fn build(&self, order: &str) -> Option<&Build> {
        let t = self.live.cache.delivery()?;
        t.builds().iter().find(|b| b.id == order)
    }

    /// What to say of goods that a call-off threw away, if any had come.
    pub(super) fn lost_with(&self, order: &str) -> String {
        let came = (self.build(order)).is_some_and(|b| {
            let board = self.live.cache.delivery().and_then(|t| t.supply.as_ref());
            board.is_some_and(|board| board.came_for(b) > 0)
        });
        match came {
            true => format!(" · {LOST}"),
            false => String::new(),
        }
    }

    /// Whether somebody has goods for an order in hand.
    pub(super) fn goods_come(&self, order: &str) -> bool {
        let t = self.live.cache.delivery().zip(self.build(order));
        t.is_some_and(|(t, b)| t.goods_come(b))
    }

    /// What an order for work is called, by its site in the delivery.
    pub(super) fn work_name(&self, order: &str) -> Option<String> {
        Some(self.job_name(&self.build(order)?.work))
    }

    pub(super) fn job_name(&self, work: &Job) -> String {
        match work {
            Job::Repair { id, part } => {
                let site = self.live.cache.loaded_site(id);
                let part = site.map_or(part.clone(), |s| s.part_called(part));
                format!("Repair of {} · {part}", self.site_name(id))
            }
            Job::Wall { kit, .. } => format!("New {kit} wall"),
            Job::FitOpening { wall, .. } => {
                format!("New gate · {}", super::barriers::line_name(wall))
            }
            Job::Building { role, .. } => format!("New {}", role.entry().name.to_lowercase()),
        }
    }

    /// The first good that is not all there, and what the rest waits for.
    fn lacks(&self, b: &Build) -> Option<Lack> {
        let t = self.live.cache.delivery()?;
        let board = t.supply.as_deref()?;
        (b.phase == Phase::Gathers).then_some(())?;
        (b.takes.goods.iter().zip(&b.requests)).find_map(|(a, &r)| {
            let row = t.stopped(board.waits_for(t.tick, r)?);
            let why = match b.crowded {
                true => NO_ROOM.into(),
                false => super::needs::cause(&row, true, |id| self.site_name(id)),
            };
            let come = board.requests[r].delivered;
            let good = &a.good;
            let line = format!("{come} of {} {good} there · {why}", a.units);
            let sign = match row.cause {
                _ if b.crowded => Sign::Blocked(NO_ROOM.into()),
                Cause::NothingComing => Sign::Short(good.clone()),
                Cause::NoCarrier if t.nobody_takes(r) => Sign::Waits("waits for a carrier".into()),
                Cause::NoWay if let Some(gate) = row.shut_by => {
                    Sign::Blocked(format!("{} is shut", self.site_name(gate)))
                }
                Cause::NoWay => Sign::Blocked("no way for the goods".into()),
                Cause::NoCarrier => Sign::Goes(format!("{good} waits for a carrier")),
                Cause::OnTheWay => Sign::Goes(format!("{good} on the way")),
                Cause::Making => Sign::Goes(format!("{good} being made")),
                Cause::NoWorker => Sign::Waits(format!("waits for someone to make {good}")),
            };
            Some(Lack { line, sign })
        })
    }

    /// What an order waits for or who works on it, and whether it goes on
    /// only once the player does something.
    pub(super) fn work_state(&self, b: &Build) -> (Vec<String>, bool) {
        let t = self.live.cache.delivery();
        let who = b.worker.as_ref().map(|id| self.person_name(id));
        let (mut lines, mut stuck) = (Vec::new(), false);
        if let Some(lack) = self.lacks(b) {
            lines.push(lack.line);
            stuck |= !matches!(lack.sign, Sign::Goes(_));
        }
        let tick = t.map_or(0, |t| t.tick);
        match (&b.phase, who) {
            (Phase::Held { why, .. }, _) => {
                lines.push(format!("Done · Cannot stand yet · {}", self.blocker(why)));
                stuck = true;
            }
            (Phase::Runs { due }, Some(who)) => {
                let left = super::needs::time(due.saturating_sub(tick));
                lines.push(format!("{who} works on it · {left} left"));
            }
            (_, None) => {
                lines.push("Waits for somebody free to build it".into());
                stuck = true;
            }
            (_, Some(who)) if b.resting => {
                lines.push(format!("Waits for {who} · Off the job"));
                stuck = true;
            }
            (Phase::Gathers, Some(who)) => lines.push(format!("{who} is to build it")),
            (_, Some(who)) if self.barred(b) => {
                lines.push(format!("{who} has no way there"));
                stuck = true;
            }
            (_, Some(who)) => lines.push(format!("{who} is on the way")),
        }
        (lines, stuck)
    }

    /// Whether its worker has no way to it.
    fn barred(&self, b: &Build) -> bool {
        let seat = |t: &crate::Traffic| Some(t.no_way_there(t.seat(b.worker.as_ref()?)?));
        self.live.cache.delivery().and_then(seat).unwrap_or(false)
    }

    /// How far its outline is filled, from 0 to 1, as the work goes on.
    fn work_done(&self, b: &Build) -> f32 {
        let tick = self.live.cache.delivery().map_or(0, |t| t.tick);
        let left = match b.phase {
            Phase::Runs { due } => due.saturating_sub(tick),
            Phase::Waits { ticks_left } => ticks_left,
            // Whoever is in its place shows through.
            _ => return 0.,
        };
        1. - left as f32 / b.takes.ticks.max(1) as f32
    }

    /// The open order whose outline is under a point of the screen.
    pub(super) fn work_at(&self, rect: Rect, camera: Camera, at: egui::Pos2) -> Option<&Build> {
        let mut works = self.live.works();
        works.find(|b| {
            let mut drafts = self.live.drafts(&b.id).iter();
            drafts.any(|draft| preview::in_draft(rect, camera, draft, at))
        })
    }

    /// The open orders with their controls: all, those of one site, or the
    /// one that a card has as its title.
    pub(super) fn work_rows(&self, ui: &mut Ui, only: Option<&str>) -> Option<Control> {
        let mut control = None;
        for b in self.live.works() {
            let titled = only == Some(&b.id);
            if !titled && only.is_some_and(|id| b.on_site() != id) {
                continue;
            }
            if !titled {
                ui.colored_label(Color32::WHITE, self.job_name(&b.work));
            }
            let (lines, stuck) = self.work_state(b);
            for line in lines {
                ui.colored_label(if stuck { GOLD } else { MUTED }, line);
            }
            if let Some(by) = self.work_told_by(&b.id) {
                ui.colored_label(MUTED, format!("Told by {by}"));
            }
            ui.horizontal(|ui| {
                if let Some(who) = &b.worker {
                    if ui.button(self.person_name(who)).clicked() {
                        control = Some(Control::SelectCarrier { id: who.clone() });
                    }
                    let label = if b.resting {
                        "Back to work"
                    } else {
                        "Take off the job"
                    };
                    if ui.button(label).clicked() {
                        control = Some(Control::Duty {
                            carrier: who.clone(),
                            on: b.resting,
                        });
                    }
                }
                if (ui.button("Call off")).on_hover_text(LOST).clicked() {
                    control = Some(Control::CancelWork {
                        order: b.id.clone(),
                    });
                }
            });
        }
        control
    }

    /// Where open orders are, for a pin over the scene.
    pub(super) fn work_places(&self) -> Vec<Place> {
        let place = |b: &Build| {
            let who = b.worker.as_ref().map(|id| self.person_name(id));
            let sign = match (&b.phase, who) {
                (Phase::Held { why, .. }, _) => {
                    // Who or what is in the way. What to do about it is with
                    // the order.
                    let why = self.blocker(why);
                    let mut parts = (why.split(" · "))
                        .filter(|p| !p.ends_with(" unchanged") && *p != NOT_BUILT);
                    Sign::Blocked(parts.next().unwrap_or("cannot stand yet").into())
                }
                (_, None) => Sign::Waits("waits for a builder".into()),
                (_, Some(who)) if b.resting || self.barred(b) => {
                    Sign::Waits(format!("waits for {who}"))
                }
                (_, Some(who)) => match self.lacks(b) {
                    Some(lack) => lack.sign,
                    None if matches!(b.phase, Phase::Runs { .. }) => {
                        Sign::Goes(format!("{who} at work"))
                    }
                    None => Sign::Goes(format!("{who} on the way")),
                },
            };
            let at = b.at(self.live.cache.loaded_site(b.on_site()));
            Place {
                name: self.job_name(&b.work),
                at: at.as_vec2(),
                span: 32.,
                thing: Thing::Site(b.card().into()),
                sign: Some(sign),
            }
        };
        self.live.works().map(place).collect()
    }

    /// Everyone who has a mark over them or is at an open order, whoever works
    /// there or stands in the way, and whether it is a mark.
    pub(in crate::viewer) fn kept_clear(&self) -> impl Iterator<Item = (glam::DVec3, bool)> {
        let seats = (self.live.cache.delivery().into_iter())
            .flat_map(|t| (0..t.agents.len()).map(move |seat| (t, seat)));
        let at = seats.filter_map(|(t, seat)| {
            let marked = super::groups::Mark::of(t, seat).is_some();
            Some((t.agents[seat].at()?, marked))
        });
        at.filter(|(at, marked)| {
            *marked || (self.live.works()).any(|b| b.spot.distance(at.xz()) < BY)
        })
    }

    /// Draw every open order: the outline of what will stand, filled from the
    /// ground up as the work goes on, and beside it one log for each unit
    /// that came and an empty mark for each that has not. Gold means that it
    /// waits for the player.
    pub(super) fn paint_works(&mut self, p: &egui::Painter, rect: Rect, camera: Camera) {
        self.live.keep_drafts();
        let scale = rect.size() / Vec2::from(camera.size.map(|n| n as f32));
        let pixel = |at: glam::DVec2| {
            let (_, y) = self.live.cache.ground_line(&[at], 0.05).pop()?;
            let v = camera.project(glam::vec3(at.x as f32, y? as f32, at.y as f32));
            Some(rect.min + Vec2::new(v.x, v.y) * scale)
        };
        for b in self.live.works() {
            let (_, stuck) = self.work_state(b);
            let line = if stuck { GOLD } else { PLAN };
            for draft in self.live.drafts(&b.id) {
                preview::draft(p, rect, camera, draft, line, self.work_done(b));
            }
            if b.phase != Phase::Gathers {
                continue;
            }
            let Some(at) = pixel(b.drop.side) else {
                continue;
            };
            let there: u32 = (b.takes.goods.iter().zip(&b.requests))
                .filter_map(|(_, &r)| self.live.cache.delivery()?.supply.as_ref()?.requests.get(r))
                .map(|r| r.delivered)
                .sum();
            let units: u32 = b.takes.goods.iter().map(|a| a.units).sum();
            logs(p, at, there, units, stuck.then_some(GOLD));
        }
    }
}

/// Where the goods of work that is aimed at would lie, and the way they would
/// come.
pub(super) fn ahead(
    p: &egui::Painter,
    rect: Rect,
    camera: Camera,
    goods: &crate::regions::GoodsAhead,
    color: Color32,
) {
    let scale = rect.size() / Vec2::from(camera.size.map(|n| n as f32));
    let pixel = |v: glam::DVec3| {
        let v = camera.project(v.as_vec3());
        rect.min + Vec2::new(v.x, v.y) * scale
    };
    let lines = goods.ways.iter().map(|way| {
        let line = way.iter().map(|&v| pixel(v + glam::DVec3::Y * 0.1));
        line.collect::<Vec<_>>()
    });
    for line in lines {
        p.add(egui::Shape::line(line.clone(), Stroke::new(7., INK)));
        p.add(egui::Shape::line(line, Stroke::new(4., color)));
    }
    if let Some(&end) = goods.ways.iter().find_map(|way| way.last()) {
        logs(p, pixel(end), 0, goods.units, None);
    }
}

/// One log for each unit there, an empty one for each still to come.
fn logs(p: &egui::Painter, at: egui::Pos2, there: u32, units: u32, edge: Option<Color32>) {
    let n = units.min(LOGS);
    let filled = if units <= LOGS {
        there
    } else {
        there * LOGS / units
    };
    let one = Vec2::new(14., 5.);
    let rows = n.div_ceil(4);
    let gap = Vec2::new(3., 3.);
    let columns = n.min(4) as f32;
    let size = Vec2::new(
        columns * (one.x + gap.x) + gap.x,
        rows as f32 * (one.y + gap.y) + gap.y,
    );
    let plate = Rect::from_center_size(at, size);
    p.rect_filled(plate, 3., INK);
    if let Some(edge) = edge {
        p.rect_stroke(plate, 3., Stroke::new(2., edge), egui::StrokeKind::Outside);
    }
    for i in 0..n {
        let (column, row) = ((i % 4) as f32, (i / 4) as f32);
        let from = plate.min + gap + Vec2::new(column, row) * (one + gap);
        let log = Rect::from_min_size(from, one);
        if i < filled {
            p.rect_filled(log, 2., LOG);
        } else {
            let line = Stroke::new(1., LOG);
            p.rect_stroke(log, 2., line, egui::StrokeKind::Inside);
        }
    }
}
