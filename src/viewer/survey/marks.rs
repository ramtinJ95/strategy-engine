//! Marks on the cards and over people: a toggle for each mark, and a small
//! pennant in its colour on a pole over the head of whoever carries it.
use super::{INK, MUTED, Survey, Ui, controls::Control, egui};
use crate::{
    PersonId,
    marks::{Carrier, declared},
};
use egui::{Color32, Painter, Pos2, Stroke};
use std::{collections::BTreeMap, sync::Arc};

/// The colours of the marks on each person who carries any.
pub(super) type Flags = BTreeMap<PersonId, Vec<Color32>>;

fn color([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

impl Survey {
    /// Who carries which colours, as of the last change to any mark.
    pub(super) fn cached_flags(&self) -> Arc<Flags> {
        let marks = &self.live.cache.marks;
        let key = marks.revision();
        if let Some((cached, flags)) = &self.derived.borrow().flags
            && *cached == key
        {
            return Arc::clone(flags);
        }
        let mut flags = Flags::new();
        for mark in declared() {
            for id in marks.people_with(&mark.name) {
                let on = flags.entry(id.clone()).or_default();
                on.push(color(mark.look.color));
            }
        }
        let flags = Arc::new(flags);
        self.derived.borrow_mut().flags = Some((key, Arc::clone(&flags)));
        flags
    }

    /// A toggle for each mark that they can carry, lit when all of them do,
    /// and what a click on one orders.
    pub(super) fn mark_toggles(
        &self,
        ui: &mut Ui,
        people: &[PersonId],
        sites: &[String],
    ) -> Option<Control> {
        let marks = &self.live.cache.marks;
        let carrier = match people.is_empty() {
            true => Carrier::Site,
            false => Carrier::Person,
        };
        let mut clicked = None;
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(MUTED, "Marks");
            for mark in declared().iter().filter(|m| m.carries(carrier)) {
                let name = mark.name.as_str();
                let on = people
                    .iter()
                    .all(|id| marks.of_person(id).any(|m| m == name))
                    && sites.iter().all(|id| marks.of_site(id).any(|m| m == name));
                let text = egui::RichText::new(name).color(match on {
                    true => color(mark.look.color),
                    false => Color32::WHITE,
                });
                let hint = match on {
                    true => "Take this mark off · The rule in force reads it",
                    false => "Put this mark on · The rule in force reads it",
                };
                if ui
                    .add(egui::Button::new(text).selected(on))
                    .on_hover_text(hint)
                    .clicked()
                {
                    clicked = Some(Control::Mark {
                        mark: name.into(),
                        set: !on,
                        people: people.to_vec(),
                        sites: sites.to_vec(),
                    });
                }
            }
        });
        clicked
    }
}

/// One pole that rises from the head, so that it reads as carried by them,
/// with a pennant for each mark one under another above the diamond's room.
pub(super) fn paint(p: &Painter, head: Pos2, flags: &[Color32]) {
    let top = head - egui::vec2(0., 40. + 12. * (flags.len() as f32 - 1.));
    p.line_segment([head, top], Stroke::new(3.5, INK));
    p.line_segment([head, top], Stroke::new(1.5, Color32::WHITE));
    for (n, color) in flags.iter().enumerate() {
        let at = top + egui::vec2(0., 12. * n as f32);
        let cloth = [at, at + egui::vec2(14., 5.5), at + egui::vec2(0., 11.)];
        p.add(egui::Shape::convex_polygon(
            cloth.to_vec(),
            *color,
            Stroke::new(1.5, INK),
        ));
    }
}
