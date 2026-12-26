use super::{GOLD, Ui, egui};
use crate::regions::Ordered;
use crate::traffic::{
    Traffic,
    custody::{Holder, Row, Stage},
    needs::MissRow,
};
use crate::viewer::hud::CUSTODY;

/// What the player calls buildings and people, by id. None on a map from a
/// file, where nothing has a name of its own and the id is what they read.
#[derive(Default)]
pub(in crate::viewer) struct Names(pub Option<std::collections::BTreeMap<String, String>>);

impl Names {
    pub fn of<'a>(&'a self, id: &'a str) -> &'a str {
        let Some(names) = &self.0 else {
            return id;
        };
        // An old order can name a building that was vacated since.
        names
            .get(id)
            .map_or("a building that is gone", String::as_str)
    }
}

pub(super) fn heading(ui: &mut Ui, traffic: &Traffic, orders: &[Ordered<'_>], names: &Names) {
    let title = ui
        .add(
            egui::Label::new(egui::RichText::new(CUSTODY.label("Delivery requests")).color(GOLD))
                .sense(egui::Sense::click()),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(CUSTODY.label("Show active tickets and recent transfers"));
    let toggle = title.clicked()
        || (ui.is_enabled() && ui.ctx().current_pass_index() == 0 && ui.input(|i| CUSTODY.hit(i)));
    let screen = ui.ctx().content_rect();
    let width = 844_f32.min(screen.width() - 32.);
    egui::Popup::from_response(&title)
        .id(ui.make_persistent_id("custody"))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .open_memory(toggle.then_some(egui::SetOpenCommand::Toggle))
        .at_position(egui::pos2(ui.max_rect().right(), title.rect.center().y))
        .align(egui::RectAlign::RIGHT)
        .gap(28.)
        .frame(egui::Frame::popup(ui.style()).fill(crate::viewer::INK))
        .width(width)
        .show(|ui| {
            ui.set_width(width);
            let trace = traffic.custody_trace(None, None).expect("supply trial");
            // Share the screen budget between the lists, including when all
            // four have a long history. Short lists still shrink to fit.
            let lists = 2 + usize::from(!trace.unmet.is_empty()) + usize::from(!orders.is_empty());
            let height = ((screen.height() - 180.) / lists as f32).min(210.);
            ui.heading(format!("Delivery custody · tick {}", trace.tick));
            ui.label("Who carries · Ticket = request / unit / attempt · Site [bin] · Previous and next holder");
            rows(ui, "Active tickets", &trace.active, false, height, names);
            ui.separator();
            if trace.truncated {
                ui.label(format!("History truncated · oldest retained #{}", trace.oldest));
            }
            rows(ui, "Recent events", &trace.events, true, height, names);
            if !trace.unmet.is_empty() {
                ui.separator();
                unmet(ui, &trace.unmet, trace.unmet_dropped, height, names);
            }
            if !orders.is_empty() {
                ui.separator();
                ui.colored_label(GOLD, format!("Orders · {}", orders.len()));
                let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
                egui::ScrollArea::both()
                    .id_salt("orders")
                    .max_height(height.min(6. * row_height))
                    .stick_to_bottom(true)
                    .auto_shrink([false, true])
                    .show_rows(ui, row_height, orders.len(), |ui, visible| {
                        for order in &orders[visible] {
                            line(ui, order_label(order, names));
                        }
                    });
            }
        });
}

/// Each lack with the order that should have brought it, by its place in a
/// ticket, and what the goods waited for.
fn unmet(ui: &mut Ui, rows: &[MissRow<'_>], dropped: u64, height: f32, names: &Names) {
    ui.colored_label(GOLD, format!("Unmet needs · {}", rows.len()));
    if dropped != 0 {
        ui.label(format!("{dropped} older ones are not shown"));
    }
    egui::ScrollArea::vertical()
        .id_salt("unmet")
        .max_height(height)
        .stick_to_bottom(true)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            // Miss history is bounded to 256 entries. Unlike the large ticket
            // lists, these rows have variable height: never virtualize them as
            // single lines, which would overlap their wrapped explanations.
            for m in rows {
                let order = match (m.order, m.stopped) {
                    (None, _) => "no request".into(),
                    (Some(order), Some(at)) if at != order => {
                        format!("request {order}, stopped at request {at}")
                    }
                    (Some(order), None) if m.site == m.cause_site => {
                        format!("request {order} is filled")
                    }
                    (Some(order), _) => format!("request {order}"),
                };
                let why = crate::viewer::format::cause(m, false, |id| names.of(id).to_owned());
                let person = m.person.map(ToString::to_string);
                let who = match (person.as_deref(), m.site) {
                    (Some(who), Some(site)) => format!("{} at {}", names.of(who), names.of(site)),
                    (who, site) => names.of(who.or(site).unwrap_or_default()).to_owned(),
                };
                let text = egui::RichText::new(format!(
                    "t{} · {who} lacked {} {}\n{order} · {why}",
                    m.tick, m.units, m.good
                ))
                .monospace()
                .color(egui::Color32::LIGHT_GRAY);
                ui.add(egui::Label::new(text).wrap());
            }
        });
}

fn line(ui: &mut Ui, label: String) {
    let text = (egui::RichText::new(label).monospace()).color(egui::Color32::LIGHT_GRAY);
    ui.add(egui::Label::new(text).extend());
}

#[test]
fn unmet_explanations_wrap_and_latest_record_fits() {
    use crate::traffic::needs::Cause;

    let person = "plot4.2".parse().unwrap();
    let names = Names(Some(
        [
            ("plot4.2".into(), "Quentin".into()),
            ("plot4".into(), "House 1".into()),
            ("plot2".into(), "Watermill".into()),
        ]
        .into(),
    ));
    let rows: Vec<_> = (0..256)
        .map(|tick| MissRow {
            tick,
            person: Some(&person),
            site: Some("plot4"),
            good: "bread",
            units: 1,
            order: Some(3),
            stopped: Some(1),
            cause: Cause::NoWorker,
            cause_good: "flour",
            cause_site: Some("plot2"),
            shut_by: None,
        })
        .collect();
    for width in [844., 758.] {
        let ctx = egui::Context::default();
        let draw = || {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width + 16., 300.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(width);
                    unmet(ui, &rows, 0, 100., &names);
                },
            );
            out.textures_delta.clear(); // No renderer in this layout check.
            out
        };
        // The second layout has the content height, so following the bottom
        // must show the whole last record, not just its first line.
        draw();
        let out = draw();
        let text: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with('t') => Some((s.clip_rect, t)),
                _ => None,
            })
            .collect();
        let (clip, last) = text.last().unwrap();
        let rect = last.galley.rect.translate(last.pos.to_vec2());
        assert!(
            clip.expand(1.).contains_rect(rect),
            "{width}: {rect:?} in {clip:?}"
        );
        assert!(last.galley.rows.len() > 1);
        assert!(text.windows(2).all(|pair| {
            let a = pair[0].1;
            let b = pair[1].1;
            a.pos.y + a.galley.size().y <= b.pos.y
        }));
    }
}

/// An order as the command it is, who gave it and on what.
fn order_label(ordered: &Ordered<'_>, names: &Names) -> String {
    let by = match ordered.by {
        None => "player".into(),
        Some(by) => {
            let voice: String = by.voice.iter().map(|kind| format!(" for {kind}")).collect();
            format!("{}{voice} on {}", by.script, facts(&by.on, names))
        }
    };
    format!("t{} · {} ← {by}", ordered.tick, facts(ordered.order, names))
}

/// A command or a piece of news in words: its name, then what it holds, of a
/// list only how much. Its tick is told already, and says when.
pub(in crate::viewer) fn facts(of: &impl serde::Serialize, names: &Names) -> String {
    fn words(value: &serde_json::Value, names: &Names, out: &mut Vec<String>) {
        let serde_json::Value::Object(fields) = value else {
            return;
        };
        if let Some(op) = fields.get("op").and_then(|op| op.as_str()) {
            out.push(op.replace('_', " "));
        }
        for (name, value) in fields {
            let name = name.replace('_', " ");
            match value {
                _ if name == "op" || (matches!(&*name, "tick" | "time") && value.is_number()) => {}
                serde_json::Value::Object(_) => {
                    out.push(name);
                    words(value, names, out);
                }
                serde_json::Value::Array(list) if list.iter().all(|one| one.is_object()) => {
                    out.push(format!("{name} {}", list.len()));
                }
                serde_json::Value::Array(ids) if name == "people" => {
                    let ids = ids.iter().filter_map(|id| id.as_str());
                    let ids: Vec<_> = ids.map(|id| names.of(id)).collect();
                    out.push(format!("{name} {}", ids.join(", ")));
                }
                serde_json::Value::String(id)
                    if matches!(&*name, "site" | "resident" | "person" | "by") =>
                {
                    out.push(format!("{name} {}", names.of(id)));
                }
                serde_json::Value::String(text) => out.push(format!("{name} {text}")),
                value => out.push(format!("{name} {value}")),
            }
        }
    }
    let mut out = Vec::new();
    words(
        &serde_json::to_value(of).unwrap_or_default(),
        names,
        &mut out,
    );
    out.join(" · ")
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

fn rows(
    ui: &mut Ui,
    title: &str,
    rows: &[Row<'_>],
    follow_latest: bool,
    max_height: f32,
    names: &Names,
) {
    ui.colored_label(GOLD, format!("{title} · {}", rows.len()));
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    // A popup starts with its previous size. Let a new event expand the
    // viewport immediately; shrink to the actual content for short lists.
    egui::ScrollArea::both()
        .id_salt(title)
        .min_scrolled_height(max_height)
        .max_height(max_height)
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
                let who = row.person.map_or_else(
                    || format!("R{}", e.resident),
                    |id| names.of(&id.to_string()).to_owned(),
                );
                let label = format!(
                    "#{seq} · t{} · {who} · {}/{}/{} · {} {} · {}[{}] → {}[{}] · {stage} · {previous} → {next}",
                    e.tick, ticket.request, ticket.unit, ticket.attempt,
                    row.quantity, row.good, names.of(row.source), row.source_bin,
                    names.of(row.destination), row.destination_bin
                );
                line(ui, label);
            }
        });
}
