use super::*;
use crate::environment::hour;

#[test]
#[ignore = "busy minimum-window alerts; requires a wgpu adapter"]
fn live_shortages_keep_named_clickable_pins_beside_notifications() {
    use crate::viewer::controls::Stage;
    let mut driver = Driver::with_size(Source::Valley, 10, false, [790, 590]).unwrap();
    for action in [
        serde_json::json!({"op":"settle"}),
        serde_json::json!({"op":"control","control":"speed","rate":4}),
        serde_json::json!({"op":"wait_for","until":{"state":"shortage"},"max_frames":1800}),
        serde_json::json!({"op":"control","control":"speed","rate":0}),
        serde_json::json!({"op":"control","control":"set_time","minute":720}),
        serde_json::json!({"op":"pointer","at":[20,300],"action":"hover"}),
        serde_json::json!({"op":"advance","frames":8}),
    ] {
        driver
            .frame(serde_json::from_value(action).unwrap())
            .unwrap();
    }
    let frame = driver.frame(Action::Capture {}).unwrap();
    let supply = serde_json::to_value(frame.traffic.unwrap().supply.as_ref().unwrap()).unwrap();
    let hungry: Vec<String> = supply["needs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|need| need["lacked"] == true)
        .map(|need| need["site"].as_str().unwrap().to_owned())
        .collect();
    assert!(!hungry.is_empty());
    let Mode::Survey(survey) = &driver.viewer.mode else {
        unreachable!()
    };
    let hungry: Vec<_> = hungry
        .into_iter()
        .map(|id| {
            let name = survey.site_name(&id);
            (id, name)
        })
        .collect();
    for (_, name) in &hungry {
        let label = format!("{name} pin");
        assert!(
            driver
                .controls
                .iter()
                .any(|w| w.shown() && w.names.contains(&label)),
            "missing {name}"
        );
        assert!(
            driver
                .labels
                .iter()
                .any(|(s, _)| s.starts_with(&format!("{name} · needs"))),
            "hidden need for {name}"
        );
    }
    // Keep the inspector open throughout the crowded sequence. Use the real
    // target margin as well as its centre, not a direct selection command.
    for (step, name) in ["House 7", "House 8", "House 5", "House 6"]
        .into_iter()
        .enumerate()
    {
        let (id, _) = hungry.iter().find(|(_, n)| n == name).unwrap();
        let target = driver
            .controls
            .iter()
            .find(|w| w.shown() && w.names.contains(&format!("{name} pin")))
            .unwrap()
            .rect;
        let at = if step % 2 == 0 {
            target.center()
        } else {
            egui::pos2(target.center().x, target.bottom() - 2.)
        };
        click_at(&mut driver, at);
        driver.frame(Action::Advance { frames: 8 }).unwrap();
        let frame = driver.frame(Action::Inspect {}).unwrap();
        assert_eq!(frame.view.selected, Some(id.as_str()));
        for (_, name) in &hungry {
            assert!(
                frame
                    .view
                    .labels
                    .iter()
                    .any(|(s, _)| s.starts_with(&format!("{name} · needs"))),
                "hidden need for {name}"
            );
        }
    }
}

#[test]
#[ignore = "default opening pin proximity; requires a wgpu adapter"]
fn live_names_stay_in_their_roof_neighbourhood() {
    use crate::viewer::{controls::Stage, geometry::ViewportProjector};
    for size in [[1160, 740], [790, 590]] {
        let mut driver = Driver::with_size(Source::Valley, 10, false, size).unwrap();
        driver.frame(Action::Settle {}).unwrap();
        driver
            .frame(
                serde_json::from_value(serde_json::json!({
                    "op":"control", "control":"speed", "rate":0
                }))
                .unwrap(),
            )
            .unwrap();
        let Mode::Survey(survey) = &driver.viewer.mode else {
            unreachable!()
        };
        let projector = ViewportProjector::new(survey.displayed.unwrap(), driver.viewport);
        for (id, at) in survey.live.buildings() {
            let Some(model) = survey.live.cache.visible_model(id) else {
                continue;
            };
            let mut roof = egui::Rect::NOTHING;
            let [low, high] = model.bounds;
            if !driver
                .viewport
                .contains(projector.at_d(glam::dvec3(at.x, high.y, at.y)))
            {
                continue;
            }
            for x in [low.x, high.x] {
                for z in [low.z, high.z] {
                    for y in [low.y + 0.65 * (high.y - low.y), high.y] {
                        roof.extend_with(projector.at_d(glam::dvec3(x, y, z)));
                    }
                }
            }
            let name = survey.site_name(id);
            assert!(
                driver
                    .labels
                    .iter()
                    .any(|(s, _)| s == &name || s.starts_with(&format!("{name} ·"))),
                "missing title {name} at {size:?}"
            );
            let target = driver
                .controls
                .iter()
                .find(|w| w.shown() && w.names.contains(&format!("{name} pin")))
                .unwrap_or_else(|| panic!("missing {name} at {size:?}"));
            let from = roof.clamp(target.rect.center());
            let gap = from.distance(target.rect.clamp(from));
            assert!(gap < 85., "{name} displaced {gap:.1}px at {size:?}");
        }
        let before = driver.labels.clone();
        driver.frame(Action::Advance { frames: 8 }).unwrap();
        // Paused carrier poses and pointer-free frames must not shuffle names.
        assert_eq!(before, driver.labels);
    }
}

#[test]
#[ignore = "integrated live roof pins; requires a wgpu adapter"]
fn live_roof_marker_selects_by_name_and_status_row() {
    let mut driver = Driver::with_size(Source::Valley, 4, false, [1160, 740]).unwrap();
    driver.frame(Action::Settle {}).unwrap();
    driver.frame(tap("P")).unwrap();
    for (name, id) in [("House 1 pin", "plot4"), ("Store pin", "plot1")] {
        let frame = driver.frame(Action::Click { label: name.into() }).unwrap();
        assert_eq!(frame.view.selected, Some(id));
        assert!(frame.view.editor_error.is_none());
        driver.frame(tap("Escape")).unwrap();
        // The aligned roof row is part of the same target, not a second chip
        // intercepting the pin or the building below it.
        let target = driver
            .controls
            .iter()
            .find(|w| w.names.iter().any(|n| n == name))
            .unwrap();
        let at = egui::pos2(target.rect.center().x, target.rect.bottom() - 6.);
        click_at(&mut driver, at);
        let frame = driver.frame(Action::Capture {}).unwrap();
        assert_eq!(frame.view.selected, Some(id));
        assert!(frame.view.png_base64.is_some());
        let frame = driver.frame(tap("Escape")).unwrap();
        assert!(frame.view.selected.is_none());
    }
}

#[test]
#[ignore = "minimum-size live HUD pointer input; requires a wgpu adapter"]
fn narrow_live_dock_keeps_store_clear_of_overlays() {
    use crate::regions::view::SiteTool;
    let stock_visible = |frame: &Frame<'_>, goods: &[&str]| {
        let stock_right = frame.view.size[0] as f32 * 0.5 - 203.;
        for good in goods {
            let i = frame
                .view
                .labels
                .iter()
                .position(|(s, _)| s == good)
                .unwrap();
            let count = &frame.view.labels[i + 1];
            assert!(count.0.parse::<u32>().is_ok(), "{good} has a visible count");
            for (_, at) in &frame.view.labels[i..=i + 1] {
                assert!(
                    at[0] < stock_right && at[1] >= 7. && at[1] + 7. <= frame.view.viewport[0][1],
                    "{good} and its count must fit in the stock region"
                );
            }
        }
    };
    let mut driver = Driver::with_size(Source::Valley, 4, false, [790, 590]).unwrap();
    let first = driver.frame(Action::Settle {}).unwrap();
    stock_visible(&first, &["Grain", "Bread", "Timber", "Stone"]);
    let store = first
        .view
        .labels
        .iter()
        .find(|(s, _)| s == "Store")
        .unwrap()
        .1;
    let click = |label: &str| Action::Click {
        label: label.into(),
    };
    let key =
        |key: &str| serde_json::from_value(serde_json::json!({"op":"key", "key":key})).unwrap();
    // Both the physical button and the driver's label lookup must enter placement,
    // rather than opening the later-painted Overlays button as before.
    let pointer =
        serde_json::from_value(serde_json::json!({"op":"pointer", "at":store, "action":"click"}))
            .unwrap();
    for action in [pointer, click("Store")] {
        let placed = driver.frame(action).unwrap();
        assert!(placed.view.drawer.is_none());
        assert!(
            matches!(&placed.view.roads.unwrap().tool, Some(SiteTool::Place { role, .. }) if role.entry().name == "Store")
        );
        let cancelled = driver.frame(key("Escape")).unwrap();
        assert!(cancelled.view.roads.unwrap().tool.is_none());
    }
    // Pointer activation need not grant keyboard focus. Tab to Store using the
    // actual focus chain, then continue across the wrapped row to the tools.
    let mut store_focused = false;
    for _ in 0..driver.controls.len() {
        driver.frame(key("Tab")).unwrap();
        let focused = driver.ctx.memory(|m| m.focused()).map(|id| id.value());
        store_focused = driver
            .controls
            .iter()
            .any(|w| Some(w.node.0) == focused && w.names.iter().any(|n| n == "Store"));
        if store_focused {
            break;
        }
    }
    assert!(store_focused);
    driver.frame(key("Tab")).unwrap();
    let overlays = driver.frame(key("Enter")).unwrap();
    assert_eq!(overlays.view.drawer, Some(super::super::Drawer::Overlays));
    // An ordinary placed workshop adds another tracked good. The complete
    // block, including Stone after Planks and both counts, must still fit.
    for action in [
        serde_json::json!({"op":"key", "key":"Escape"}),
        serde_json::json!({"op":"click", "label":"Production"}),
        serde_json::json!({"op":"click", "label":"Workshop"}),
        serde_json::json!({"op":"world_pointer", "at":[124,6], "action":"hover"}),
        serde_json::json!({"op":"settle"}),
        serde_json::json!({"op":"world_pointer", "at":[124,6], "action":"click"}),
        serde_json::json!({"op":"settle"}),
    ] {
        driver
            .frame(serde_json::from_value(action).unwrap())
            .unwrap();
    }
    let five = driver.frame(Action::Capture {}).unwrap();
    assert!(five.view.roads.unwrap().last_place.is_some());
    stock_visible(&five, &["Grain", "Bread", "Timber", "Planks", "Stone"]);
}

#[test]
fn view_without_a_slot_omits_saved() {
    let view = View {
        result: "frame",
        scene: None,
        opening: None,
        drawer: None,
        interface_hidden: false,
        backend: "test",
        size: WINDOW_SIZE,
        frame: 0,
        viewport: [[0.; 2]; 2],
        camera: Some(Camera::default()),
        regions: None,
        roads: None,
        selected: None,
        hovered: None,
        cutaway: None,
        effects_off: Vec::new(),
        heatmap: None,
        sight: None,
        sightings: None,
        reports: false,
        sees: None,
        brush: None,
        minute: crate::Environment::NOON,
        environment: crate::Environment::default().report(),
        sound: Default::default(),
        playing: false,
        speed: 1,
        carrier: None,
        chosen: &[],
        refused: &[],
        parted_unread: false,
        left_work: Vec::new(),
        groups: Vec::new(),
        losses: None,
        household: None,
        people: None,
        profiler: false,
        editor_error: None,
        refusal: None,
        saved: None,
        slot: None,
        script: None,
        unmet: None,
        recipe: None,
        valley: None,
        marks: None,
        copied_text: None,
        labels: &[],
        stats: DrawStats::default(),
        surface_current_mps: 0.,
        turning_pieces: 0,
        gpu: None,
        passes: None,
        drawn: None,
        msaa: None,
        replay_state: None,
        png_base64: None,
        wav_base64: None,
    };
    let frame = serde_json::to_value(view).unwrap();
    assert!(!frame.as_object().unwrap().contains_key("saved"));
}

#[test]
#[ignore = "offscreen allocation probe; requires a wgpu adapter"]
fn gpu_probe_paint_allocations() {
    use crate::traffic::allocations::ALLOCATIONS;
    for unsupported in [false, true] {
        let mut driver = Driver::new(Some(Path::new("scenes/town.jsonl"))).unwrap();
        if unsupported {
            driver.probes = Probes::Unsupported;
        }
        driver.advance(94).unwrap(); // Together with two layout paints, align to probe cadence.
        driver.execute(Action::ProfileStart {}).unwrap();
        let mut counts = [0; 256];
        for count in &mut counts {
            let before = ALLOCATIONS.get();
            driver.advance(1).unwrap();
            *count = ALLOCATIONS.get() - before;
        }
        println!(
            "{} paint allocations: {counts:?}",
            serde_json::to_string(&driver.probes).unwrap()
        );
        if !matches!(driver.probes, Probes::Disabled) {
            break;
        }
    }
}

#[test]
fn display_time_keeps_fractional_ticks_over_a_long_run() {
    let mut time = DisplayTime { frame: 0, hz: 144 };
    time.advance(); // Start play partway through a simulation tick.
    let start = time;
    for frame in 1..=1_000_000 {
        time.advance();
        assert_eq!(time.ticks_since(start), frame * 5 / 12, "frame {frame}");
    }
    assert_eq!(time.seconds(), 1_000_001. / 144.);
}

#[test]
fn display_time_keeps_whole_ticks_at_large_frame_numbers() {
    // Both differences are whole ticks. Subtracting rounded seconds
    // loses one even with the native clock's epsilon.
    let ticks =
        |hz, start, frame| DisplayTime { frame, hz }.ticks_since(DisplayTime { frame: start, hz });
    assert_eq!(
        [ticks(144, 1, 75_497_485), ticks(60, 7_864_266, 7_864_323)],
        [31_457_285, 57]
    );
}

#[test]
#[ignore = "offscreen site drags; requires a wgpu adapter"]
fn drag_levelled_sites_across_the_visible_deck_outline() {
    fn stroke(
        d: &mut Driver,
        id: &str,
        from: [f32; 2],
        step: [f32; 2],
        centres: [[f64; 2]; 3],
        lifted: bool,
    ) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let check = |frame: Frame<'_>, expected: [f64; 2], error: Option<&str>| {
            assert_eq!(frame.view.selected, Some(id));
            assert_eq!(frame.view.cutaway, lifted.then_some("pass"));
            assert_eq!(frame.view.editor_error, error);
            let at = frame.world.unwrap().sites[id].center;
            // Allow f32 projection noise, well below the 1 mm drag threshold.
            assert!(
                at.abs_diff_eq(expected.into(), 0.00005),
                "{id}: {at} vs {expected:?}"
            );
        };
        let before = d.frame(Action::Observe {}).unwrap();
        let world = before.world.unwrap();
        let start = world.sites[id].center.to_array();
        let trial = before.traffic.map(|t| t.fingerprint(world));
        let blocked = (id == "low" && !lifted).then_some("Ground hidden by span pass");
        let mut p: Pos2 = from.into();
        d.paint(vec![Event::PointerMoved(p), button(p, true)])
            .unwrap();
        for (i, centre) in centres.into_iter().enumerate() {
            p += egui::Vec2::from(step);
            d.paint(vec![Event::PointerMoved(p)]).unwrap();
            let frame = d.frame(Action::Observe {}).unwrap();
            assert!(frame.traffic.is_none());
            if i > 0 && blocked.is_some() {
                check(frame, centres[0], blocked);
            } else {
                check(frame, centre, None);
            }
        }
        d.paint(vec![button(p, false)]).unwrap();
        assert!(matches!(&d.viewer.mode, Mode::Edit(w) if !w.editor.dragging()));
        let frame = d.frame(Action::Inspect {}).unwrap();
        if blocked.is_some() {
            assert_eq!(
                frame.traffic.map(|t| t.fingerprint(frame.world.unwrap())),
                trial
            );
            check(frame, start, blocked);
        } else {
            check(frame, centres[2], None);
        }
    }

    fn low_strokes(d: &mut Driver, from: [f32; 2], step: [f32; 2], centres: [[f64; 2]; 3]) {
        stroke(d, "low", from, step, centres, false);
        let click = |label: &str| Action::Click {
            label: label.into(),
        };
        d.frame(click("Reveal tunnel: pass")).unwrap();
        stroke(d, "low", from, step, centres, true);
        d.frame(click("Restore: pass")).unwrap();
    }

    // For pixel step (u,v), rotate (u, v/sin(tilt)) by +22 degrees
    // in XZ and scale by span/916. Each low stroke passes from the
    // opening to the front face and then onto the cap in screen space.
    let mut d = Driver::at_rate(Some(Path::new("scenes/underpass-house.jsonl")), 60).unwrap();
    // span 44 m, tilt 50.48 degrees, starts [7,4] and [1.5,4].
    low_strokes(
        &mut d,
        [868., 420.],
        [-3., -7.],
        [
            [7.029675, 3.541870],
            [7.059349, 3.083739],
            [7.089024, 2.625609],
        ],
    );
    stroke(
        &mut d,
        "high",
        [762., 320.],
        [-3., -7.],
        [
            [1.529675, 3.541870],
            [1.559349, 3.083739],
            [1.589024, 2.625609],
        ],
        false,
    );

    let mut d = Driver::at_rate(Some(Path::new("scenes/stacked-props.jsonl")), 60).unwrap();
    // Zoom until the lower rock is visible below the lip. Both start
    // at [2.75,2.75]; span 20.16986 m, tilt 40.47134 degrees.
    d.frame(Action::Scroll {
        at: [776., 380.],
        delta: 260.,
    })
    .unwrap();
    let before = serde_json::to_value(
        d.frame(Action::Advance { frames: 100 })
            .unwrap()
            .world
            .unwrap(),
    )
    .unwrap();
    let refused = d
        .frame(Action::Drag {
            from: [776., 447.],
            to: [754., 447.],
        })
        .unwrap();
    assert_eq!(
        refused.view.editor_error,
        Some("site low: site would block the ground crossing of pass")
    );
    assert_eq!(
        serde_json::to_value(refused.world.unwrap()).unwrap(),
        before
    );
    low_strokes(
        &mut d,
        [776., 447.],
        [-4., -8.],
        [
            [2.770003, 2.465369],
            [2.790006, 2.180738],
            [2.810010, 1.896107],
        ],
    );
    // Start the upper rock 8 px right and 20 down to leave room for
    // the same three steps without entering the deck road's setback.
    d.frame(Action::Drag {
        from: [776., 260.],
        to: [784., 280.],
    })
    .unwrap();
    stroke(
        &mut d,
        "high",
        [784., 280.],
        [-4., -8.],
        [
            [2.679163, 3.160449],
            [2.699166, 2.875818],
            [2.719169, 2.591187],
        ],
        false,
    );
}

#[test]
#[ignore = "offscreen playback stalls; requires a wgpu adapter"]
fn display_time_pauses_only_beyond_fifteen_due_ticks() {
    for (hz, gap, tick, playing) in [(4, 1, 195, true), (30, 7, 194, true), (30, 8, 180, false)] {
        let mut d = Driver::at_rate(Some(Path::new("scenes/walk.jsonl")), hz).unwrap();
        d.execute(Action::Key {
            key: "P".into(),
            hold: 0,
        })
        .unwrap();
        // Simulate missing paints, not an ordinary multi-frame advance.
        d.clock.frame += gap;
        d.paint(vec![]).unwrap();
        let f = d.frame(Action::Observe {}).unwrap();
        assert_eq!(f.motion.unwrap().tick, tick);
        assert_eq!(f.view.playing, playing);
    }
}

#[test]
#[ignore = "offscreen map settings; requires a wgpu adapter"]
fn the_wings_slider_regenerates_through_the_generate_command() {
    let scene = include_str!("../../../scenes/street.jsonl");
    let mut driver = Driver::new(Some(Path::new("scenes/street.jsonl"))).unwrap();
    for line in [
        r#"{"op":"click","label":"Map settings"}"#,
        r#"{"op":"advance","frames":20}"#,
        r#"{"op":"set","label":"Wings","value":2}"#,
        r#"{"op":"click","label":"Replace map"}"#,
    ] {
        driver.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let frame = driver.frame(Action::Advance { frames: 1 }).unwrap();
    // The panel stages the recipe; replacing the map runs the same typed
    // command a scene or an agent sends.
    let crate::Command::Generate { recipe } = serde_json::from_str(scene).unwrap() else {
        unreachable!()
    };
    let mut expected = crate::Session::default();
    let recipe = crate::Recipe { wings: 2, ..recipe };
    expected
        .execute(crate::Command::Generate { recipe })
        .unwrap();
    let world = frame.world.unwrap();
    assert_eq!(
        serde_json::to_string(&world.sites).unwrap(),
        serde_json::to_string(&expected.world.sites).unwrap()
    );
    assert!((world.sites.values()).any(|s| s.construction.is_some_and(|c| !c.wings.is_empty())));
}

#[test]
#[ignore = "paused daylight controls; requires a wgpu adapter"]
fn daylight_changes_the_paused_image_once() {
    let mut driver = Driver::new(Some(Path::new("scenes/walk.jsonl"))).unwrap();
    // Smoking chimneys are never idle.
    let still = r#"{"op":"control","control":"effect","effect":"wind","on":false}"#;
    driver
        .execute(serde_json::from_str(still).unwrap())
        .unwrap();
    driver.execute(Action::Advance { frames: 1 }).unwrap();
    let scene = |d: &Driver| {
        let v = &d.viewer;
        v.renderer
            .png_base64(&v.surface.as_ref().unwrap().0.output)
            .unwrap()
    };
    let noon = scene(&driver);
    let initial = driver.viewer.stats;
    assert!(initial.last_upload.site_bytes > 0);
    driver
        .execute(Action::Key {
            key: "F6".into(),
            hold: 0,
        })
        .unwrap();
    assert_eq!(driver.viewer.stats.draw_calls, 0);
    for minute in [600, 840, 420, 1020, 1320, 1321, 720] {
        let node = driver.control("Time", |w| w.numeric()).unwrap().node;
        // Inspect the very pass that takes the value, so a redundant draw
        // can't hide behind the cache.
        driver.paint(vec![set_value(node, minute.into())]).unwrap();
        let stats = driver.viewer.stats;
        assert!(stats.draw_calls > 0);
        assert_eq!(stats.dynamic_upload_bytes, 2 * 240 + 32);
        assert_eq!(
            stats.estimated_renderer_bytes,
            initial.estimated_renderer_bytes
        );
        assert_eq!(
            serde_json::to_value(stats.last_upload).unwrap(),
            serde_json::to_value(initial.last_upload).unwrap()
        );
        assert_eq!(scene(&driver) == noon, minute == 720);
        let Mode::Edit(w) = &driver.viewer.mode else {
            unreachable!()
        };
        assert_eq!(
            w.last_frame.light,
            crate::Environment::new(minute).unwrap().light()
        );
        let f = driver.frame(Action::Advance { frames: 1 }).unwrap();
        assert_eq!(f.world.unwrap().environment.minute(), minute);
        assert_eq!(f.motion.unwrap().tick, 180);
        assert!(!f.view.playing);
        assert_eq!(f.view.stats.draw_calls, 0);
        assert_eq!(f.view.stats.dynamic_upload_bytes, 0);
    }
    let click = |label: &str| Action::Click {
        label: label.into(),
    };
    let time = |minute: u16| Action::Set {
        label: "Time".into(),
        value: minute.into(),
    };
    driver.execute(time(1320)).unwrap();
    driver.execute(click("Copy map JSON")).unwrap();
    let copied = crate::viewer::Editor::map(driver.copied.as_deref().unwrap()).unwrap();
    assert_eq!(copied.session.world.environment.minute(), 1320);
    let f = driver.frame(click("Reset layout")).unwrap();
    assert_eq!(f.world.unwrap().environment.minute(), 720);
    assert_eq!(f.motion.unwrap().tick, 180);
    let mut reopened = Driver::from_source(
        Source::Editor(Box::new(copied)),
        driver.clock.hz,
        Probes::requested().unwrap(),
    )
    .unwrap();
    reopened
        .execute(Action::Key {
            key: "F6".into(),
            hold: 0,
        })
        .unwrap();
    let noon = reopened.frame(time(720)).unwrap();
    assert_eq!(noon.world.unwrap().environment.minute(), 720);
    // A standalone map opens with the first doorway selected. Scroll
    // past its inspector to the layout controls.
    reopened
        .execute(Action::Scroll {
            at: [118., 485.],
            delta: -510.,
        })
        .unwrap();
    reopened.advance(36).unwrap();
    let reset = reopened.frame(click("Reset layout")).unwrap();
    assert_eq!(reset.world.unwrap().environment.minute(), 1320);
    // An exact time is typed in, and only counts once it is complete.
    // One the command refuses changes nothing and says why.
    let mut last = reopened.viewer.mode.shown().environment();
    for (name, text, minute) in [
        ("Exposure", "300", None),
        ("Day length", "7", None),
        ("Time", "1200:00", None),
        ("Time", "17:30", Some(1050)),
    ] {
        type_value(&mut reopened, name, text);
        assert_eq!(reopened.viewer.mode.shown().environment(), last, "{text}");
        let f = reopened.frame(tap("Enter")).unwrap();
        assert_eq!(f.view.editor_error.is_some(), minute.is_none(), "{text}");
        if let Some(minute) = minute {
            last.set_minute(minute).unwrap();
        }
        assert_eq!(reopened.viewer.mode.shown().environment(), last, "{text}");
    }
    // Nothing moves this map's clock, so its switch can't be pressed.
    assert!(reopened.control("Stop Day length", |_| true).is_err());

    // With the clock running, every value moves under a slow typist. The
    // draft stays until Enter takes it or Escape drops it.
    let mut running = Driver::at_rate(Some(Path::new("tests/progression.jsonl")), 60).unwrap();
    for key in ["F6", "P"] {
        running.execute(tap(key)).unwrap();
    }
    let now = |d: &Driver| d.viewer.mode.shown().environment();
    let sun = |d: &Driver| {
        let report = serde_json::to_value(now(d).report()).unwrap();
        report["quantities"]["sun"].clone()
    };
    for (name, start, end) in [("Time", "17:", "30"), ("Sun and moon", "4", "2")] {
        type_value(&mut running, name, start);
        let before = (now(&running).minute(), sun(&running));
        running.advance(120).unwrap();
        let after = (now(&running).minute(), sun(&running));
        assert!(before.0 != after.0 && before.1 != after.1, "{after:?}");
        running.paint(vec![Event::Text(end.into())]).unwrap();
        running.execute(tap("Enter")).unwrap();
        if name == "Time" {
            assert!((1050..1055).contains(&now(&running).minute()));
        }
    }
    let held = serde_json::json!({"value": 42, "held": true});
    assert_eq!(sun(&running), held);
    let minute = now(&running).minute();
    type_value(&mut running, "Time", "3");
    running.execute(tap("Escape")).unwrap();
    // Leaving a field as it was doesn't take the clock back either.
    type_value(&mut running, "Time", "");
    running.advance(60).unwrap();
    let away = running.control("Sky light value", Widget::numeric).unwrap();
    click_at(&mut running, away.rect.center());
    running.advance(2).unwrap();
    assert!((minute + 15..minute + 60).contains(&now(&running).minute()));
}

fn tap(key: &str) -> Action {
    Action::Key {
        key: key.into(),
        hold: 0,
    }
}

fn click_at(d: &mut Driver, at: Pos2) {
    use crate::viewer::tests::button;
    for event in [Event::PointerMoved(at), button(at, true), button(at, false)] {
        d.paint(vec![event]).unwrap();
    }
}

/// Click a panel row's field and type, without entering it.
fn type_value(d: &mut Driver, row: &str, text: &str) {
    let field = d.control(&format!("{row} value"), Widget::numeric).unwrap();
    click_at(d, field.rect.center());
    d.paint(vec![Event::Text(text.into())]).unwrap();
}

#[test]
#[ignore = "requires a wgpu adapter"]
fn daylight_clock_matches_the_single_step_paint() {
    use crate::viewer::tests::{button, key};

    for click in [false, true] {
        let mut d = Driver::at_rate(Some(Path::new("tests/progression.jsonl")), 60).unwrap();
        d.paint(vec![key(Key::F6)]).unwrap();
        // Inspect the triggering paint, before Key's release or Click's extra layout.
        if click {
            d.sync_ui();
            let pos = d.labels.iter().find(|(s, _)| s == "+1 N").unwrap().1.into();
            d.paint(vec![Event::PointerMoved(pos), button(pos, true)])
                .unwrap();
            d.paint(vec![button(pos, false)]).unwrap();
        } else {
            d.paint(vec![key(Key::N)]).unwrap();
        }
        let frame = d.frame(Action::Observe {}).unwrap();
        let tick = frame.traffic.unwrap().tick;
        assert_eq!(tick, 1);
        assert!(frame.view.stats.draw_calls > 0);
        let minute = 599 + (3550 + 901 * tick) / 3600;
        assert_eq!(u64::from(frame.world.unwrap().environment.minute()), minute);
        let mut clocks = frame
            .view
            .labels
            .iter()
            .filter(|(s, _)| *s == hour(minute as u16));
        assert!(clocks.next().is_some(), "click={click}");
        assert!(clocks.next().is_none());
    }
}

#[test]
#[ignore = "requires a wgpu adapter"]
fn daylight_clock_step_time_survives_relayout_once() {
    use crate::viewer::tests::key;

    let mut d = Driver::at_rate(Some(Path::new("tests/progression.jsonl")), 60).unwrap();
    d.paint(vec![key(Key::F4), key(Key::P)]).unwrap();
    d.clock.advance();
    let Mode::Edit(w) = &mut d.viewer.mode else {
        unreachable!()
    };
    w.playback.display_time = Some(d.clock);
    let input = egui::RawInput {
        time: Some(d.clock.seconds()),
        focused: true,
        ..Default::default()
    };
    let mut passes = Vec::new();
    let mut out = d.ctx.run_ui(input, |ui| {
        d.viewer.show(ui).unwrap();
        let Mode::Edit(w) = &d.viewer.mode else {
            unreachable!()
        };
        passes.push((
            w.editor.session.traffic().unwrap().tick,
            w.playback.step_time,
        ));
        if passes.len() == 1 {
            ui.ctx().request_discard("simulate a sizing pass");
        }
    });
    out.textures_delta.clear();
    let elapsed = passes[0].1;
    assert!(!elapsed.is_zero());
    assert_eq!(passes, [(1, elapsed), (1, elapsed)]);
    let suffix = format!("incl step {:.2} ms", elapsed.as_secs_f64() * 1000.);
    assert!(
        out.shapes.iter().any(
            |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().ends_with(&suffix))
        )
    );
    d.paint(vec![]).unwrap();
    let Mode::Edit(w) = &d.viewer.mode else {
        unreachable!()
    };
    assert!(w.playback.step_time.is_zero());
}

#[test]
#[ignore = "resident progression at two virtual display rates; requires a wgpu adapter"]
fn daylight_progression_follows_accepted_ticks_not_paints() {
    let key = |key: &str| Action::Key {
        key: key.into(),
        hold: 0,
    };
    let click = |label: &str| Action::Click {
        label: label.into(),
    };
    for hz in [30, 144] {
        let mut d = Driver::at_rate(Some(Path::new("tests/progression.jsonl")), hz).unwrap();
        // Smoking chimneys are never idle.
        let still = r#"{"op":"control","control":"effect","effect":"wind","on":false}"#;
        d.execute(serde_json::from_str(still).unwrap()).unwrap();
        d.execute(Action::Advance { frames: 1 }).unwrap();
        let initial = d.frame(Action::Observe {}).unwrap();
        let start = initial.world.unwrap().environment;
        let upload = serde_json::to_value(initial.view.stats.last_upload).unwrap();
        assert!(upload["site_bytes"].as_u64().unwrap() > 0);
        d.execute(key("F6")).unwrap();
        let paused = d.frame(Action::Advance { frames: 5 }).unwrap();
        assert_eq!(paused.world.unwrap().environment, start);
        assert_eq!(paused.view.stats.draw_calls, 0);
        d.execute(key("P")).unwrap();
        let mut draws = 0;
        for frame in 1..=hz {
            let f = d.frame(Action::Advance { frames: 1 }).unwrap();
            let tick = frame * 60 / hz;
            assert_eq!(f.traffic.unwrap().tick, u64::from(tick));
            let minute = 599 + (3550 + 901 * tick) / 3600;
            assert_eq!(u32::from(f.world.unwrap().environment.minute()), minute);
            let label = hour(minute as u16);
            assert!(
                f.view.labels.iter().any(|(s, _)| s == &label),
                "{hz} Hz frame {frame}: {label}"
            );
            let stats = f.view.stats;
            assert_eq!(serde_json::to_value(stats.last_upload).unwrap(), upload);
            if tick > (frame - 1) * 60 / hz {
                assert!(stats.draw_calls > 0);
                assert_eq!(stats.dynamic_upload_bytes, 2 * 240 + 32);
                draws += 1;
            } else {
                assert_eq!((stats.draw_calls, stats.dynamic_upload_bytes), (0, 0));
            }
        }
        assert_eq!(draws, hz.min(60));
        d.execute(key("P")).unwrap();
        let paused = d.frame(Action::Advance { frames: 5 }).unwrap();
        assert_eq!(paused.view.stats.draw_calls, 0);
        let saved = paused.world.unwrap().environment;
        assert_eq!(
            serde_json::to_value(saved).unwrap(),
            serde_json::json!({"minute":615,"progression":{"rate":901,"remainder":10}})
        );
        d.execute(key("F6")).unwrap();
        d.execute(click("Copy map JSON")).unwrap();
        let mut reopened = crate::viewer::Editor::map(d.copied.as_deref().unwrap()).unwrap();
        assert_eq!(reopened.session.world.environment, saved);
        reopened.edit(crate::Command::SetTime { minute: 0 });
        reopened.reset();
        assert_eq!(reopened.session.world.environment, saved);
        let reset = d.frame(click("Reset layout")).unwrap();
        assert_eq!(reset.world.unwrap().environment, start);
        assert_eq!(reset.traffic.unwrap().tick, 0);
    }
}

#[test]
#[ignore = "advancing light with no walkers; requires a wgpu adapter"]
fn daylight_progression_redraws_only_the_changed_light_between_departures() {
    let source = concat!(
        include_str!("../../../tests/progression.jsonl"),
        r#"{"op":"step","ticks":690}"#
    );
    let editor = crate::viewer::Editor::load(source).unwrap();
    let mut d = Driver::from_source(
        Source::Editor(Box::new(editor)),
        60,
        Probes::requested().unwrap(),
    )
    .unwrap();
    let upload = d.viewer.stats.last_upload;
    assert!(upload.site_bytes > 0);
    d.execute(Action::Key {
        key: "P".into(),
        hold: 0,
    })
    .unwrap();
    // At tick 690 one walker arrived. No more departures until tick
    // 3600. The sun moves with every tick, between whole minutes too.
    // A redraw uploads the camera's and the sky pass's frames, no more.
    for (tick, minute) in [(691, 772), (692, 773), (693, 773)] {
        let f = d.frame(Action::Advance { frames: 1 }).unwrap();
        let c = f.traffic.unwrap().census();
        assert_eq!((c.tick, c.on_road), (tick, 0));
        assert_eq!(f.world.unwrap().environment.minute(), minute);
        let stats = f.view.stats;
        assert!(stats.draw_calls > 0);
        assert!(stats.dynamic_upload_bytes <= 512);
        assert_eq!(
            serde_json::to_value(stats.last_upload).unwrap(),
            serde_json::to_value(upload).unwrap()
        );
    }
}

#[test]
#[ignore = "offscreen town visibility trace; requires a wgpu adapter"]
fn zoom_changes_static_submission_without_reloading_or_advancing() {
    let mut driver = Driver::new(Some(Path::new("scenes/town.jsonl"))).unwrap();
    let mut counts = Vec::new();
    for line in include_str!("../../../tests/traces/visibility.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert_eq!(f.view.editor_error, None);
        assert!(f.view.profiler);
        assert_eq!(f.traffic.unwrap().tick, 0);
        if f.view.png_base64.is_some() {
            counts.push(f.view.stats.last_static);
        }
    }
    let [home, wide, street]: [_; 3] = counts.try_into().unwrap();
    // Yard props and commons on the ribbon page, and each building's door
    // lantern and hearth fire, included.
    assert!(
        (300_000..=430_000).contains(&wide.uploaded),
        "{}",
        wide.uploaded
    );
    // At 916 px, both fir pages (81 trees) use short lists.
    let coarse = wide.uploaded - 81 * 14;
    assert_eq!(wide.camera, coarse - 22_752);
    assert_eq!(wide.shadow, coarse - 12_000);
    for clipped in [home, street] {
        assert_eq!(clipped.uploaded, wide.uploaded);
        assert!(clipped.camera < clipped.shadow && clipped.shadow < wide.uploaded);
    }
    assert!(street.camera < home.camera);
}

#[test]
#[ignore = "forest planting and edit trace; requires a wgpu adapter"]
fn vary_one_tree_and_restore_the_forest() {
    let mut driver = Driver::new(Some(Path::new("scenes/forest.jsonl"))).unwrap();
    let mut original = None;
    let mut before = None;
    for (i, line) in include_str!("../../../tests/traces/forest.jsonl")
        .lines()
        .enumerate()
    {
        let frame = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert_eq!(frame.view.editor_error, None);
        let world = frame.world.unwrap();
        let recipe = frame.view.recipe.unwrap();
        assert_eq!(recipe.forest, !(10..=12).contains(&i));
        assert_eq!(recipe.roadside, if (11..=12).contains(&i) { 0 } else { 48 });
        assert_eq!(
            world.sites.values().filter(|s| s.high_crown).count(),
            if i == 12 { 0 } else { 240 }
        );
        match i {
            3 => {
                assert_eq!(frame.view.selected, Some("tree95"));
                original = world.sites["tree95"].asset_seed;
            }
            4 | 6 => {
                let expected = original.unwrap().wrapping_add(u32::from(i == 4));
                assert_eq!(world.sites["tree95"].asset_seed, Some(expected));
                let upload = frame.view.stats.last_upload;
                assert!(!upload.rerouted && upload.site_pages == 1);
                assert!((1..=12 * 208).contains(&upload.site_bytes));
                assert_eq!((upload.terrain_bytes, upload.ribbon_bytes), (0, 0));
            }
            _ => {}
        }
        // Compare the rendered scene beneath the changing selection
        // and button highlights, not the composite with those overlays.
        if matches!(i, 2 | 5 | 7) {
            assert!(frame.view.png_base64.is_some());
            let viewer = &driver.viewer;
            let pixels = viewer
                .renderer
                .png_base64(&viewer.surface.as_ref().unwrap().0.output)
                .unwrap();
            if i == 2 {
                before = Some(pixels);
            } else {
                assert_eq!(before.as_ref() == Some(&pixels), i == 7);
            }
        }
    }
    assert!(before.is_some());
}

#[test]
#[ignore = "offscreen tree edit; requires a wgpu adapter"]
fn vary_one_tree_and_restore_without_rebuilding_the_range() {
    let mut driver = Driver::new(Some(Path::new("scenes/range.jsonl"))).unwrap();
    let mut original = None;
    for (i, line) in include_str!("../../../tests/traces/edit-tree.jsonl")
        .lines()
        .enumerate()
    {
        let frame = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert_eq!(frame.view.editor_error, None);
        let upload = frame.view.stats.last_upload;
        let seed = frame.world.unwrap().sites["tree140"].asset_seed.unwrap();
        if i == 0 {
            assert_eq!(frame.view.selected, Some("tree140"));
            assert!(upload.terrain_bytes > 5_000_000 && upload.site_pages > 1 && upload.rerouted);
            assert!(
                upload.terrain_bytes + upload.ribbon_bytes + upload.site_bytes < 7 * 1024 * 1024
            );
            original = Some(seed);
        } else {
            assert_eq!(seed == original.unwrap(), i >= 3);
            assert_eq!(upload.site_pages, 1);
            assert!((1..=64 * 208).contains(&upload.site_bytes));
            assert!(!upload.rerouted);
            assert_eq!((upload.terrain_bytes, upload.ribbon_bytes), (0, 0));
        }
    }
}

#[test]
#[ignore = "offscreen valley edits; requires a wgpu adapter"]
fn resident_river_preview_commits_only_on_request_and_exports_a_reopenable_plan() {
    // Redraw the displayed scene with the surface clock at zero, so two
    // captures compare land, buildings and solved flow, not the time.
    fn still(driver: &mut Driver) -> Vec<u8> {
        let v = &mut driver.viewer;
        let Mode::Edit(w) = &mut v.mode else {
            unreachable!()
        };
        let target = &v.surface.as_ref().unwrap().0;
        w.last_frame.seconds = 0.;
        let geometry = w.geometry.as_ref().unwrap();
        v.renderer
            .draw(geometry, w.navigation.camera(), target, None, &w.last_frame);
        w.rendered = None;
        v.renderer.readback(&target.output).unwrap()
    }
    let mut driver = Driver::new(Some(Path::new("scenes/river.jsonl"))).unwrap();
    let (mut scenes, mut shown, mut current) = (Vec::new(), Vec::new(), Vec::new());
    let (mut sites, mut soak, mut aimed) = (Vec::new(), Vec::new(), Vec::new());
    let mut reopen_check = None;
    for (i, line) in include_str!("../../../tests/traces/valley-preview.jsonl")
        .lines()
        .enumerate()
    {
        let frame = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert_eq!(frame.view.editor_error, None, "step {i}");
        current.push(frame.view.surface_current_mps);
        let world = frame.world.unwrap();
        let release = world.hydrology.unwrap().spillway.release_lps;
        if [0, 15, 21, 24, 33].contains(&i) {
            sites.push(serde_json::to_string(&world.sites).unwrap());
        }
        match i {
            4 | 13 => {
                assert_ne!(
                    world.relief.as_ref().unwrap().plan.peak,
                    if i == 4 { 11. } else { 12. }
                );
                // The preview replants generated cover on the new land.
                let valley = serde_json::to_value(frame.view.valley).unwrap();
                assert_eq!(valley["cover"]["generated"], 240 + 64);
                assert!(valley["cover"]["moved"].as_u64().unwrap() > 0);
            }
            15 => {
                assert_eq!(release, 1600);
                let copied = frame.view.copied_text.unwrap().to_owned();
                let expected_hydrology = world.hydrology;
                reopen_check = Some(std::thread::spawn(move || {
                    let plan = crate::viewer::Editor::map(&copied).unwrap();
                    let reopened = &plan.session.world;
                    let relief = reopened.relief.as_ref().unwrap().plan;
                    assert_eq!(relief.peak, 12.);
                    assert_eq!(
                        reopened.hydrology.unwrap().water,
                        crate::WaterInput::Runoff(25)
                    );
                    assert_eq!(reopened.hydrology, expected_hydrology);
                    assert_eq!(reopened.cover_ids().count(), 240 + 64);
                }));
            }
            19 => assert_eq!(release, 1900),
            21 => assert_eq!(release, 1600),
            24 => assert_eq!(release, 1450),
            // Older land has softer slopes; the cover follows it too.
            30 => {
                let valley = serde_json::to_value(frame.view.valley).unwrap();
                assert_eq!(valley["draft"]["relief"]["age"], 4.);
                assert!(valley["cover"]["moved"].as_u64().unwrap() > 0);
            }
            31 => assert_eq!(world.relief.as_ref().unwrap().plan.age, 4.),
            33 => assert_eq!(world.relief.as_ref().unwrap().plan.age, 0.),
            // The soak heatmap follows the held preview of older land.
            35 | 39 => soak.push(serde_json::to_value(&frame.view.heatmap).unwrap()),
            // Panel rows by their labels: the heatmap dropdown, a number
            // field, and the opened brush, armed at the view centre.
            48 => {
                let heatmap = serde_json::to_value(&frame.view.heatmap).unwrap();
                assert_eq!(heatmap["field"], "slope");
                let brush = frame.view.brush.unwrap();
                assert_eq!((brush.input.as_str(), brush.radius), ("soak", 30.));
                let valley = serde_json::to_value(frame.view.valley).unwrap();
                assert_eq!(valley["draft"]["relief"]["peak"], 12.);
            }
            // The open Heatmap popup's Soil soak outranks the brush
            // dropdown, whose current choice is also Soil soak.
            53 => {
                let heatmap = serde_json::to_value(&frame.view.heatmap).unwrap();
                assert_eq!(heatmap["field"], "soak");
            }
            _ => {}
        }
        // The brush is drawn and reported where the view is centred this
        // frame, also one frame into a camera glide.
        if matches!(i, 48 | 51) {
            let target = frame.view.camera.unwrap().target.map(f64::from);
            assert_eq!(frame.view.brush.unwrap().at, target, "step {i}");
            aimed.push(target);
        }
        if frame.view.png_base64.is_some() {
            if matches!(scenes.len(), 4 | 5) {
                let viewer = &driver.viewer;
                shown.push(
                    viewer
                        .renderer
                        .readback(&viewer.surface.as_ref().unwrap().0.output)
                        .unwrap(),
                );
            }
            scenes.push(still(&mut driver));
        }
    }
    reopen_check.unwrap().join().unwrap();
    assert_ne!(aimed[0], aimed[1]);
    // Compare the scene, not the sidebar or the preview badge.
    assert!(scenes[0] != scenes[1] && scenes[0] == scenes[2]);
    assert!(scenes[0] != scenes[3] && scenes[0] == scenes[4] && scenes[4] != scenes[6]);
    // Cover is a function of the land: undo and reset return it exactly.
    assert!(sites[0] != sites[1] && sites[1] == sites[2] && sites[0] == sites[3]);
    assert_eq!(sites[0], sites[4]);
    // The rendered surface follows the solved release: raising it to
    // 1900 L/s runs faster than the 1600 L/s undo; reset restores 1450.
    assert!(current[0] > 0. && current[19] > current[21], "{current:?}");
    assert_eq!(current[24], current[0]);
    // Half a second later only the water has moved.
    assert!(shown[1] != shown[0] && scenes[5] == scenes[4]);
    assert_eq!(soak[1]["field"], "soak");
    assert!(
        soak[1]["max"].as_f64() > soak[0]["max"].as_f64(),
        "{soak:?}"
    );
}

#[test]
#[ignore = "offscreen cart delivery; requires a wgpu adapter"]
fn resident_cart_delivery_survives_the_relief_controls() {
    let mut driver = Driver::at_rate(Some(Path::new("scenes/cart-road.jsonl")), 4).unwrap();
    driver
        .execute(Action::Key {
            key: "P".into(),
            hold: 0,
        })
        .unwrap();
    let frame = driver.frame(Action::Advance { frames: 51 }).unwrap();
    // The slider must not silently round the authored peak and clear supply.
    assert_eq!(
        frame.world.unwrap().relief.as_ref().unwrap().plan.peak,
        1.96
    );
    assert!(frame.traffic.unwrap().agents[0].position.unwrap().y > 1.8);
    let frame = driver.frame(Action::Advance { frames: 185 }).unwrap();
    assert_eq!(frame.traffic.unwrap().census().supply.unwrap().delivered, 1);
}

#[test]
#[ignore = "offscreen river viewer; requires a wgpu adapter"]
fn resident_river_opens_at_the_spillway_and_frames_the_patch() {
    let mut driver = Driver::new(Some(Path::new("scenes/river.jsonl"))).unwrap();
    let mut cameras = Vec::new();
    for line in include_str!("../../../tests/traces/river-view.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert_eq!(f.view.editor_error, None);
        if f.view.png_base64.is_some() {
            cameras.push(f.view.camera.unwrap());
        }
    }
    assert_eq!(cameras.len(), 2);
    assert_eq!(cameras[0].target, [48., -40.]);
    assert!(cameras[1].span >= 384.);
}

#[test]
#[ignore = "offscreen terrain scale trace; requires a wgpu adapter"]
fn frame_zoom_replace_and_restore_a_range() {
    let mut driver = Driver::new(Some(Path::new("scenes/range.jsonl"))).unwrap();
    let mut original = None;
    let mut wide = None;
    for (i, line) in include_str!("../../../tests/traces/range.jsonl")
        .lines()
        .enumerate()
    {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert_eq!(f.view.editor_error, None);
        assert_eq!(
            f.view.recipe.unwrap().side,
            if (10..14).contains(&i) { 192 } else { 384 }
        );
        assert_eq!(
            f.world.unwrap().relief.as_ref().unwrap().plan.side,
            if (11..14).contains(&i) { 192 } else { 384 }
        );
        if f.view.png_base64.is_none() {
            continue;
        }
        let counts = f.view.stats.last_static;
        let plan = serde_json::to_value(f.world.unwrap()).unwrap();
        if i == 13 {
            assert!(counts.uploaded < wide.unwrap());
            assert!((f.view.camera.unwrap().span - 212.).abs() < 0.1);
            continue;
        }
        assert_eq!(original.get_or_insert_with(|| plan.clone()), &plan);
        match i {
            4 | 16 => {
                assert!((f.view.camera.unwrap().span - 424.).abs() < 0.1);
                assert_eq!(counts.uploaded, 306_055);
                // All 114 oaks and 126 firs use coarse crowns at this span.
                let coarse = counts.uploaded - 114 * 68 - 126 * 14;
                assert_eq!(counts.camera, coarse);
                assert_eq!(counts.shadow, coarse);
                assert_eq!(*wide.get_or_insert(counts.uploaded), counts.uploaded);
            }
            7 => {
                assert!(
                    f.view.camera.unwrap().target[0] > 120.
                        && f.view.camera.unwrap().target[1] < -100.
                );
                assert_eq!(Some(counts.uploaded), wide);
                assert!(counts.camera * 20 < counts.uploaded);
                assert!(counts.shadow * 5 < counts.uploaded);
            }
            _ => assert_eq!(i, 1),
        }
    }
}

#[test]
#[ignore = "town recipe replay; requires a wgpu adapter"]
fn replace_and_restore_a_town_shift() {
    let mut driver = Driver::new(Some(Path::new("scenes/town.jsonl"))).unwrap();
    for (i, line) in include_str!("../../../tests/traces/town.jsonl")
        .lines()
        .enumerate()
    {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert_eq!(f.view.editor_error, None);
        match i {
            2 => {
                assert_eq!(f.view.recipe.unwrap().landscape, crate::Landscape::Meadow);
                assert_eq!(f.world.unwrap().sites.len(), 348);
            }
            3 => assert_eq!(f.world.unwrap().sites.len(), 45),
            5 => {
                assert_eq!(f.world.unwrap().sites.len(), 150);
                assert!(f.traffic.is_none());
            }
            12 => {
                assert_eq!(f.world.unwrap().sites.len(), 348);
                assert_eq!(f.traffic.unwrap().tick, 210);
                assert_eq!(f.traffic.unwrap().work.unwrap().assigned, 8192);
                assert!(f.view.camera.unwrap().span > 175.);
                // Base/first rooflines: 75 draws; shared members: 81.
                // One shared-part batch in each of three solid pages,
                // in camera and sun-shadow passes, adds six calls, not
                // one per building. This saves 311,712 initial geometry
                // bytes (4,403,904 -> 4,092,192); allow a round margin.
                assert!(f.view.stats.draw_calls <= 85, "{:?}", f.view.stats);
            }
            _ => {}
        }
    }
}

// Click and set see what a keyboard can reach: buttons and named sliders,
// never the selectable text beside them, and refuse a disabled control.
#[test]
fn only_focusable_widgets_are_controls() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (mut hinge, mut site) = (1.0f64, 2);
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let _ = ui.button("To mill");
        ui.add_enabled(false, egui::Button::new("Rotate"));
        ui.label("mill");
        ui.add(egui::Slider::new(&mut hinge, 0.0..=90.0).text("Hinge"));
        egui::ComboBox::from_label("Site")
            .selected_text(format!("plot{site}"))
            .show_ui(ui, |ui| ui.selectable_value(&mut site, 1, "plot1"));
    });
    out.textures_delta.clear();
    let found = controls(&ctx, out.platform_output.accesskit_update.take());
    let named = |label: &str| {
        let mut roles = found.iter().filter(|w| w.names.iter().any(|n| n == label));
        roles.next().map(|w| w.role)
    };
    assert_eq!(named("To mill"), Some(egui::Role::Button));
    assert_eq!(named("mill"), None);
    let labels = [("mill".to_owned(), [0., 0.])];
    let click = |label| resolve(&found, &labels, label, |w| !w.numeric());
    // The slider's row names the slider alone, not its number field too;
    // a dropdown answers to its row and to its current choice.
    let set = resolve(&found, &labels, "Hinge", Widget::numeric).unwrap();
    assert_eq!(set.role, egui::Role::Slider);
    assert_eq!(click("Site").unwrap().node, click("plot2").unwrap().node);
    assert!(click("To mill").is_ok());
    // Found as a button, but a player cannot press it.
    assert_eq!(named("Rotate"), Some(egui::Role::Button));
    assert!(click("Rotate").is_err());
    assert!(click("mill").is_err());
}
