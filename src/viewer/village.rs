//! Village controls stage a recipe. Only an explicit replacement discards
//! the working plan; picking and varying a prop never rebakes the map.
use super::{Editor, MUTED, Navigation, Playback};
use crate::{Command, Landscape, Prop};
use eframe::egui::{self, Ui};

pub(super) fn recipe(
    ui: &mut Ui,
    editor: &mut Editor,
    playback: &mut Playback,
    nav: &mut Navigation,
) {
    let enabled = !editor.dragging();
    let Some(recipe) = &mut editor.recipe else {
        return;
    };
    let mut replace = false;
    let mut restore = false;
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal(|ui| {
            ui.label("Seed");
            ui.add(egui::DragValue::new(&mut recipe.seed));
            if ui.button("Next").clicked() {
                recipe.seed = recipe.seed.wrapping_add(1);
            }
        });
        ui.collapsing("Map settings", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut recipe.landscape, Landscape::Hillside, "Hillside");
                ui.selectable_value(&mut recipe.landscape, Landscape::Meadow, "Meadow");
                ui.selectable_value(&mut recipe.landscape, Landscape::Town, "Town");
                ui.selectable_value(&mut recipe.landscape, Landscape::Highlands, "Highlands");
                ui.selectable_value(&mut recipe.landscape, Landscape::Street, "Street");
            });
            if recipe.landscape == Landscape::Highlands {
                ui.spacing_mut().slider_width = 66.;
                ui.horizontal(|ui| {
                    for side in [96, 192, 384] {
                        ui.selectable_value(&mut recipe.side, side, format!("{side} m"));
                    }
                });
            } else {
                ui.spacing_mut().slider_width = 92.;
                recipe.side = crate::Relief::default_side();
            }
            let homes = match recipe.landscape {
                Landscape::Town => "Homes / ward",
                Landscape::Highlands => "Street plots",
                _ => "Homes",
            };
            let (trees, rocks) = recipe.landscape.scenery_limits();
            ui.add(
                egui::Slider::new(&mut recipe.homes, 0..=recipe.landscape.plot_limit()).text(homes),
            );
            ui.add(egui::Slider::new(&mut recipe.wings, 0..=4).text("Wings"));
            ui.add(egui::Slider::new(&mut recipe.trees, 0..=trees).text("Trees"));
            ui.add(egui::Slider::new(&mut recipe.rocks, 0..=rocks).text("Rocks"));
            if matches!(recipe.landscape, Landscape::Town | Landscape::Highlands) {
                ui.checkbox(&mut recipe.forest, "Forest");
            } else {
                recipe.forest = false;
            }
            if recipe.landscape == Landscape::Town {
                ui.add(
                    egui::Slider::new(&mut recipe.roadside, 0..=recipe.trees.min(64))
                        .text("Roadside"),
                );
            } else {
                recipe.roadside = 0;
            }
        });
        ui.horizontal(|ui| {
            replace = ui
                .button("Replace map")
                .on_hover_text("Discard edits and generate the recipe above")
                .clicked();
            restore = ui
                .button("Reset layout")
                .on_hover_text("Return to the file as opened")
                .clicked();
        });
    });
    if replace || restore {
        if restore {
            editor.reset();
        } else {
            let next = *recipe;
            editor.regenerate(next);
        }
        if editor.error.is_none() {
            playback.pause();
            playback.comparison = None;
            if let Some(field) = &editor.session.world.relief {
                nav.frame_terrain(field.plan.side);
            } else {
                nav.home();
            }
        }
    }
}

fn cart_road(ui: &mut Ui, editor: &mut Editor, playback: &mut Playback) {
    let world = &editor.session.world;
    if world.spans.contains_key("native") {
        return;
    }
    let Some(points) = &mut editor.road_draft else {
        if ui
            .add_enabled(
                !editor.dragging() && editor.wall.is_none(),
                egui::Button::new("Draw road"),
            )
            .on_hover_text("Cart road · 1.2 m wide · 10% maximum grade")
            .clicked()
        {
            playback.pause();
            editor.error = None;
            editor.road_draft = Some(Vec::new());
        }
        return;
    };
    ui.label(format!("Click terrain · {}/32 · 10% max", points.len()));
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut editor.road_deck, None, "No deck");
        for kit in crate::terrain::crossing_kits() {
            ui.selectable_value(&mut editor.road_deck, Some(kit), format!("Deck: {kit}"))
                .on_hover_text("Carry the road over water on this crossing kit");
        }
    });
    let mut build = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        build = ui
            .add_enabled(points.len() >= 2, egui::Button::new("Build road"))
            .clicked();
        if ui.button("Undo").clicked() {
            points.pop();
            editor.error = None;
        }
        cancel = ui.button("Cancel").clicked();
    });
    if build {
        let id = (1..)
            .map(|i| format!("cart{i}"))
            .find(|id| {
                !world.roads.contains_key(id)
                    && !world.sites.contains_key(id)
                    && !world.spans.contains_key(id)
            })
            .unwrap();
        let points = points.clone();
        editor.edit(Command::Road {
            id,
            level: Some("native".into()),
            points,
            earthwork: None,
            deck: editor
                .road_deck
                .map(|kit| crate::DeckPlan { kit: kit.into() }),
        });
        if editor.error.is_none() {
            playback.pause();
            playback.comparison = None;
            editor.road_draft = None;
        }
    } else if cancel {
        editor.road_draft = None;
        editor.error = None;
    }
}

pub(super) fn relief(
    ui: &mut Ui,
    editor: &mut Editor,
    playback: &mut Playback,
    nav: &mut Navigation,
) {
    let Some(mut plan) = editor.session.world.relief.as_ref().map(|f| f.plan) else {
        return;
    };
    ui.add_enabled_ui(!editor.dragging(), |ui| {
        if editor.valley.is_none() {
            ui.colored_label(super::GOLD, format!("Relief · seed {}", plan.seed));
        }
        cart_road(ui, editor, playback);
        if editor.valley.is_some() {
            return;
        }
        ui.horizontal(|ui| {
            if ui.button("Frame terrain").clicked() {
                nav.frame_terrain(plan.side);
            }
            if ui
                .button("Reroll ridges")
                .on_hover_text(
                    "New land under the same sites and roads; generated trees and rocks replant",
                )
                .clicked()
            {
                plan.seed = plan.seed.wrapping_add(1);
            }
        });
        ui.spacing_mut().slider_width = 66.;
        ui.add(
            egui::Slider::new(&mut plan.peak, 1.0..=16.)
                .text("Peak (m)")
                // Rounding an authored peak on first paint clears the delivery.
                .clamping(egui::SliderClamping::Edits)
                .step_by(0.5),
        );
        ui.add(egui::Slider::new(&mut plan.half_pass, 4..=18).text("Half-pass (m)"));
    });
    if editor.session.world.relief.as_ref().unwrap().plan != plan {
        editor.edit(Command::Relief { plan });
        if editor.error.is_none() {
            playback.pause();
            playback.comparison = None;
        }
    }
}

pub(super) fn variation(ui: &mut Ui, editor: &mut Editor) {
    let Some((id, site)) = editor.selection() else {
        return;
    };
    if site.defence() || site.open_roof() || (site.prop.is_none() && site.door.is_none()) {
        return;
    }
    let id = id.to_owned();
    let mut command = None;
    ui.add_enabled_ui(!editor.dragging(), |ui| {
        if let Some(mut prop) = site.prop {
            ui.horizontal(|ui| {
                for choice in [Prop::Oak, Prop::Fir, Prop::Boulder] {
                    if ui
                        .selectable_value(&mut prop, choice, format!("{choice:?}"))
                        .changed()
                    {
                        let mut updated = site.clone();
                        updated.prop = Some(choice);
                        if choice == Prop::Boulder {
                            updated.high_crown = false;
                        }
                        command = Some(Command::Site {
                            id: id.clone(),
                            site: updated,
                        });
                    }
                }
            });
        }
        ui.horizontal(|ui| {
            let seed = site.asset_seed.unwrap_or_default();
            if ui
                .button("Vary asset")
                .on_hover_text(
                    "Keep the plot and connections. Reroll wall and roof heights; kit buildings also reroll bays, roof form and finishes.",
                )
                .clicked()
            {
                command = Some(Command::Vary {
                    id,
                    seed: seed.wrapping_add(1),
                });
            }
            if site.asset_seed.is_some() {
                ui.colored_label(MUTED, seed.to_string());
            }
        });
    });
    if let Some(command) = command {
        editor.edit(command);
    }
}
