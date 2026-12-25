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

/// The part that will stand.
const PLAN: Color32 = Color32::from_rgb(226, 238, 240);
/// How near to where an order is worked on somebody is there.
const BY: f64 = 5.;
const NO_ROOM: &str = "no room to set the goods down";
/// Said of an edit that would have made something new.
pub(super) const NOT_BUILT: &str = "Not built";
const LOST: &str = "What came for it is lost";
/// Units drawn at a site before each stands for several.
const PILE: u32 = 8;

/// A good that an order has too little of, and its line on the card.
struct Lack<'a> {
    good: &'a str,
    line: String,
    cause: Cause,
    /// It comes only once the player does something.
    stuck: bool,
    /// The shut gate that leaves it no way.
    gate: Option<String>,
}

/// One sign for every good that lacks. What the player has to see to comes
/// first, and says what kind of sign it is.
fn lack_sign(mut lacks: Vec<Lack>) -> Option<Sign> {
    lacks.sort_by_key(|l| (l.cause != Cause::NothingComing, !l.stuck));
    let (first, stuck) = lacks.first().map(|l| (l.cause, l.stuck))?;
    let mut says = Vec::new();
    while let Some(cause) = lacks.first().map(|l| l.cause) {
        let same: Vec<_> = lacks.extract_if(.., |l| l.cause == cause).collect();
        let goods = same
            .iter()
            .map(|l| l.good)
            .collect::<Vec<_>>()
            .join(" and ");
        let wait = if same.len() == 1 { "waits" } else { "wait" };
        says.push(match cause {
            Cause::NothingComing => goods,
            Cause::NoWay => match same.iter().find_map(|l| l.gate.as_ref()) {
                Some(gate) => format!("no way for {goods} · {gate} is shut"),
                None => format!("no way for {goods}"),
            },
            Cause::NoHome => format!("nobody brings {goods}"),
            Cause::NoCarrier => format!("{goods} {wait} for a carrier"),
            Cause::OnTheWay => format!("{goods} on the way"),
            Cause::Making => format!("{goods} being made"),
            Cause::NoWorker => format!("waits for someone to make {goods}"),
        });
    }
    let says = says.join(" · ");
    Some(match first {
        Cause::NothingComing => Sign::Short(says),
        Cause::NoWay => Sign::Blocked(says),
        _ if stuck => Sign::Waits(says),
        _ => Sign::Goes(says),
    })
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

    /// Every good that is not all there, and what the rest of it waits for.
    fn lacks<'a>(&self, b: &'a Build) -> Vec<Lack<'a>> {
        let t = self.live.cache.delivery();
        let board = t.and_then(|t| Some((t, t.supply.as_deref()?)));
        let Some((t, board)) = board.filter(|_| b.phase == Phase::Gathers) else {
            return Vec::new();
        };
        let goods = b.takes.goods.iter().zip(&b.requests);
        let lack = |(a, &r): (&'a crate::traffic::Amount, &usize)| {
            let row = t.stopped(board.waits_for(t, r)?);
            let why = match b.crowded {
                true => NO_ROOM.into(),
                false => super::needs::cause(&row, true, |id| self.site_name(id)),
            };
            let come = board.requests[r].delivered;
            let good = &a.good;
            let line = format!("{come} of {} {good} there · {why}", a.units);
            let stuck = match row.cause {
                _ if b.crowded => true,
                Cause::NothingComing | Cause::NoWay | Cause::NoHome | Cause::NoWorker => true,
                Cause::NoCarrier => t.nobody_takes(r),
                Cause::OnTheWay | Cause::Making => false,
            };
            Some(Lack {
                good,
                line,
                cause: row.cause,
                stuck,
                gate: row.shut_by.map(|id| self.site_name(id)),
            })
        };
        goods.filter_map(lack).collect()
    }

    /// What an order waits for or who works on it, and whether it goes on
    /// only once the player does something.
    pub(super) fn work_state(&self, b: &Build) -> (Vec<String>, bool) {
        let t = self.live.cache.delivery();
        let who = b.worker.as_ref().map(|id| self.person_name(id));
        let (mut lines, mut stuck) = (Vec::new(), false);
        for lack in self.lacks(b) {
            lines.push(lack.line);
            stuck |= lack.stuck;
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

    /// What an open order waits for, the builder and every good, or who is
    /// at it.
    pub(super) fn work_sign(&self, b: &Build) -> Sign {
        if let Phase::Held { why, .. } = &b.phase {
            // Who or what is in the way. What to do about it is with the order.
            let why = self.blocker(why);
            let mut parts =
                (why.split(" · ")).filter(|p| !p.ends_with(" unchanged") && *p != NOT_BUILT);
            return Sign::Blocked(parts.next().unwrap_or("cannot stand yet").into());
        }
        let lack = match b.crowded && b.phase == Phase::Gathers {
            true => Some(Sign::Blocked(NO_ROOM.into())),
            false => lack_sign(self.lacks(b)),
        };
        let who = b.worker.as_ref().map(|id| self.person_name(id));
        let absent: &str = match &who {
            None => "a builder",
            Some(who) if b.resting || self.barred(b) => who,
            Some(who) => {
                return lack.unwrap_or_else(|| match b.phase {
                    Phase::Runs { .. } => Sign::Goes(format!("{who} at work")),
                    _ => Sign::Goes(format!("{who} on the way")),
                });
            }
        };
        let goods = lack.map_or(String::new(), |sign| format!(" · {}", sign.says()));
        Sign::Waits(format!("waits for {absent}{goods}"))
    }

    /// Where open orders are, for a pin over the scene.
    pub(super) fn work_places(&self) -> Vec<Place> {
        let place = |b: &Build| {
            let at = b.at(self.live.cache.loaded_site(b.on_site()));
            Place {
                name: self.job_name(&b.work),
                at: at.as_vec2(),
                span: 32.,
                thing: Thing::Site(b.card().into()),
                sign: Some(self.work_sign(b)),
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
    /// ground up as the work goes on, and beside it a mark for each unit in
    /// the colour of its load, filled once it came. Gold means that it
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
            let board = self.live.cache.delivery().and_then(|t| t.supply.as_ref());
            let there = |i: usize| board.map_or(0, |board| board.requests[b.requests[i]].delivered);
            let marks = marks(&b.takes.goods, there);
            pile(p, at, &marks, stuck.then_some(GOLD));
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
        pile(p, pixel(end), &marks(&goods.goods, |_| 0), None);
    }
}

/// A mark for each unit in the colour of its load, or for several of them, and
/// whether it is there.
fn marks(goods: &[crate::traffic::Amount], there: impl Fn(usize) -> u32) -> Vec<(Color32, bool)> {
    let all: u32 = goods.iter().map(|a| a.units).sum();
    let mut marks = Vec::new();
    for (i, a) in goods.iter().enumerate() {
        let n = match all {
            0..=PILE => a.units,
            _ => (a.units * PILE / all).max(1),
        };
        let [r, g, b] = crate::render::Load::dye(&a.good);
        // Lighter than on the back, to read on the dark plate.
        let color = Color32::from_rgb(r, g, b).lerp_to_gamma(Color32::WHITE, 0.3);
        marks.extend((0..n).map(|k| (color, k < there(i) * n / a.units)));
    }
    marks
}

/// A mark for each unit in its colour, filled if it is there.
fn pile(p: &egui::Painter, at: egui::Pos2, marks: &[(Color32, bool)], edge: Option<Color32>) {
    let n = marks.len();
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
    for (i, &(color, there)) in marks.iter().enumerate() {
        let (column, row) = ((i % 4) as f32, (i / 4) as f32);
        let from = plate.min + gap + Vec2::new(column, row) * (one + gap);
        let mark = Rect::from_min_size(from, one);
        if there {
            p.rect_filled(mark, 2., color);
        } else {
            let line = Stroke::new(1., color);
            p.rect_stroke(mark, 2., line, egui::StrokeKind::Inside);
        }
    }
}
