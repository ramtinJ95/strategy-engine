use super::*;
use egui::{Context, Event, Modifiers, Pos2, RawInput};

// Simulate a 2x display with an inspector to the left of the scene.
// Exercise egui's response + coordinate mapping, not just Editor methods.
#[derive(Default)]
struct Input {
    ctx: Context,
    nav: Navigation,
}

impl Input {
    fn send(&mut self, editor: &mut Editor, event: Event) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::pos2(200., 0.),
                egui::vec2(480., 300.),
            )),
            events: vec![event],
            focused: true,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            let (rect, response) =
                ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
            self.nav.resize(viewport_size(rect, 2., 2048));
            super::controls::keys(ui, editor);
            interact(&response, editor, &mut self.nav);
        });
        output.textures_delta.clear(); // No painter in the input harness.
    }

    fn pos(&self, x: f32, z: f32) -> Pos2 {
        let p = self.nav.camera().project(Vec3::new(x, 0., z));
        egui::pos2(200. + p.x / 2., p.y / 2.)
    }

    fn press(&mut self, editor: &mut Editor, pos: Pos2) {
        self.send(editor, Event::PointerMoved(pos));
        self.send(editor, button(pos, true));
        assert!(editor.dragging());
    }
}

pub(super) fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}
pub(super) fn key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn egui_walk_clock_respects_pause_focus_step_and_terminal_state() {
    let ctx = Context::default();
    let mut playback = Playback::default();
    let mut editor = Editor::load(include_str!("../../scenes/walk.jsonl")).unwrap();
    editor.dirty = false;
    let mut frame = |time, focused, event: Option<Key>| {
        let input = RawInput {
            time: Some(time),
            focused,
            events: event
                .into_iter()
                .flat_map(|key| {
                    [true, false].map(|pressed| Event::Key {
                        key,
                        pressed,
                        physical_key: None,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    })
                })
                .collect(),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let mut recording = Recorder::default();
            playback.begin_frame(ui, &mut editor, &mut recording);
            playback.controls(ui, &mut editor, &Probe::default(), &mut recording);
        });
        out.textures_delta.clear();
        assert!(!editor.dirty, "a tick should not rebuild the scene");
        editor.session.motion().unwrap().tick
    };
    assert_eq!(frame(0., true, None), 180);
    assert_eq!(frame(1., true, Some(Key::P)), 180);
    assert_eq!(frame(1.01, true, None), 180);
    assert_eq!(frame(1.02, true, None), 181);
    assert_eq!(frame(1.125, true, None), 187);
    assert_eq!(frame(1.25, true, Some(Key::P)), 195);
    assert_eq!(frame(2., true, None), 195);
    assert_eq!(frame(3., true, Some(Key::N)), 196);
    assert_eq!(frame(4., true, Some(Key::P)), 196);
    assert_eq!(frame(4.125, false, Some(Key::N)), 196);
    assert_eq!(frame(5., true, None), 196);
    assert_eq!(frame(6., true, Some(Key::P)), 196);
    assert_eq!(frame(60., true, None), 196);
    assert_eq!(frame(61., true, Some(Key::P)), 196);
    for i in 1..=15 {
        assert_eq!(
            frame(61. + i as f64 * 0.25, true, None),
            (196 + i * 15).min(415)
        );
    }
    assert_eq!(frame(65., true, Some(Key::N)), 415);
    assert!(matches!(
        editor.session.motion().unwrap().status,
        crate::MotionStatus::Arrived
    ));
}

#[test]
fn walk_buttons_start_a_trial_then_clear_it_without_a_layout_edit() {
    let ctx = Context::default();
    let mut editor = Editor::map(include_str!("../../scenes/courtyard.json")).unwrap();
    editor.dirty = false;
    let mut playback = Playback::default();
    let mut probe = Probe::default();
    let mut frame = |events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(208., 380.))),
            events,
            focused: true,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let mut recording = Recorder::default();
            playback.begin_frame(ui, &mut editor, &mut recording);
            playback.controls(ui, &mut editor, &probe, &mut recording);
        });
        out.textures_delta.clear();
        probe.refresh(&editor);
        assert!(!editor.dirty);
        let labels = out
            .shapes
            .into_iter()
            .filter_map(|s| {
                if let egui::Shape::Text(t) = s.shape {
                    Some((t.galley.text().to_string(), t.pos + t.galley.size() * 0.5))
                } else {
                    None
                }
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        (labels, editor.session.motion().map(|m| m.tick))
    };
    let (labels, tick) = frame(vec![]);
    assert_eq!(tick, None);
    assert!(!labels.contains_key("To store"));
    let mut click = |p| {
        frame(vec![Event::PointerMoved(p), button(p, true)]);
        frame(vec![button(p, false)])
    };
    let (labels, tick) = click(labels["Door"]);
    assert_eq!(tick, Some(0));
    let (labels, tick) = click(labels["+1 N"]);
    assert_eq!(tick, Some(1));
    let (labels, tick) = click(labels["Clear"]);
    assert_eq!(tick, None);
    let (_, tick) = click(labels["To mill"]);
    assert_eq!(tick, Some(0));
    let points = &editor.session.motion().unwrap().points;
    assert_eq!(points[0].x, -9.5);
    assert_eq!(points.last().unwrap().x, 9.5);
}

#[test]
fn road_closure_reset_restores_the_overlay_with_the_original_trial() {
    let scene = include_str!("../../scenes/diversion.jsonl").replacen(
        '\n',
        "\n{\"op\":\"road_closure\",\"id\":\"bridge\",\"action\":\"close\"}\n",
        1,
    );
    let mut editor = Editor::load(&scene).unwrap();
    editor.edit(crate::Command::Reset {});
    assert!(editor.session.closed_road.is_none());
    editor.reset();
    assert_eq!(editor.session.closed_road.as_deref(), Some("bridge"));
    assert_eq!(editor.session.traffic().unwrap().tick, 160);
}

#[test]
fn daylight_reset_restores_the_saved_minute_and_trial() {
    let source = concat!(
        include_str!("../../scenes/walk.jsonl"),
        r#"{"op":"set_time","minute":613}"#
    );
    let mut editor = Editor::load(source).unwrap();
    let saved = serde_json::to_string(&editor.session.world).unwrap();
    assert_eq!(
        Editor::map(&saved)
            .unwrap()
            .session
            .world
            .environment
            .minute(),
        613
    );
    editor.edit(crate::Command::SetTime {
        minute: crate::Environment::NOON,
    });
    assert_eq!(editor.session.world.environment.minute(), 720);
    editor.reset();
    assert_eq!(editor.session.world.environment.minute(), 613);
    assert_eq!(editor.session.motion().unwrap().tick, 180);
}

#[test]
fn replay_keeps_the_trial_on_cancel_and_restores_it_on_reset() {
    let mut editor = Editor::load(include_str!("../../scenes/walk.jsonl")).unwrap();
    let mut input = Input::default();
    let tick = |e: &Editor| e.session.motion().map(|m| m.tick);
    assert_eq!(tick(&editor), Some(180));
    input.press(&mut editor, input.pos(-6., 2.));
    input.send(&mut editor, Event::PointerMoved(input.pos(0., 2.)));
    assert_eq!(tick(&editor), None);
    input.send(&mut editor, key(Key::Escape));
    assert_eq!(tick(&editor), Some(180));
    editor.rotate();
    // The fountain is square; rotating it is a no-op.
    assert_eq!(tick(&editor), Some(180));
    editor.selected = Some("mill".into());
    editor.rotate();
    assert_eq!(tick(&editor), None);
    editor.reset();
    assert_eq!(tick(&editor), Some(180));
}

#[test]
fn selection_rejection_and_rollback_keep_the_live_crew_allocation() {
    let source = concat!(
        include_str!("../../scenes/terrace.jsonl"),
        r#"{"op":"traffic","flows":[{"from":"bakery","to":"mill","count":8192,"interval_ticks":24}]}"#,
        "\n",
        r#"{"op":"step_census","ticks":12}"#
    );
    let mut editor = Editor::load(source).unwrap();
    let agents = |e: &Editor| e.session.traffic().unwrap().agents.as_ptr();
    let original = agents(&editor);
    let mut input = Input::default();
    editor.dirty = false;
    for case in 0..5 {
        let start = input.pos(-6., 2.);
        let invalid = input.pos(0., 8.);
        let valid = input.pos(0., 2.);
        input.press(&mut editor, start);
        assert_eq!(agents(&editor), original);
        if case < 2 {
            input.send(
                &mut editor,
                button(if case == 0 { start } else { invalid }, false),
            );
            assert!(!editor.dirty);
            assert_eq!(editor.error.is_some(), case == 1);
        } else {
            input.send(&mut editor, Event::PointerMoved(valid));
            assert!(editor.session.traffic().is_none());
            input.send(
                &mut editor,
                match case {
                    2 => key(Key::Escape),
                    3 => button(invalid, false),
                    _ => button(valid, false),
                },
            );
        }
        if case == 4 {
            assert!(editor.session.traffic().is_none());
        } else {
            assert_eq!(agents(&editor), original);
            assert_eq!(editor.session.traffic().unwrap().tick, 12);
        }
    }
}

#[test]
fn releasing_an_occupied_mill_restores_the_original_crew() {
    // Preview temporarily owns the trial. A release must check the same
    // occupied destination rule as a direct Site command, not drop it.
    for lines in [3, 5] {
        let scene = include_str!("../../scenes/diversion.jsonl")
            .lines()
            .take(1)
            .chain(
                include_str!("../../tests/traces/live-closure.jsonl")
                    .lines()
                    .take(lines),
            )
            .collect::<Vec<_>>()
            .join("\n");
        let mut editor = Editor::load(&scene).unwrap();
        let fingerprint = |e: &mut Editor| {
            serde_json::to_value(e.session.execute(crate::Command::Fingerprint {}).unwrap())
                .unwrap()
        };
        let before = fingerprint(&mut editor);
        let agents = editor.session.traffic().unwrap().agents.as_ptr();
        let original = editor.session.world.sites["mill"].center;
        let mut input = Input::default();
        input.press(&mut editor, input.pos(14., 0.));
        assert_eq!(editor.selected.as_deref(), Some("mill"));
        let end = input.pos(16., 0.);
        input.send(&mut editor, Event::PointerMoved(end));
        assert_ne!(editor.session.world.sites["mill"].center, original);
        assert!(editor.session.traffic().is_none());
        input.send(&mut editor, button(end, false));
        assert_eq!(
            editor.error.as_deref(),
            Some("cannot move destination mill until crews are home")
        );
        assert_eq!(editor.session.world.sites["mill"].center, original);
        assert_eq!(editor.session.traffic().unwrap().agents.as_ptr(), agents);
        assert_eq!(fingerprint(&mut editor), before);
    }
}

#[test]
fn dragging_the_fountain_reconnects_the_bakery_before_release() {
    let mut editor = Editor::terrace();
    let mut input = Input::default();
    let length = |editor: &Editor| {
        editor.session.world.snapshot().paths["bakery"]
            .as_ref()
            .unwrap()
            .len()
    };
    assert_eq!(length(&editor), 5);
    input.press(&mut editor, input.pos(-6., 2.));
    let end = input.pos(0., 2.);
    input.send(&mut editor, Event::PointerMoved(end));
    assert_eq!(length(&editor), 3);
    input.send(&mut editor, button(end, false));
    assert!(!editor.dragging());
    assert_eq!(length(&editor), 3);
    assert!(
        editor.session.world.sites["fountain"]
            .center
            .as_vec2()
            .distance(Vec2::new(0., 2.))
            < 0.001
    );
}

#[test]
fn escape_invalid_release_and_leaving_the_view_restore_the_original_layout() {
    for case in 0..3 {
        let mut editor = Editor::terrace();
        let mut input = Input::default();
        let snapshot =
            |editor: &Editor| serde_json::to_value(editor.session.world.snapshot()).unwrap();
        let before = snapshot(&editor);
        input.press(&mut editor, input.pos(-6., 2.));
        input.send(&mut editor, Event::PointerMoved(input.pos(0., 2.)));
        assert_ne!(before, snapshot(&editor));
        let end = match case {
            0 => key(Key::Escape),
            1 => button(input.pos(0., 8.), false),
            _ => button(egui::pos2(50., 100.), false),
        };
        input.send(&mut editor, end);
        assert_eq!(before, snapshot(&editor));
        assert!(!editor.dragging());
        assert_eq!(editor.error.is_some(), case == 1);
    }
}

#[test]
fn cancelling_a_stair_drag_restores_the_route_and_live_midflight_trial() {
    let mut editor = Editor::map(include_str!("../../scenes/hillside.json")).unwrap();
    editor
        .session
        .execute(crate::Command::Travel {
            route: crate::Route::Between {
                from: "bakery".into(),
                to: "mill".into(),
            },
            speed: 2.,
            width: 0.6,
            height: 1.8,
        })
        .unwrap();
    editor
        .session
        .execute(crate::Command::Step { ticks: 620 })
        .unwrap();
    let state = |editor: &Editor| {
        serde_json::json!([editor.session.world.snapshot(), editor.session.motion()])
    };
    let before = state(&editor);
    let mut input = Input::default();
    let pos = |x| {
        let p = input.nav.camera().project(Vec3::new(x, 1.44, 1.25));
        egui::pos2(200. + p.x / 2., p.y / 2.)
    };
    let (start, end) = (pos(2.), pos(9.));
    input.press(&mut editor, start);
    input.send(&mut editor, Event::PointerMoved(end));
    assert!((editor.session.world.terrace.unwrap().stair_x - 9.).abs() < 0.001);
    assert!(editor.session.motion().is_none());
    input.send(&mut editor, key(Key::Escape));
    assert_eq!(state(&editor), before);
    assert!(!editor.dragging());
}

#[test]
fn drag_onto_the_upper_level_uses_the_shelf_not_the_plane_beneath_it() {
    let mut editor = Editor::map(include_str!("../../scenes/hillside.json")).unwrap();
    let mut input = Input::default();
    input.press(&mut editor, input.pos(-4., 7.));
    assert_eq!(editor.selected.as_deref(), Some("fountain"));
    let p = input.nav.camera().project(Vec3::new(1., 2.88, -9.));
    let end = egui::pos2(200. + p.x / 2., p.y / 2.);
    input.send(&mut editor, Event::PointerMoved(end));
    input.send(&mut editor, button(end, false));
    assert!(editor.error.is_none(), "{:?}", editor.error);
    let at = editor.session.world.sites["fountain"].center;
    assert!(at.as_vec2().distance(Vec2::new(1., -9.)) < 0.001);
    assert_eq!(editor.session.world.surface(at).0, 2.88);
}

#[test]
fn keyboard_rotation_updates_footprint_and_the_actual_route_start() {
    let mut editor = Editor::terrace();
    let mut input = Input::default();
    let site = input.pos(-6., -6.);
    input.press(&mut editor, site);
    input.send(&mut editor, button(site, false));
    assert_eq!(editor.selected.as_deref(), Some("bakery"));
    input.send(&mut editor, key(Key::R));
    assert_eq!(
        editor.session.world.sites["bakery"].size.to_array(),
        [5., 7.]
    );
    let snapshot = editor.session.world.snapshot();
    assert_eq!(
        snapshot.paths["bakery"].as_ref().unwrap()[0].to_array(),
        [-8.5, -6.]
    );
    // Holding R must not spin the building using the OS key-repeat events.
    input.send(&mut editor, key(Key::R));
    assert_eq!(
        editor.session.world.sites["bakery"].size.to_array(),
        [5., 7.]
    );
}

#[test]
fn replay_skips_candidate_routes_even_with_invalid_arguments() {
    let delivery = include_str!("../../scenes/diversion.jsonl");
    let source = format!(
        r#"{delivery}{}{{"op":"candidate_route","edit":{{"op":"reset"}}}}
{{"op":"candidate_route","edit":{{"op":"remove","id":"bridge"}},"from":"bakery","to":"mill","speed":0,"width":0.8,"height":1.8}}
{{"op":"step","ticks":1}}"#,
        include_str!("../../tests/traces/candidate-route.jsonl")
    );
    let editor = Editor::load(&source).unwrap();
    assert_eq!(editor.session.traffic().unwrap().tick, 161);
    assert!(editor.session.world.roads.contains_key("bridge"));
    // A bad edit outside the preview is still a scene error.
    assert!(Editor::load(&format!("{source}\n{{\"op\":\"site\"}}")).is_err());
}

#[test]
fn replay_skips_candidate_impact_even_before_traffic_or_with_a_bad_edit() {
    let scene = format!(
        r#"{{"op":"candidate_impact","edit":{{"op":"remove","id":"bridge"}}}}
{{"op":"candidate_impact","edit":{{"op":"reset"}}}}
{}{}"#,
        include_str!("../../scenes/diversion.jsonl"),
        include_str!("../../tests/traces/candidate-impact.jsonl")
    );
    let editor = Editor::load(&scene).unwrap();
    assert_eq!(editor.session.traffic().unwrap().tick, 270);
    assert!(editor.session.world.roads.contains_key("bridge"));
}

#[test]
fn replay_skips_custody_trace_even_with_invalid_limit() {
    let scene = include_str!("../../scenes/production.jsonl").trim_end();
    let step = r#"{"op":"step","ticks":30}"#;
    let clean = Editor::load(&format!("{scene}\n{step}")).unwrap();
    // Executing the first read would require a trial; the last would reject
    // the whole replay even though it is a well-formed read-only command.
    let read = r#"{"op":"custody_trace"}"#;
    let invalid = r#"{"op":"custody_trace","limit":0}"#;
    let replay = Editor::load(&format!("{read}\n{scene}\n{read}\n{invalid}\n{step}")).unwrap();
    let fingerprint = |e: &Editor| e.session.traffic().unwrap().fingerprint(&e.session.world);
    assert_eq!(fingerprint(&replay), fingerprint(&clean));
}

#[test]
fn replay_skips_distance_queries_but_keeps_tracking() {
    // Both queries would fail before traffic starts. Tracking, unlike a
    // query, changes the trial and must survive loading and reset.
    let scene = format!(
        r#"{{"op":"lane_distance"}}
{{"op":"surface_distance"}}
{}{{"op":"track_distance"}}
{{"op":"step","ticks":30}}"#,
        include_str!("../../scenes/ridge.jsonl")
    );
    let mut editor = Editor::load(&scene).unwrap();
    for _ in 0..2 {
        let crate::Reply::SurfaceDistance(d) = editor
            .session
            .execute(crate::Command::SurfaceDistance {})
            .unwrap()
        else {
            unreachable!()
        };
        assert_eq!((d.tick, d.total_um), (30, 2_000_000));
        editor
            .session
            .execute(crate::Command::Step { ticks: 1 })
            .unwrap();
        editor.reset();
    }
}

#[test]
fn replay_reports_rejected_edits_and_resets_to_the_loaded_world() {
    let scene = r#"{"op":"site","id":"shed","size":[4,2],"door":"north","center":[2,1]}
{"op":"inspect"}
{"op":"capture"}"#;
    let mut editor = Editor::load(scene).unwrap();
    assert!(editor.session.renderer.is_none());
    editor.selected = Some("shed".into());
    editor.rotate();
    assert_eq!(editor.session.world.sites["shed"].size.x, 2.);
    editor.reset();
    assert_eq!(editor.session.world.sites["shed"].size.x, 4.);
    let invalid = format!("{scene}\n{}", r#"{"op":"remove","id":"absent"}"#);
    assert!(matches!(Editor::load(&invalid),Err(e) if e=="scene line 4: unknown id"));
}

#[test]
fn wasd_orbit_and_pinch_change_view_not_layout() {
    let mut editor = Editor::terrace();
    let mut input = Input::default();
    let before = serde_json::to_value(editor.session.world.snapshot()).unwrap();
    let original = input.nav.camera();
    input.send(&mut editor, Event::PointerMoved(input.pos(0., 0.)));
    input.send(&mut editor, Event::Zoom(1.25));
    assert!(input.nav.camera().span < original.span);
    input.send(&mut editor, key(Key::W));
    input.send(&mut editor, key(Key::E));
    assert_ne!(input.nav.camera().target, original.target);
    assert!(input.nav.camera().yaw > original.yaw);
    assert_eq!(
        before,
        serde_json::to_value(editor.session.world.snapshot()).unwrap()
    );
}

#[test]
fn lifting_a_roof_is_not_a_layout_edit_or_a_geometry_upload() {
    let mut editor = Editor::map(include_str!("../../scenes/workshop.json")).unwrap();
    let mut input = Input::default();
    let before = serde_json::to_value(editor.session.world.snapshot()).unwrap();
    editor.dirty = false;
    input.send(&mut editor, key(Key::L));
    assert_eq!(editor.cutaway.as_deref(), Some("hall"));
    input.send(&mut editor, key(Key::L)); // key repeat
    assert_eq!(editor.cutaway.as_deref(), Some("hall"));
    assert!(!editor.dirty);
    assert_eq!(
        serde_json::to_value(editor.session.world.snapshot()).unwrap(),
        before
    );
    input.nav.frame_room([0., 0.], 0., 9.);
    input.send(&mut editor, Event::PointerMoved(input.pos(0., 0.)));
    assert_eq!(input.nav.camera().tilt, Some(74.));
    input.send(&mut editor, key(Key::Home));
    assert!(input.nav.camera().tilt.unwrap() < 74.);
    editor.rotate();
    assert_eq!(editor.selection().unwrap().1.door_angle, Some(90.));
    editor.reset();
    assert!(editor.cutaway.is_none());
    assert_eq!(
        serde_json::to_value(editor.session.world.snapshot()).unwrap(),
        before
    );
}

#[test]
fn inspector_trial_cannot_reuse_a_span_id() {
    let editor = Editor::load(include_str!("../../scenes/ridge.jsonl")).unwrap();
    let world = &editor.session.world;
    let mut street = Editor::load(include_str!("../../scenes/street.jsonl")).unwrap();
    street.selected = Some("home1".into());
    let mut trial = street.selection().unwrap().1.clone();
    trial.center = glam::DVec2::splat(40.);
    assert!(trial.construction.is_some());
    // Same kit trial as the inspector's width and depth limits. Only
    // the ID changes; the plot itself is clear of the ridge and roads.
    world.prepare_site("home1", trial.clone()).unwrap();
    assert_eq!(
        world.prepare_site("ridge", trial).err().as_deref(),
        Some("id already used by a span")
    );
}

#[test]
fn hip_resize_crosses_square_once_on_release() {
    let mut editor = Editor::load(include_str!("../../scenes/street.jsonl")).unwrap();
    editor.selected = Some("home1".into());
    let id = "home1";
    let mut home = editor.selection().unwrap().1.clone();
    home.size = glam::DVec2::splat(5.);
    assert_eq!(home.construction.unwrap().roof, crate::Roof::Hip);
    editor.apply(id.into(), home.clone());
    for (axis, y) in [(0, 9.), (1, 35.)] {
        let ctx = Context::default();
        let mut candidate = home.clone();
        let mut frame = |events| {
            let mut edited = false;
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(244., 240.))),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| {
                    edited |= dimensions(ui, &editor.session.world, id, &mut candidate);
                },
            );
            output.textures_delta.clear();
            (edited, candidate.size)
        };
        let (low, high) = (egui::pos2(5., y), egui::pos2(87., y));
        frame(vec![]);
        frame(vec![Event::PointerMoved(low)]);
        assert_eq!(frame(vec![button(low, true)]), (false, home.size));
        for p in [high, low, high, low] {
            assert_eq!(frame(vec![Event::PointerMoved(p)]), (false, home.size));
        }
        let (edited, size) = frame(vec![button(low, false)]);
        assert!(edited);
        assert_eq!(size[axis], 4.);
        assert_eq!(size[1 - axis], 5.);
    }
}

#[test]
fn inspector_edits_match_replay_and_survive_rotation_and_export() {
    let source = include_str!("../../scenes/courtyard.json");
    let mut editor = Editor::map(source).unwrap();
    let mut bakery = editor.selection().unwrap().1.clone();
    bakery.wall_height = Some(3.37);
    bakery.roof_rise = None;
    bakery.size.y = 5.13;
    editor.apply("bakery".into(), bakery.clone());
    let initial = serde_json::to_value(&editor.session.world).unwrap();
    let ctx = Context::default();
    let frame = |editor: &mut Editor, events| {
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(244., 240.))),
                events,
                focused: true,
                ..Default::default()
            },
            |ui| {
                let (id, site) = editor.selection().unwrap();
                let mut candidate = site.clone();
                if dimensions(ui, &editor.session.world, id, &mut candidate) {
                    editor.apply(id.to_owned(), candidate);
                }
            },
        );
        output.textures_delta.clear();
    };
    frame(&mut editor, vec![]);
    assert_eq!(
        initial,
        serde_json::to_value(&editor.session.world).unwrap(),
        "viewing must not round values or lock the automatic roof"
    );
    let p = egui::pos2(52., 9.);
    frame(&mut editor, vec![Event::PointerMoved(p)]);
    frame(&mut editor, vec![button(p, true)]);
    frame(&mut editor, vec![button(p, false)]);
    assert_ne!(editor.selection().unwrap().1.size.x, bakery.size.x);
    let mut tuned = serde_json::to_value(editor.selection().unwrap().1).unwrap();
    tuned["op"] = "site".into();
    tuned["id"] = "bakery".into();
    let replay = Editor::load(&format!(
        "{}\n{}",
        serde_json::json!({"op":"map", "plan":initial}),
        tuned
    ))
    .unwrap();
    let snapshot = |e: &Editor| serde_json::to_value(e.session.world.snapshot()).unwrap();
    assert_eq!(snapshot(&editor), snapshot(&replay));
    editor.rotate();
    let site = editor.selection().unwrap().1;
    assert_eq!(site.wall_height, Some(3.37));
    assert_eq!(site.roof_rise, None);
    let exported = serde_json::to_string_pretty(&editor.session.world).unwrap();
    assert_eq!(
        snapshot(&editor),
        snapshot(&Editor::map(&exported).unwrap())
    );
    editor.reset();
    assert_eq!(snapshot(&editor), snapshot(&Editor::map(source).unwrap()));
}

#[test]
fn drawn_wall_fits_a_gate_where_it_crosses_a_road() {
    let mut editor = Editor::terrace();
    let mut input = Input::default();
    let gate = editor.session.world.sites["watch-gate1"].center;
    let pieces: Vec<_> = (editor.session.world.sites.keys())
        .filter(|id| id.starts_with("watch"))
        .cloned()
        .collect();
    for id in pieces {
        editor.edit(crate::Command::Remove { id });
        assert!(editor.error.is_none());
    }
    editor.wall = Some(Vec::new());
    for [x, z] in [[6., 4.], [18., 4.], [18., -8.]] {
        let at = input.pos(x, z);
        input.send(&mut editor, Event::PointerMoved(at));
        input.send(&mut editor, button(at, true));
        input.send(&mut editor, button(at, false));
    }
    assert!(editor.error.is_none(), "{:?}", editor.error);
    assert_eq!(editor.session.world.sites["watch1-gate1"].center, gate);
    // The selected tower offers its line; the next click fits an opening.
    assert_eq!(editor.selected_line().as_deref(), Some("watch1"));
    editor.opening = editor.selected_line();
    let at = input.pos(18., -3.);
    input.send(&mut editor, Event::PointerMoved(at));
    input.send(&mut editor, button(at, true));
    input.send(&mut editor, button(at, false));
    assert!(editor.error.is_none(), "{:?}", editor.error);
    let fitted = &editor.session.world.sites["watch1-gate2"];
    assert_eq!(fitted.center, glam::DVec2::new(18., -3.));
    assert!(editor.opening.is_none());
    // A fit that lays away the selected panel leaves nothing selected.
    editor.selected = Some("watch1-a2".into());
    editor.opening = editor.selected_line();
    let at = input.pos(8., 4.);
    input.send(&mut editor, Event::PointerMoved(at));
    input.send(&mut editor, button(at, true));
    input.send(&mut editor, button(at, false));
    assert!(editor.error.is_none(), "{:?}", editor.error);
    assert!(editor.session.world.sites["watch1-gate3"].gate());
    assert!(!editor.session.world.sites.contains_key("watch1-a2"));
    assert!(editor.selection().is_none());
}
