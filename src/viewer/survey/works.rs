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

const PLAN: Color32 = Color32::from_rgb(226, 238, 240);
const BY: f64 = 5.;
const NO_ROOM: &str = "no room to set the goods down";
pub(super) const NOT_BUILT: &str = "Not built";
const LOST: &str = "What came for it is lost";
const PILE: u32 = 8;

struct Lack<'a> {
    good: &'a str,
    line: String,
    cause: Cause,
    stuck: bool,
    gate: Option<String>,
}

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

pub(super) fn repair_menu(ui: &mut Ui, id: &str, site: &Site) -> Option<Control> {
    if site.broken.is_empty() {
        return None;
    }
    let mut control = None;
    ui.menu_button("Order repair", |ui| {
        for part in &site.broken {
            let raised = site.clone().mend_part(part);
            let name = crate::viewer::format::title(&site.part_called(part));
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
    pub(super) fn card(&self) -> &str {
        match &self.work {
            Job::Repair { id, .. } => id,
            _ => &self.id,
        }
    }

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

    pub(super) fn lost_with(&self, order: &str) -> String {
        let came = self
            .live
            .cache
            .delivery()
            .is_some_and(|t| t.came_for(order));
        match came {
            true => format!(" · {LOST}"),
            false => String::new(),
        }
    }

    pub(super) fn goods_come(&self, order: &str) -> bool {
        let t = self.live.cache.delivery().zip(self.build(order));
        t.is_some_and(|(t, b)| t.goods_come(b))
    }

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
                false => crate::viewer::format::cause(&row, true, |id| self.site_name(id)),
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

    fn barred(&self, b: &Build) -> bool {
        let seat = |t: &crate::Traffic| Some(t.no_way_there(t.seat(b.worker.as_ref()?)?));
        self.live.cache.delivery().and_then(seat).unwrap_or(false)
    }

    fn work_done(&self, b: &Build) -> f32 {
        let tick = self.live.cache.delivery().map_or(0, |t| t.tick);
        let left = match b.phase {
            Phase::Runs { due } => due.saturating_sub(tick),
            Phase::Waits { ticks_left } => ticks_left,
            _ => return 0.,
        };
        1. - left as f32 / b.takes.ticks.max(1) as f32
    }

    pub(super) fn work_at(&self, rect: Rect, camera: Camera, at: egui::Pos2) -> Option<&Build> {
        let mut works = self.live.works();
        works.find(|b| {
            let mut drafts = self.live.drafts(&b.id).iter();
            drafts.any(|draft| preview::in_draft(rect, camera, draft, at))
        })
    }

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

    pub(super) fn work_sign(&self, b: &Build) -> Sign {
        if let Phase::Held { why, .. } = &b.phase {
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

    pub(in crate::viewer) fn kept_clear(&self) -> impl Iterator<Item = (glam::DVec3, bool)> {
        let unhoused = self.cached_unhoused();
        let seats = (self.live.cache.delivery().into_iter())
            .flat_map(|t| (0..t.agents.len()).map(move |seat| (t, seat)));
        let at = seats.filter_map(move |(t, seat)| {
            let marked = super::groups::Mark::of(t, seat, &unhoused).is_some();
            Some((t.agents[seat].at()?, marked))
        });
        at.filter(|(at, marked)| {
            *marked || (self.live.works()).any(|b| b.spot.distance(at.xz()) < BY)
        })
    }

    pub(super) fn paint_works(&mut self, p: &egui::Painter, rect: Rect, camera: Camera) {
        self.live.keep_drafts();
        let projector = crate::viewer::geometry::ViewportProjector::new(camera, rect);
        let pixel = |at: glam::DVec2| {
            let (_, y) = self.live.cache.ground_line(&[at], 0.05).pop()?;
            Some(projector.ground(at, y? as f32))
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

pub(super) fn ahead(
    p: &egui::Painter,
    rect: Rect,
    camera: Camera,
    goods: &crate::regions::GoodsAhead,
    color: Color32,
) {
    let projector = crate::viewer::geometry::ViewportProjector::new(camera, rect);
    let pixel = |v: glam::DVec3| projector.at_d(v);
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

fn marks(goods: &[crate::traffic::Amount], there: impl Fn(usize) -> u32) -> Vec<(Color32, f64)> {
    let all: u64 = goods.iter().map(|a| u64::from(a.units)).sum();
    let mut marks = Vec::new();
    for (i, a) in goods.iter().enumerate() {
        let n = if all <= u64::from(PILE) {
            u64::from(a.units)
        } else {
            (u64::from(a.units) * u64::from(PILE) / all).max(1)
        };
        let [r, g, b] = crate::render::Load::dye(&a.good);
        // Lighter than on the back, to read on the dark plate.
        let color = Color32::from_rgb(r, g, b).lerp_to_gamma(Color32::WHITE, 0.3);
        let units = u64::from(a.units);
        let filled = u64::from(there(i)) * n;
        marks.extend((0..n).map(|k| {
            let part = filled.saturating_sub(k * units).min(units);
            (color, part as f64 / units as f64)
        }));
    }
    marks
}

fn pile(p: &egui::Painter, at: egui::Pos2, marks: &[(Color32, f64)], edge: Option<Color32>) {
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
        if there >= 1. {
            p.rect_filled(mark, 2., color);
        } else {
            if there > 0. {
                // Compacted cells can hold several units. Keep a partial cell
                // visible, but leave a gap until all of its goods are there.
                let width = (one.x * there as f32).clamp(2., one.x - 2.);
                p.rect_filled(
                    Rect::from_min_size(from, Vec2::new(width, one.y)),
                    2.,
                    color,
                );
            }
            let line = Stroke::new(1., color);
            p.rect_stroke(mark, 2., line, egui::StrokeKind::Inside);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traffic::Amount;

    #[test]
    fn pile_marks_keep_partial_goods_visible_without_claiming_completion() {
        let goods = |good: &str, units| Amount {
            good: good.into(),
            units,
        };
        let small = [goods("timber", 4)];
        let exact = marks(&small, |_| 2);
        assert_eq!(
            exact.iter().map(|m| m.1).collect::<Vec<_>>(),
            [1., 1., 0., 0.]
        );

        for units in [9, 1000] {
            let compact = [goods("timber", units)];
            assert!(marks(&compact, |_| 0).iter().all(|m| m.1 == 0.));
            for delivered in [1, 2, units - 1] {
                let partial = marks(&compact, |_| delivered);
                assert!(partial.iter().any(|m| m.1 > 0.));
                assert!(partial.iter().any(|m| m.1 < 1.));
            }
            assert!(marks(&compact, |_| units).iter().all(|m| m.1 == 1.));
        }

        let mixed = marks(&[goods("timber", 1000), goods("stone", 1000)], |i| {
            if i == 0 { 1 } else { 999 }
        });
        assert_ne!(mixed[0].0, mixed[4].0);
        assert!(mixed[..4].iter().any(|m| m.1 > 0.));
        assert!(mixed[4..].iter().any(|m| m.1 < 1.));
    }
}
