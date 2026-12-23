use super::{GOLD, Ui, egui};
use crate::traffic::{
    Traffic,
    custody::{Holder, Row, Stage},
};
use crate::viewer::hud::CUSTODY;

pub(super) fn heading(ui: &mut Ui, traffic: &Traffic) {
    let title = ui
        .add(
            egui::Label::new(egui::RichText::new(CUSTODY.label("Delivery requests")).color(GOLD))
                .sense(egui::Sense::click()),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(CUSTODY.label("Show active tickets and recent transfers"));
    let toggle = title.clicked()
        || (ui.is_enabled() && ui.ctx().current_pass_index() == 0 && ui.input(|i| CUSTODY.hit(i)));
    egui::Popup::from_response(&title)
        .id(ui.make_persistent_id("custody"))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .open_memory(toggle.then_some(egui::SetOpenCommand::Toggle))
        .at_position(egui::pos2(ui.max_rect().right(), title.rect.center().y))
        .align(egui::RectAlign::RIGHT)
        .gap(28.)
        .frame(egui::Frame::popup(ui.style()).fill(crate::viewer::INK))
        .width(844.)
        .show(|ui| {
            let trace = traffic.custody_trace(None, None).expect("supply trial");
            ui.heading(format!("Delivery custody · tick {}", trace.tick));
            ui.label("R = resident · Ticket = request / unit / attempt · Site [bin] · Previous and next holder");
            rows(ui, "Active tickets", &trace.active, false);
            ui.separator();
            if trace.truncated {
                ui.label(format!("History truncated · oldest retained #{}", trace.oldest));
            }
            rows(ui, "Recent events", &trace.events, true);
        });
}

fn holder_label(holder: &Holder) -> &'static str {
    match holder {
        Holder::Source => "source",
        Holder::Resident => "resident",
        Holder::Destination => "destination",
        Holder::Lost => "lost",
    }
}

#[test]
fn holder_labels_match_protocol_names() {
    for (holder, name) in [
        (Holder::Source, "source"),
        (Holder::Resident, "resident"),
        (Holder::Destination, "destination"),
        (Holder::Lost, "lost"),
    ] {
        assert_eq!(serde_json::to_value(&holder).unwrap(), name);
        assert_eq!(holder_label(&holder), name);
    }
}

fn rows(ui: &mut Ui, title: &str, rows: &[Row<'_>], follow_latest: bool) {
    ui.colored_label(GOLD, format!("{title} · {}", rows.len()));
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    // A popup starts with its previous size. Let a new event expand the
    // viewport immediately; shrink to the actual content for short lists.
    egui::ScrollArea::both()
        .id_salt(title)
        .min_scrolled_height(210.)
        .max_height(210.)
        .stick_to_bottom(follow_latest)
        .auto_shrink([false, true])
        .show_rows(ui, height, rows.len(), |ui, visible| {
            for row in &rows[visible] {
                let seq = row.sequence.map_or_else(|| "—".into(), |n| n.to_string());
                let e = row.event;
                let ticket = e.ticket;
                let stage = match e.stage {
                    Stage::Reserved => "reserved",
                    Stage::Released => "released",
                    Stage::Carried => "carried",
                    Stage::AtDestination => "at destination",
                    Stage::Delivered => "delivered",
                    Stage::Lost => "lost",
                    Stage::Returned => "returned",
                };
                let previous = holder_label(&row.previous);
                let next = holder_label(&row.next);
                let label = format!(
                    "#{seq} · t{} · R{} · {}/{}/{} · {} {} · {}[{}] → {}[{}] · {stage} · {previous} → {next}",
                    e.tick, e.resident, ticket.request, ticket.unit, ticket.attempt,
                    row.quantity, row.good, row.source, row.source_bin, row.destination,
                    row.destination_bin
                );
                let text = egui::RichText::new(label).monospace().color(egui::Color32::LIGHT_GRAY);
                ui.add(egui::Label::new(text).extend());
            }
        });
}
