//! What was lost since a moment, as the player reads it: who fell, what broke
//! and which work stands still. The panel lies where nothing else does. With
//! no such place, as while people fight, it is one line.
use super::{
    GOLD, MUTED, Rect, Survey, Ui,
    controls::{Control, Stage},
    egui,
    hud::framed,
};
use crate::{
    environment::hour,
    regions::{Broke, Fell, Stands},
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
/// Rows of one kind before the rest is a number.
const ROWS: usize = 4;
const WIDTH: f32 = 380.;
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
    parts: Vec<(&'static str, Vec<Row>)>,
}

struct Row {
    name: String,
    text: String,
    color: Color32,
    go: Vec<Control>,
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
        let hours = (lost.now.minutes() - lost.since).max(0.) / 60.;
        let title = if lost.since <= 0. {
            "Lost so far".into()
        } else {
            format!("Lost in the last {} h", hours.ceil().max(1.))
        };
        let count = |n: usize, one: &str, many: &str| match n {
            0 => None,
            1 => Some(one.to_owned()),
            n => Some(format!("{n} {many}")),
        };
        let brief = [
            count(lost.fallen.len(), "1 fell", "fell"),
            count(lost.broken.len(), "1 broke", "broke"),
            count(lost.still.len(), "1 stands still", "stand still"),
        ];
        let brief = brief.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let brief = match brief.is_empty() {
            true => format!("{title} · Nothing"),
            false => format!("{title} · {brief}"),
        };
        // The latest first: that is what the player has not read yet.
        Some(Page {
            title,
            brief,
            forgotten: (lost.forgotten)
                .map(|at| format!("Losses up to {} are too old to list", hour(at.minute))),
            parts: vec![
                (
                    "Fallen",
                    lost.fallen.iter().rev().map(|f| self.fell(f)).collect(),
                ),
                (
                    "Broken",
                    lost.broken.iter().rev().map(|b| self.broke(b)).collect(),
                ),
                (
                    "Stands still now",
                    lost.still.iter().map(|s| self.still(s)).collect(),
                ),
            ],
        })
    }

    fn fell(&self, f: &Fell) -> Row {
        let mut text = capital(f.kind.name());
        if let Some(home) = &f.home {
            text += &format!(" of {}", self.site_name(home));
        }
        text += &format!(" · fell {}", hour(f.at.minute));
        if let Some(site) = &f.work {
            text += &format!(" · {}", self.job_words(site, f.makes.as_deref()));
        }
        Row {
            name: f.name.clone(),
            text,
            color: BLOCKED,
            go: self.show_person(&f.person),
        }
    }

    fn broke(&self, b: &Broke) -> Row {
        let site = self.live.cache.loaded_site(&b.site);
        let called = |part: &String| site.map_or_else(|| part.clone(), |s| s.part_called(part));
        let parts = std::iter::once(&b.part).chain(&b.with).map(called);
        let parts = title(&shortened(parts.collect(), 2));
        let (now, color) = match (b.now, &b.order) {
            (Stands::Up, _) => ("stands again", MUTED),
            (Stands::Gone, _) => ("taken away since", MUTED),
            (Stands::Down, Some(_)) => ("repair ordered", Color32::WHITE),
            (Stands::Down, None) => ("no repair ordered", GOLD),
        };
        Row {
            name: self.site_name(&b.site),
            text: format!("{parts} · broke {} · {now}", hour(b.at.minute)),
            color,
            go: self.show_site(&b.site),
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
        let why = match s.why {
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
        ui.horizontal(|ui| {
            ui.strong(&page.title);
            go.extend(self.losses_choice(ui));
            if ui.button("Close").clicked() {
                go = vec![Control::ShowLosses { since: None }];
            }
        });
        let list = egui::ScrollArea::vertical().max_height(ui.available_height());
        list.show(ui, |ui| {
            for (part, rows) in &page.parts {
                if rows.is_empty() {
                    ui.colored_label(MUTED, format!("{part} · none"));
                    continue;
                }
                ui.colored_label(MUTED, *part);
                for row in rows.iter().take(ROWS) {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(&row.name).clicked() {
                            go.clone_from(&row.go);
                        }
                        ui.colored_label(row.color, &row.text);
                    });
                }
                if rows.len() > ROWS {
                    ui.colored_label(MUTED, format!("{} more", rows.len() - ROWS));
                }
            }
            if let Some(forgotten) = &page.forgotten {
                ui.colored_label(MUTED, forgotten);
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
