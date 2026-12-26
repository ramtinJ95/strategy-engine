//! What was lost since a moment, as the player reads it: who fell, what broke
//! and which work stands still. The panel lies where nothing else does. With
//! no such place, as while people fight, it is one line.
use super::{
    GOLD, MUTED, Rect, Survey, Ui,
    controls::{Control, Stage},
    egui,
    hud::framed,
    map::Sign,
};
use crate::{
    environment::hour,
    regions::{Broke, Fell, Stands},
    sightings::Moment,
    traffic::still::{Still, Why},
    viewer::{
        format::{capital, shortened, title},
        hud::MARGIN,
        survey::preview::BLOCKED,
    },
};
use egui::{Align2, Color32};
use std::sync::Arc;

/// How far back the player can ask, in hours.
const BACK: [u32; 3] = [6, 12, 24];
/// A day of the valley's time, as `Moment::lived` counts it.
const DAY: u64 = 1440 * MINUTE;
const MINUTE: u64 = 60 * crate::TICK_HZ as u64;
const WIDTH: f32 = 388.;
/// What the scroll bar takes of it, beside the text.
const BAR: f32 = 8.;
/// Less than this is no room for the list, or for one line.
const LIST: f32 = 170.;
const LINE: f32 = 44.;

/// The tallest strip at the right or the left edge that no panel is in.
fn room(rect: Rect, width: f32, panels: &[Rect]) -> Rect {
    let width = width.min(rect.width());
    let strips = [Align2::RIGHT_TOP, Align2::LEFT_TOP].map(|edge| {
        let column = edge.align_size_within_rect(egui::vec2(width, rect.height()), rect);
        let mut taken: Vec<_> = panels.iter().filter(|p| p.intersects(column)).collect();
        taken.sort_by(|a, b| a.top().total_cmp(&b.top()));
        let (mut from, mut best) = (rect.top(), Rect::NOTHING);
        let mut free = |from: f32, to: f32| {
            if to - from > best.height().max(0.) {
                best = Rect::from_x_y_ranges(column.x_range(), from..=to);
            }
        };
        for p in taken {
            free(from, p.top() - MARGIN);
            from = from.max(p.bottom() + MARGIN);
        }
        free(from, rect.bottom());
        best
    });
    let [right, left] = strips;
    // It does not change sides for a few pixels.
    match left.height() > 1.5 * right.height() {
        true => left,
        false => right,
    }
}

pub(super) struct Page {
    title: String,
    /// In one line, for when there is no room.
    brief: String,
    forgotten: Option<String>,
    /// Each under its heading.
    parts: Vec<(String, Vec<Row>)>,
}

struct Row {
    name: String,
    text: String,
    color: Color32,
    /// Empty where there is nothing left to go to.
    go: Vec<Control>,
}

/// Which day it was so long ago, by what the clock shows now.
fn day(ago: u64, clock: u64) -> String {
    match ago.saturating_sub(clock).div_ceil(DAY) {
        0 => " today".into(),
        1 => " yesterday".into(),
        days => format!(", {days} days ago"),
    }
}

impl Survey {
    fn losses_page(&self) -> Option<Arc<Page>> {
        let key = self.places_key();
        if let Some((cached, page)) = &self.derived.borrow().losses
            && *cached == key
        {
            return page.clone();
        }
        let page = self.build_losses().map(Arc::new);
        self.derived.borrow_mut().losses = Some((key, page.clone()));
        page
    }

    fn build_losses(&self) -> Option<Page> {
        let lost = self.live.cache.losses_shown()?;
        let clock = self.live.cache.environment.clock();
        let from = (lost.since * MINUTE as f64).round() as u64;
        let span = lost.now.lived.saturating_sub(from);
        // The hour alone is enough while the list reaches back less than a day.
        let when = |minute: u16, ago: u64| match span < DAY {
            true => hour(minute),
            false => hour(minute) + &day(ago, clock),
        };
        let at = |then: &Moment| when(then.minute, lost.now.lived - then.lived);
        let title = if from == 0 {
            "Lost so far".into()
        } else {
            let then = (clock + DAY - span % DAY) % DAY;
            format!("Lost since {}", when((then / MINUTE) as u16, span))
        };
        // The latest first: that is what the player has not read yet. The
        // valley's own are those with a house or work here.
        let own = |f: &&Fell| f.home.is_some() || f.work.is_some();
        let (own, others): (Vec<_>, Vec<_>) = lost.fallen.iter().rev().partition(own);
        let fell = |all: Vec<&Fell>, color| -> Vec<_> {
            (all.into_iter().map(|f| self.fell(f, &at(&f.at), color))).collect()
        };
        let broken = lost.broken.iter().rev();
        let broken = broken.map(|b| self.broke(b, &at(&b.at))).collect();
        let still = lost.still.iter().map(|s| self.still(s)).collect();
        let (own, others) = (fell(own, BLOCKED), fell(others, Color32::WHITE));
        let none = match lost.forgotten {
            None => "none",
            Some(_) => "none known",
        };
        let parts: [(_, _, Vec<Row>); 4] = [
            ("Fallen", none, own),
            ("Others who fell", "", others),
            ("Broken", none, broken),
            ("Stands still now", "none", still),
        ];
        let full = (["Fallen", "Others", "Broken", "Still"].iter().zip(&parts))
            .filter(|(_, (.., rows))| !rows.is_empty());
        let mut brief = vec![title.clone()];
        brief.extend(full.map(|(part, (.., rows))| format!("{part} {}", rows.len())));
        if brief.len() == 1 {
            brief.push(none.into());
        }
        let parts = parts.into_iter().filter_map(|(part, none, rows)| {
            Some(match (rows.len(), none) {
                (0, "") => return None,
                (0, none) => (format!("{part} · {none}"), rows),
                (n, _) => (format!("{part} · {n}"), rows),
            })
        });
        Some(Page {
            title,
            brief: brief.join(" · "),
            forgotten: (lost.forgotten)
                .map(|then| format!("What was lost up to {} is not known", at(&then))),
            parts: parts.collect(),
        })
    }

    fn fell(&self, f: &Fell, at: &str, color: Color32) -> Row {
        let mut text = capital(f.kind.name());
        if let Some(home) = &f.home {
            text += &format!(" of {}", self.site_name(home));
        }
        text += &format!(" · fell {at}");
        if let Some(site) = &f.work {
            text += &format!(" · {}", self.job_words(site, f.makes.as_deref()));
        }
        Row {
            name: f.name.clone(),
            text,
            color,
            go: self.show_person(&f.person),
        }
    }

    fn broke(&self, b: &Broke, at: &str) -> Row {
        let site = self.live.cache.loaded_site(&b.site);
        let called = |part: &String| site.map_or_else(|| part.clone(), |s| s.part_called(part));
        let parts = std::iter::once(&b.part).chain(&b.with).map(called);
        let parts = title(&shortened(parts.collect(), 2));
        let stalled =
            |order: &String| match self.work_sign(self.live.works().find(|w| w.id == *order)?) {
                Sign::Goes(_) => None,
                sign => Some(format!("repair ordered · {}", sign.says())),
            };
        let (now, color) = match (b.now, &b.order) {
            (Stands::Up, _) => ("stands again".into(), MUTED),
            (Stands::Gone, _) => ("taken away since".into(), MUTED),
            (Stands::Down, None) => ("no repair ordered".into(), GOLD),
            (Stands::Down, Some(order)) => match stalled(order) {
                Some(why) => (why, GOLD),
                None => ("repair ordered".into(), Color32::WHITE),
            },
        };
        let go = match self.stands_at(&b.site) {
            Some(_) => self.show_site(&b.site),
            None => Vec::new(),
        };
        Row {
            name: self.site_name(&b.site),
            text: format!("{parts} · broke {at} · {now}"),
            color,
            go,
        }
    }

    fn still(&self, s: &Still) -> Row {
        let good = s.good.as_deref().unwrap_or_default();
        let what = match &s.makes {
            Some(makes) => format!("makes no {makes}"),
            None => format!("{good} waits for a carrier"),
        };
        let who = s.who.iter().map(|id| self.person_name(id)).collect();
        let who = shortened(who, 2);
        let down = s.part.as_ref().map(|part| {
            let site = self.live.cache.loaded_site(&s.site);
            site.map_or_else(|| part.clone(), |site| site.part_called(part))
        });
        let why = match s.why {
            Why::Broken => format!(" · {} down", down.unwrap_or_default()),
            Why::Fell => format!(" · {who} fell"),
            Why::Called => format!(" · {who} called away"),
            Why::Away => format!(" · {who} off the job"),
            Why::Lacks => format!(" · no {good} there"),
            Why::Nobody if s.makes.is_some() => " · nobody has the work".into(),
            Why::Nobody => String::new(),
        };
        Row {
            name: self.site_name(&s.site),
            text: what + &why,
            color: GOLD,
            go: self.show_site(&s.site),
        }
    }

    pub(super) fn losses_panel(&mut self, ui: &Ui, rect: Rect) {
        if self.hud.drawer.is_some() {
            return;
        }
        let Some(page) = self.losses_page() else {
            return;
        };
        let room = room(rect.shrink(MARGIN), WIDTH, &self.hud.panels);
        if room.height() < LINE {
            return;
        }
        let area = egui::Area::new(egui::Id::unique("losses"))
            .fixed_pos(room.right_bottom())
            .pivot(Align2::RIGHT_BOTTOM)
            .movable(false)
            .fade_in(false);
        let mut go = Vec::new();
        let shown = framed(area, ui, |ui| {
            ui.set_width(room.width() - 20.);
            // A shorter list before it must not cap this one.
            ui.set_max_height(room.height() - 20.);
            match room.height() < LIST {
                true => drop(ui.add(egui::Label::new(&page.brief).truncate())),
                false => go = self.losses_rows(ui, &page),
            }
        });
        self.hud.panels.push(shown);
        for control in go {
            self.control(control);
        }
    }

    fn losses_rows(&self, ui: &mut Ui, page: &Page) -> Vec<Control> {
        let mut go = Vec::new();
        ui.spacing_mut().interact_size.y = 26.;
        ui.horizontal_wrapped(|ui| {
            ui.strong(&page.title);
            go.extend(self.losses_choice(ui));
            if ui.button("Close").clicked() {
                go = vec![Control::ShowLosses { since: None }];
            }
        });
        let list = egui::ScrollArea::vertical().max_height(ui.available_height());
        list.show(ui, |ui| {
            ui.set_max_width(ui.available_width() - BAR);
            if let Some(forgotten) = &page.forgotten {
                ui.colored_label(GOLD, forgotten);
            }
            for (part, rows) in &page.parts {
                ui.colored_label(MUTED, part);
                for row in rows {
                    ui.horizontal_wrapped(|ui| {
                        if row.go.is_empty() {
                            ui.label(&row.name);
                        } else if ui.button(&row.name).clicked() {
                            go.clone_from(&row.go);
                        }
                        ui.colored_label(row.color, &row.text);
                    });
                }
            }
        });
        go
    }

    /// How far back, up to now.
    fn losses_choice(&self, ui: &mut Ui) -> Option<Control> {
        let now = self.live.cache.now().minutes();
        let mut since = None;
        for hours in BACK {
            if ui.button(format!("{hours} h")).clicked() {
                since = Some((now - f64::from(hours * 60)).max(0.));
            }
        }
        if ui.button("All").clicked() {
            since = Some(0.);
        }
        since.map(|since| Control::ShowLosses { since: Some(since) })
    }

    pub(super) fn losses_menu(&mut self, ui: &mut Ui) {
        let choice = ui.horizontal_wrapped(|ui| {
            ui.label("What was lost");
            self.losses_choice(ui)
        });
        if let Some(control) = choice.inner {
            self.control(control);
            // The drawer lies where the answer goes.
            self.hud.drawer = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LINE, LIST, MARGIN, Rect, WIDTH, egui, room};

    /// In the smallest window, with the alerts, a group and a card on screen.
    #[test]
    fn losses_never_lie_on_another_panel() {
        let scene = Rect::from_min_size(egui::pos2(0., 66.), egui::vec2(790., 406.));
        let scene = scene.shrink(MARGIN);
        let sized = |at: egui::Align2, x, y| at.align_size_within_rect(egui::vec2(x, y), scene);
        let alerts = sized(egui::Align2::RIGHT_TOP, 374., 100.);
        let group = sized(egui::Align2::LEFT_TOP, 260., 70.);
        let card = sized(egui::Align2::LEFT_BOTTOM, 352., 280.);
        for (panels, least) in [
            (vec![], LIST),
            (vec![alerts, group], LIST),
            (vec![alerts, group, card], LIST),
            (vec![alerts.expand2(egui::vec2(0., 90.)), group, card], LINE),
        ] {
            let at = room(scene, WIDTH, &panels);
            assert!(at.height() >= least && scene.contains_rect(at), "{at:?}");
            assert!(!panels.iter().any(|p| p.intersects(at)), "{at:?}");
        }
    }
}
