use super::{Action, Driver};
#[cfg(not(debug_assertions))]
use super::{Event, Key, Mode, Modifiers, Viewer};

const RANGE: &str = include_str!("../../../scenes/range.jsonl");

fn survey_fixture(name: &str, scene: &str) -> (Driver, crate::Recipe, std::path::PathBuf) {
    survey_fixture_at_rate(name, scene, None)
}

fn survey_fixture_at_rate(
    name: &str,
    scene: &str,
    hz: Option<u32>,
) -> (Driver, crate::Recipe, std::path::PathBuf) {
    use std::{
        collections::HashMap,
        path::PathBuf,
        sync::{
            Arc, Mutex, OnceLock,
            atomic::{AtomicUsize, Ordering},
        },
    };
    type SurveyCache = Mutex<HashMap<String, Arc<OnceLock<(crate::Recipe, PathBuf)>>>>;
    static CACHE: OnceLock<SurveyCache> = OnceLock::new();
    static TEMPLATE: AtomicUsize = AtomicUsize::new(0);
    let entry = {
        let mut cache = CACHE.get_or_init(Default::default).lock().unwrap();
        Arc::clone(cache.entry(scene.to_owned()).or_default())
    };
    let (recipe, template) = entry.get_or_init(|| {
        let crate::Command::Generate { recipe } = serde_json::from_str(scene).unwrap() else {
            unreachable!()
        };
        let path = std::env::temp_dir().join(format!(
            "survey-tpl-{}-{}.sqlite",
            std::process::id(),
            TEMPLATE.fetch_add(1, Ordering::Relaxed)
        ));
        crate::regions::bake(recipe, &path).unwrap();
        (recipe, path)
    });
    let path = std::env::temp_dir().join(format!("survey-{}-{name}.sqlite", std::process::id()));
    std::fs::copy(template, &path).unwrap();
    let driver = match hz {
        Some(hz) => Driver::at_rate(Some(&path), hz).unwrap(),
        None => Driver::new(Some(&path)).unwrap(),
    };
    (driver, *recipe, path)
}

fn live_river(name: &str, hz: u32) -> (Driver, crate::Recipe, std::path::PathBuf) {
    static TEMPLATE: std::sync::OnceLock<(crate::Recipe, std::path::PathBuf)> =
        std::sync::OnceLock::new();
    let (recipe, template) = TEMPLATE.get_or_init(|| {
        let crate::Command::Generate { recipe } =
            serde_json::from_str(include_str!("../../../scenes/river.jsonl")).unwrap()
        else {
            unreachable!()
        };
        let path =
            std::env::temp_dir().join(format!("delivery-template-{}.sqlite", std::process::id()));
        crate::regions::bake_with_navigation(recipe, &path).unwrap();
        (recipe, path)
    });
    let path = std::env::temp_dir().join(format!("delivery-{}-{name}.sqlite", std::process::id()));
    std::fs::copy(template, &path).unwrap();
    (Driver::at_rate(Some(&path), hz).unwrap(), *recipe, path)
}

/// Everything there was of this good arrived. What is still on order then waits
/// for more of it to exist: none lies where it comes from, is on the way or
/// was lost, and whoever makes it has nothing left to make it from.
fn all_brought(t: &crate::traffic::Traffic, good: &str) -> bool {
    use crate::traffic::Does;
    let board = t.supply.as_ref().unwrap();
    let mut orders = (board.requests.iter())
        .filter(|r| r.demand.good == good)
        .peekable();
    let left = |site: &str| {
        let mut bins = board.stock.iter();
        bins.any(|b| b.site == site && b.good == good && b.units != 0)
    };
    let mut makers = (board.production.iter()).filter(|job| job.process.output.good == good);
    orders.peek().is_some()
        && orders.all(|r| {
            let waits = r.unclaimed == r.demand.units - r.delivered;
            r.delivered > 0 && waits && !left(&r.demand.from)
        })
        && makers.all(|job| matches!(job.does(&board.stock, &t.agents), Does::Lacks(_)))
        && t.census().supply.unwrap().lost == 0
}

// Scene switches park the simulation, not presentation time. Check the
// actual texture at its own clock, then compare both visits at phase zero.
fn still(driver: &mut Driver) -> Vec<u8> {
    use crate::viewer::controls::Stage;
    let v = &mut driver.viewer;
    let actual = v
        .renderer
        .readback(&v.surface.as_ref().unwrap().0.output)
        .unwrap();
    let s = match &v.mode {
        super::Mode::Survey(s) => s,
        super::Mode::Edit(w) => {
            let (camera, cutaway, _) = w.rendered.as_ref().unwrap();
            let target = v.renderer.target(camera.size);
            v.renderer.draw(
                w.geometry.as_ref().unwrap(),
                *camera,
                &target,
                cutaway.as_deref(),
                &w.last_frame,
            );
            assert!(
                actual == v.renderer.readback(&target.output).unwrap(),
                "resident scene differs from redraw"
            );
            return actual;
        }
    };
    let camera = s.displayed.unwrap();
    let target = v.renderer.target(camera.size);
    let mut frame = crate::render::Frame::default();
    s.live.cache.prepare_frame(&mut frame, camera);
    frame.effects = s.effects;
    let mut draw = |seconds| {
        frame.seconds = seconds;
        v.renderer
            .draw(s.live.cache.scene(), camera, &target, s.cutaway(), &frame);
        v.renderer.readback(&target.output).unwrap()
    };
    assert!(
        actual == draw(s.surface_seconds()),
        "streamed scene differs from redraw"
    );
    draw(0.)
}

fn key(side: i32, p: glam::DVec3) -> [i32; 2] {
    crate::regions::owner(side, glam::DVec2::new(p.x, p.z))
}

#[test]
#[ignore = "real live HUD, window input and streaming; requires a wgpu adapter"]
fn live_hud_keeps_the_view_and_delivery_while_choosing_an_action() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let first = driver.frame(Action::Settle {}).unwrap();
    let viewport = first.view.viewport;
    let label = |text: &str| Action::Click { label: text.into() };
    let paused = driver.frame(label("Pause  Space")).unwrap();
    assert!(!paused.view.playing);
    let tick = paused.traffic.unwrap().tick;
    for name in [
        "Step  N",
        "Scenario",
        "Clear…",
        "Keep playing",
        "View  F8",
        "Overlays",
        "Home",
    ] {
        let f = driver.frame(label(name)).unwrap();
        assert_eq!(f.view.viewport, viewport, "{name}");
        assert_eq!(f.traffic.unwrap().tick, tick + 1);
        assert!(f.view.labels.iter().any(|(s, _)| s == "Grain"));
        if name == "Clear…" {
            assert!(f.view.labels.iter().any(|(s, _)| s == "End delivery"));
        }
        if name == "Home" {
            assert_eq!(f.view.drawer, None);
        }
    }
}

#[test]
#[ignore = "whole-valley camera and places in the live valley; requires a wgpu adapter"]
fn live_places_reach_the_whole_valley_a_named_bridge_and_home() {
    let mut driver = Driver::at_rate(None, 60).unwrap();
    let ground = |d: &Driver, at: [f32; 2]| {
        let super::Mode::Survey(s) = &d.viewer.mode else {
            unreachable!()
        };
        let pixel = glam::dvec2(at[0].into(), f64::from(at[1] - d.viewport.min.y));
        s.live.cache.ground_pick(s.displayed.unwrap(), pixel)
    };
    let mut views = Vec::new();
    let mut hidden = Vec::new();
    let mut sent = [0.; 2];
    for line in include_str!("../../../tests/traces/live-wayfinding.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        let refused = line.contains("Lighthouse") || views.len() == 8;
        assert_eq!(f.view.editor_error.is_some(), refused, "{line}");
        let s = f.view.regions.unwrap();
        if line.contains("[-168,-184]") {
            sent = s.requested;
        }
        if f.view.png_base64.is_some() {
            assert!(s.covered && s.gpu_bytes < 32 << 20);
            views.push((f.view.camera.unwrap(), f.view.drawer));
            hidden.push((f.view.interface_hidden, f.view.selected == Some("plot1")));
        }
        // L lifts no roof while nothing on screen would show it.
        assert!(!f.view.interface_hidden || f.view.cutaway.is_none());
    }
    let [
        start,
        map,
        whole,
        bridge,
        gate,
        far,
        inland,
        edge,
        out,
        home,
        away,
        back,
        bare,
        again,
        wide,
    ] = views[..]
    else {
        panic!("{} captures", views.len())
    };
    assert_eq!(map.1, Some(crate::viewer::Drawer::Map));
    assert_eq!((home, whole.1, bridge.1), (start, None, None));
    // The wheel still turning over the list leaves the scene alone, and the
    // edge arrow leads back to the selection.
    assert_eq!(away.0.span, bridge.0.span);
    assert!(back.0.span < start.0.span && back.0.target != away.0.target);
    // A click with nothing on screen neither selects nor moves.
    assert_eq!(
        (back.0.target, bare.0.target),
        (bare.0.target, again.0.target)
    );
    assert_eq!(
        hidden[10..14],
        [(false, true), (false, true), (true, true), (false, true)]
    );
    assert!(out.0.span > whole.0.span && whole.0.span > 72. && whole.0.tilt > start.0.tilt);
    let super::Mode::Survey(s) = &driver.viewer.mode else {
        unreachable!()
    };
    // From furthest out a pin still selects what it names and says what is
    // closed, and no dot lies on a name.
    assert!(wide.0.span > whole.0.span);
    assert_eq!(s.live.roads.selected.as_deref(), Some("bridge"));
    let closed = |(text, _): &(String, _)| text == "Watch gate · closed";
    assert!(driver.labels.iter().any(closed));
    for (i, pin) in s.pinned().enumerate() {
        let dot = eframe::egui::Rect::from_center_size(pin.center(), eframe::egui::Vec2::splat(6.));
        assert!(!s.pinned().skip(i + 1).any(|r| r.intersects(dot)));
    }
    // The whole valley shows every building; the bridge fills its own view.
    for (id, at) in s.live.buildings() {
        let at = at.as_vec2();
        let p = whole.0.project(glam::vec3(at.x, 0., at.y));
        let size = whole.0.size.map(|n| n as f32);
        assert!(
            p.cmpgt(glam::Vec2::ZERO).all() && p.cmplt(size.into()).all(),
            "{id}"
        );
    }
    let mut decks = s.live.cache.decks().iter();
    let deck = decks.find(|d| !d.is_steps()).unwrap();
    let middle = deck.a.midpoint(deck.b).as_vec2();
    assert!(middle.distance(bridge.0.target.into()) < 1. && bridge.0.span < 72.);

    // A name on the map goes to its place, and a click beside the valley
    // goes straight to where the wide view rests.
    let (_, at) = s.live.gates().next().unwrap();
    assert!(at.as_vec2().distance(gate.0.target.into()) < 1. && gate.1.is_none());
    assert_eq!(far.0.target, sent);
    // At the land's edge a zoom gives up the pointer, not the land.
    assert!(
        inland.0.span < whole.0.span * 0.5,
        "inland={:?}, whole={:?}",
        inland.0,
        whole.0
    );
    assert!(
        edge.0.span > start.0.span,
        "edge={:?}, start={:?}",
        edge.0,
        start.0
    );
    for x in [inland, edge].iter().flat_map(|v| v.0.target) {
        assert!(x.abs() <= 192.);
    }

    // A zoom keeps the ground under the pointer, on a slope too.
    let home = Action::Control(crate::viewer::Control::Home {});
    driver.execute(home).unwrap();
    driver.execute(Action::Settle {}).unwrap();
    let at = [300., 160.];
    let before = ground(&driver, at).unwrap();
    driver.execute(Action::Scroll { at, delta: 300. }).unwrap();
    driver.execute(Action::Settle {}).unwrap();
    assert!(ground(&driver, at).unwrap().distance(before) < 0.5);

    // Pulling back widens step by step over loaded ground.
    let place = "Whole valley".into();
    driver
        .execute(Action::Control(crate::viewer::Control::GoTo { place }))
        .unwrap();
    let mut spans = vec![start.0.span * 0.5];
    for _ in 0..1200 {
        let f = driver.frame(Action::Advance { frames: 1 }).unwrap();
        let span = f.view.camera.unwrap().span;
        assert!(span >= *spans.last().unwrap() * 0.99);
        spans.push(span);
        if f.view.regions.unwrap().ready && span == whole.0.span {
            break;
        }
    }
    assert_eq!(*spans.last().unwrap(), whole.0.span);
    spans.dedup();
    assert!(spans.len() > 6, "{spans:?}");
}

#[test]
#[ignore = "map jump and a subsequent wheel turn; requires a wgpu adapter"]
fn live_map_jump_ends_its_own_wheel_turn() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    driver.execute(Action::Settle {}).unwrap();
    // The helper widens the map to reach this point. Send the next scene
    // turn at the same timestamp: streaming must not have to age it apart.
    driver
        .execute(Action::ClickMap { at: [-168., -184.] })
        .unwrap();
    driver
        .execute(Action::Control(crate::viewer::Control::GoTo {
            place: "Whole valley".into(),
        }))
        .unwrap();
    let super::Mode::Survey(s) = &driver.viewer.mode else {
        unreachable!()
    };
    let whole = s.navigation.goal();
    driver
        .execute(Action::Scroll {
            at: [250., 150.],
            delta: 600.,
        })
        .unwrap();
    let frame = driver.frame(Action::Settle {}).unwrap();
    let inland = frame.view.camera.unwrap();
    let regions = frame.view.regions.unwrap();
    assert!(regions.ready && regions.covered);
    assert!(
        inland.span < whole.span * 0.5,
        "inland={inland:?}, whole={whole:?}"
    );
}

#[test]
#[ignore = "live preview worker; requires a wgpu adapter"]
fn live_road_keeps_clicks_that_arrive_before_the_first_reply() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    driver.frame(Action::Settle {}).unwrap();
    driver
        .frame(Action::Click {
            label: "Draw road".into(),
        })
        .unwrap();
    let super::Mode::Survey(s) = &mut driver.viewer.mode else {
        unreachable!()
    };
    // Submit before another frame can poll the worker, even on a fast GPU.
    let stroke = [[136., 15.], [136., 19.], [125., 19.]];
    for point in stroke {
        s.live.aim_road(point, true, false).unwrap();
        assert!(s.live.roads.checking, "the click came after the reply");
        // The clicked point is still being checked at the old width.
        s.live.aim_width(None, 1.2).unwrap();
    }
    let f = driver.frame(Action::Settle {}).unwrap();
    assert_eq!(
        f.view.roads.unwrap().draft.as_deref(),
        Some(stroke.as_slice())
    );
    let enter = r#"{"op":"key","key":"Enter"}"#;
    driver.frame(serde_json::from_str(enter).unwrap()).unwrap();
    let f = driver.frame(Action::Settle {}).unwrap();
    assert_eq!(f.view.roads.unwrap().lines["road1"].width(), 1.2);
}

#[test]
#[ignore = "built-in live valley and parked terrace; requires a wgpu adapter"]
fn scene_switch_parks_the_delivery_and_restores_the_same_valley() {
    use crate::viewer::BuiltinScene::{Terrace, Valley};
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let mut shot = 0;
    let mut parked = None;
    let mut scene = None;
    for line in include_str!("../../../tests/traces/live-valley.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none());
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        if matches!(shot, 3 | 6) {
            assert_eq!(f.view.scene, Some(Terrace));
            assert_eq!(f.view.cutaway, Some("bakery"));
            assert_eq!(f.world.unwrap().environment.minute(), 1020);
            continue;
        }
        let t = f.traffic.unwrap();
        let s = f.view.regions.unwrap();
        assert_eq!(f.view.scene, Some(Valley));
        assert!(f.view.playing && s.ready && s.covered);
        assert!(!s.pins.is_empty() && s.pins.iter().all(|key| s.resident.contains(key)));
        let at = t.agents[0].position.unwrap();
        if shot == 1 {
            carriers(t);
            continue;
        }
        let fit = f.view.roads.unwrap().last_refit.as_ref().unwrap();
        assert_eq!(fit.door, crate::Side::South);
        let state = (
            t.tick,
            at,
            s.resident.clone(),
            s.pins.clone(),
            s.published,
            s.evicted,
        );
        let pixels = still(&mut driver);
        if matches!(shot, 2 | 5) {
            let now = state.0;
            if let Some((tick, before, _, _, _, _)) = parked.replace(state) {
                assert!(now > tick && now <= tick + u64::from(crate::TICK_HZ));
                assert_ne!(before, at);
            }
            scene = Some(pixels);
        } else {
            assert_eq!(parked.as_ref(), Some(&state));
            assert!(
                scene.as_ref() == Some(&pixels),
                "wrong or stale scene after return"
            );
        }
    }
    assert_eq!(shot, 7);
}

#[test]
#[ignore = "lamplight in the live valley; requires a wgpu adapter"]
fn live_lamps_light_the_town_and_the_bridge_by_night_only() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let mut shots = Vec::new();
    for line in include_str!("../../../tests/traces/live-lamps.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        let lamps = f.view.stats.lamps;
        let v = &driver.viewer;
        let pixels = v
            .renderer
            .readback(&v.surface.as_ref().unwrap().0.output)
            .unwrap();
        let green: Vec<_> = pixels.iter().skip(1).step_by(4).copied().collect();
        shots.push((lamps, green));
    }
    let [noon, town, dark, bridge, dark_bridge] = shots.try_into().ok().unwrap();
    // Only hearths burn by day.
    assert!(noon.0.burning * 4 < town.0.burning, "{:?}", noon.0);
    for (lamps, _) in [&dark, &dark_bridge] {
        assert_eq!((lamps.burning, lamps.drawn), (0, 0));
    }
    for ((lit, on), (_, off), least) in [(town, dark, 30), (bridge, dark_bridge, 2)] {
        assert!((least..=lit.budget).contains(&lit.drawn), "{lit:?}");
        // No spot drops a light, which would show as a straight edge.
        assert!(lit.crowd <= 32, "{lit:?}");
        // Pools of light with the night left between them.
        let pools = on.iter().zip(&off).filter(|(a, b)| **a > **b + 20).count();
        let share = pools as f32 / on.len() as f32;
        println!("{lit:?}: {share} of the picture");
        assert!((0.005..0.6).contains(&share), "{share}");
    }
}

#[test]
#[ignore = "rain in the live valley; requires a wgpu adapter"]
fn live_rain_wets_the_open_ground_and_a_room_only_once_its_roof_is_broken() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let mut act = |line: &str| {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        f.view.png_base64.is_some().then(|| {
            let v = &driver.viewer;
            let output = &v.surface.as_ref().unwrap().0.output;
            v.renderer.readback(output).unwrap()
        })
    };
    // House 5 from close by, its roof lifted, under a sky that stays grey.
    for line in [
        r#"{"op":"key","key":"P"}"#,
        r#"{"op":"control","control":"set_day_length","minutes":null}"#,
        r#"{"op":"control","control":"set_time","minute":720}"#,
        r#"{"op":"control","control":"hold","quantity":"cloud","value":100}"#,
        r#"{"op":"control","control":"hold","quantity":"rain","value":0}"#,
        r#"{"op":"control","control":"go_to","place":"House 5"}"#,
        r#"{"op":"settle"}"#,
        r#"{"op":"scroll","at":[580,370],"delta":200}"#,
        r#"{"op":"control","control":"cutaway","id":"plot8"}"#,
    ] {
        act(line);
    }
    // The shares of the scene and of the table in the front of the room that
    // are darker for being wet.
    const WIDE: usize = 1160;
    let dry_and_wet = |act: &mut dyn FnMut(&str) -> Option<Vec<u8>>| {
        [0, 100].map(|wet| {
            act(&format!(
                r#"{{"op":"control","control":"hold","quantity":"wet","value":{wet}}}"#
            ));
            act(r#"{"op":"settle"}"#);
            act(r#"{"op":"capture"}"#).unwrap()
        })
    };
    let darkened = |act: &mut dyn FnMut(&str) -> Option<Vec<u8>>| {
        let [dry, wet] = dry_and_wet(act);
        let darker = |x: usize, y: usize| {
            let at = (y * WIDE + x) * 4 + 1;
            wet[at].saturating_add(6) < dry[at]
        };
        let share = |xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| {
            let all = xs.len() * ys.len();
            let dark = ys.flat_map(|y| xs.clone().map(move |x| (x, y)));
            dark.filter(|&(x, y)| darker(x, y)).count() as f32 / all as f32
        };
        (
            share(0..WIDE, 0..dry.len() / 4 / WIDE),
            share(552..628, 260..284),
        )
    };
    let whole = darkened(&mut act);
    act(r#"{"op":"control","control":"break","id":"plot8","part":"roof_front"}"#);
    act(r#"{"op":"settle"}"#);
    let broken = darkened(&mut act);
    println!("whole {whole:?}, broken {broken:?}");
    assert!(whole.0 > 0.2 && whole.1 < 0.02, "{whole:?}");
    assert!(broken.1 > 0.3, "{broken:?}");
    // By night the lamps show in the wet stone: at the stairs some of it is
    // much brighter than dry, though the most is darker.
    for line in [
        r#"{"op":"control","control":"set_time","minute":1140}"#,
        r#"{"op":"control","control":"go_to","place":"Stairs"}"#,
    ] {
        act(line);
    }
    let [dry, wet] = dry_and_wet(&mut act);
    let pixels = || dry.chunks(4).zip(wet.chunks(4));
    let mirrors = pixels()
        .filter(|(d, w)| w[1] > d[1].saturating_add(25))
        .count();
    let darker = pixels().filter(|(d, w)| w[1] < d[1]).count();
    println!("{mirrors} mirror, {darker} darker of {}", pixels().count());
    assert!(mirrors > 1500 && darker > 10 * mirrors);
}

#[test]
#[ignore = "wind in the live valley; requires a wgpu adapter"]
fn live_wind_moves_the_picture_and_a_calm_leaves_only_the_smoke_of_lit_hearths() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let mut act = |line: &str| {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        let v = &driver.viewer;
        let output = &v.surface.as_ref().unwrap().0.output;
        v.renderer.readback(output).unwrap()
    };
    for line in [
        r#"{"op":"key","key":"P"}"#,
        r#"{"op":"control","control":"set_day_length","minutes":null}"#,
        r#"{"op":"control","control":"set_time","minute":720}"#,
        r#"{"op":"control","control":"go_to","place":"House 5"}"#,
        r#"{"op":"settle"}"#,
    ] {
        act(line);
    }
    // The share of the paused picture that differs between two moments. A
    // capture at either is the tick's own picture.
    let mut moved = |wind: u32, minute: u32| {
        act(&format!(
            r#"{{"op":"control","control":"hold","quantity":"wind","value":{wind}}}"#
        ));
        act(&format!(
            r#"{{"op":"control","control":"set_time","minute":{minute}}}"#
        ));
        act(r#"{"op":"settle"}"#);
        let [(a, held), (b, still)] = [0, 1].map(|_| {
            let shown = act(r#"{"op":"advance","frames":6}"#);
            (shown, act(r#"{"op":"capture"}"#))
        });
        assert!(held == still, "two captures of one tick differ");
        let pairs = a.chunks(4).zip(b.chunks(4));
        let changed = pairs.filter(|(a, b)| a[1].abs_diff(b[1]) > 2).count();
        changed as f32 / (a.len() / 4) as f32
    };
    let [calm, smoke, wind] = [moved(0, 120), moved(0, 720), moved(100, 720)];
    println!("calm {calm}, smoke {smoke}, wind {wind}");
    assert!(calm < 0.002, "{calm}");
    assert!((0.002..0.1).contains(&smoke), "{smoke}");
    assert!(wind > 0.1, "{wind}");
}

#[test]
#[ignore = "built-in live valley and a save; requires a wgpu adapter"]
fn a_loading_save_holds_the_valley_until_it_lands_or_is_cancelled() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let act = |line: &str| serde_json::from_str::<Action>(line).unwrap();
    let load = r#"{"op":"control","control":"load","slot":"slot1"}"#;
    let turn = r#"{"op":"control","control":"turn_site","id":"plot6","turn":30}"#;
    let cancel = r#"{"op":"control","control":"cancel_wait"}"#;
    for line in [
        r#"{"op":"wait_for","until":{"state":"carrying","units":2},"max_frames":800}"#,
        r#"{"op":"control","control":"hold","quantity":"mist","value":150}"#,
    ] {
        driver.frame(act(line)).unwrap();
    }
    // The save is written with a script in force, and keeps the clock.
    let save = r#"{"op":"control","control":"save","slot":"slot1"}"#;
    let built_in = r#"{"op":"control","control":"apply_script","script":"built_in"}"#;
    if let crate::viewer::Mode::Survey(s) = &mut driver.viewer.mode {
        let script = crate::dispatch::Draft::shipped("one_carrier");
        s.live.cache.apply_rule(script);
    }
    let f = driver.frame(act(save)).unwrap();
    assert!(f.view.editor_error.is_none());
    let clock = |driver: &Driver| driver.viewer.mode.shown().environment();
    let saved = clock(&driver);
    assert!(saved.progresses());
    for line in [
        r#"{"op":"control","control":"set_time","minute":1320}"#,
        r#"{"op":"control","control":"set_day_length","minutes":null}"#,
        r#"{"op":"control","control":"hold","quantity":"mist","value":null}"#,
        turn,
        r#"{"op":"settle"}"#,
        r#"{"op":"key","key":"F4"}"#,
    ] {
        driver.frame(act(line)).unwrap();
    }
    let state = |driver: &mut Driver| {
        let f = driver.frame(Action::Observe {}).unwrap();
        let phase = f.view.valley.as_ref().unwrap()["phase"].to_string();
        let edits = f.view.roads.unwrap().undo_depth;
        (f.traffic.unwrap().tick, edits, phase)
    };
    // Accepting it is the last thing the valley does.
    driver.frame(act(load)).unwrap();
    let held = state(&mut driver);
    let night = clock(&driver);
    assert_eq!(held.1, 1);
    for line in [
        turn,
        r#"{"op":"control","control":"break","id":"watch-gate1","part":"leaf_a"}"#,
        r#"{"op":"control","control":"save","slot":"slot2"}"#,
        r#"{"op":"control","control":"set_time","minute":600}"#,
        r#"{"op":"control","control":"set_day_length","minutes":60}"#,
        r#"{"op":"control","control":"hold","quantity":"haze","value":300}"#,
        built_in,
        r#"{"op":"stage_valley","rainfall_mm_day":10}"#,
        r#"{"op":"click","label":"Preview valley"}"#,
        r#"{"op":"scene","scene":"terrace"}"#,
    ] {
        assert!(driver.frame(act(line)).is_err(), "{line}");
    }
    driver.frame(act(r#"{"op":"key","key":"Ctrl+Z"}"#)).unwrap();
    driver.frame(act(r#"{"op":"advance","frames":3}"#)).unwrap();
    assert!(driver.viewer.gate().is_err(), "loaded too soon to tell");
    assert_eq!(state(&mut driver), held);
    assert_eq!(clock(&driver), night);

    // Cancelled, the valley goes on from there and takes edits again.
    driver.frame(act(cancel)).unwrap();
    driver.viewer.gate().unwrap();
    driver.frame(act(r#"{"op":"advance","frames":5}"#)).unwrap();
    let on = state(&mut driver);
    assert!(on.0 > held.0 && on.0 <= held.0 + 60 && on.1 == 1, "{on:?}");
    let f = driver.frame(act(cancel)).unwrap();
    assert!(f.view.editor_error.is_some(), "nothing was left to cancel");
    driver.frame(act(load)).unwrap();
    driver.frame(act(r#"{"op":"key","key":"Escape"}"#)).unwrap();
    driver.viewer.gate().unwrap();

    driver.frame(act(load)).unwrap();
    let f = driver.frame(Action::Settle {}).unwrap();
    assert!(!f.view.playing && f.view.editor_error.is_none());
    let landed = state(&mut driver);
    assert!(landed.0 < held.0 && landed.1 == 0, "{landed:?}");
    assert_eq!(clock(&driver), saved);
}

#[test]
#[ignore = "a loaded save's streamed picture; requires a wgpu adapter"]
fn capture_waits_for_a_loading_saves_streamed_picture() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    for line in [
        r#"{"op":"control","control":"set_day_length","minutes":null}"#,
        r#"{"op":"control","control":"set_time","minute":720}"#,
        r#"{"op":"control","control":"save","slot":"slot1"}"#,
        r#"{"op":"control","control":"set_time","minute":1320}"#,
        r#"{"op":"control","control":"load","slot":"slot1"}"#,
    ] {
        driver.frame(serde_json::from_str(line).unwrap()).unwrap();
    }
    // At the same tick, an off-tick repaint cannot hide a stale night picture.
    let f = driver.frame(Action::Capture {}).unwrap();
    assert!(f.view.editor_error.is_none() && !f.view.playing);
    assert_eq!(f.view.minute, 720);
    assert!(f.view.regions.unwrap().ready);
    let picture = |driver: &Driver| {
        let v = &driver.viewer;
        v.renderer
            .readback(&v.surface.as_ref().unwrap().0.output)
            .unwrap()
    };
    let loaded = picture(&driver);
    driver.frame(Action::Settle {}).unwrap();
    driver.frame(Action::Capture {}).unwrap();
    assert!(loaded == picture(&driver), "capture kept the old scene");
}

#[test]
#[ignore = "built-in live valley and kit comparisons; requires a wgpu adapter"]
fn kit_comparisons_name_every_kit_take_no_edit_and_return_to_the_same_tick() {
    use crate::viewer::BuiltinScene::{Barriers, Buildings, Crossings, Valley};
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let mut shots = Vec::new();
    let mut refused = 0;
    let mut last = None;
    for line in include_str!("../../../tests/traces/live-scenes.jsonl").lines() {
        let edit = ["Draw road", "lay_wall"].iter().any(|t| line.contains(t));
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert_eq!(f.view.editor_error.is_some(), edit, "{line}");
        refused += usize::from(edit);
        last = f.view.scene;
        if f.view.png_base64.is_none() {
            continue;
        }
        let scene = f.view.scene.unwrap();
        let tick = f.traffic.map(|t| t.tick);
        let target = f.view.camera.unwrap().target;
        let crate::viewer::Mode::Survey(s) = &driver.viewer.mode else {
            panic!("a comparison is a live view")
        };
        let pins = s.pinned().count();
        shots.push((scene, tick, pins, still(&mut driver), target));
    }
    assert_eq!(refused, 2);
    let [left, noon, dusk, walls, crossings, back, later] = &shots[..] else {
        panic!("{} captures", shots.len())
    };
    for (shot, scene, least) in [
        (noon, Buildings, crate::Archetype::all().len()),
        (dusk, Buildings, crate::Archetype::all().len()),
        (walls, Barriers, crate::barrier::kit_names().count()),
        (crossings, Crossings, crate::DeckPlan::variants().count()),
    ] {
        assert_eq!((shot.0, shot.1), (scene, None));
        assert!(shot.2 >= least, "{scene:?} names {} kits", shot.2);
    }
    assert!(noon.3 != dusk.3, "dusk changed nothing");
    assert_eq!((left.0, back.0), (Valley, Valley));
    assert_eq!(
        left.4, back.4,
        "the valley's camera moved while it was parked"
    );
    assert_eq!(last, Some(Valley), "the Terrace's typed menu leads back");
    assert!(back.1.is_some() && back.1 >= left.1 && back.1 <= left.1.map(|t| t + 60));
    assert!(later.1 > back.1, "the delivery did not carry on");
}

#[test]
#[ignore = "built-in live valley and parked terrace; requires a wgpu adapter"]
fn clock_and_roof_controls_drive_the_valley_and_the_terrace_alike() {
    use crate::viewer::BuiltinScene::{Terrace, Valley};
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let mut shots = Vec::new();
    let mut focused = std::collections::HashMap::new();
    let mut environment = None;
    for line in include_str!("../../../tests/traces/live-controls.jsonl").lines() {
        let action = serde_json::from_str(line).unwrap();
        let focus = match &action {
            Action::Control(crate::viewer::Control::Focus { id }) => Some(id.clone()),
            _ => None,
        };
        let f = driver.frame(action).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if let Some(id) = focus {
            focused.insert(f.view.scene, id);
        }
        if f.view.png_base64.is_none() {
            continue;
        }
        let tick = f.traffic.map(|t| t.tick);
        environment = Some(serde_json::to_value(&f.view.environment).unwrap());
        let view = (
            f.view.scene,
            f.view.minute,
            f.view.cutaway.map(str::to_owned),
        );
        let target = f.view.camera.unwrap().target;
        let focus = focused.get(&f.view.scene).cloned();
        let rows: Vec<_> = f.view.labels.iter().map(|(text, _)| text.clone()).collect();
        let v = &driver.viewer;
        // Focus put each scene's own camera on its site. In the valley the
        // Details on the selection card shows the site's kind and
        // its bakery work.
        if let Some(id) = focus {
            let centre = v.mode.shown().site(&id).unwrap().center.as_vec2();
            assert!(glam::Vec2::from(target).abs_diff_eq(centre, 0.01), "{id}");
            if view.0 == Some(Valley) {
                let parts: Vec<_> = rows.iter().flat_map(|r| r.split(" · ")).collect();
                let row = |p: &str| parts.iter().any(|s| s.starts_with(p));
                assert!(row("Building") && row("bread "), "{rows:?}");
            }
        }
        let pixels = still(&mut driver);
        shots.push((view, tick, pixels));
    }
    // The clock ran on with the delivery and took all but the mist along.
    let (view, tick, _) = shots.pop().unwrap();
    assert!(view.1 > 1000 && tick > shots.last().unwrap().1, "{view:?}");
    let now = &environment.unwrap()["quantities"];
    assert_eq!(now["mist"], serde_json::json!({"value":150,"held":true}));
    assert!(now["sun"]["value"].as_u64().unwrap() < 80 && now["sun"]["held"] == false);
    let lifted = Some("plot3".to_owned());
    let views: Vec<_> = shots.iter().map(|(view, ..)| view.clone()).collect();
    assert_eq!(
        views,
        [
            (Some(Valley), 1020, lifted.clone()),
            // Each scene keeps its own clock and roof.
            (Some(Terrace), 720, None),
            (Some(Terrace), 1320, Some("bakery".into())),
            (Some(Valley), 1020, lifted),
            (Some(Valley), 1020, None),
            (Some(Valley), 720, None),
        ]
    );
    // Returning restores the same valley picture at the same tick; the
    // lowered roof and the noon light each change it.
    let [dusk, _, _, back, lowered, noon] = &shots[..] else {
        unreachable!()
    };
    assert!(dusk.1.is_some() && dusk.1 == back.1 && back.1 == lowered.1);
    assert!(dusk.2 == back.2, "wrong or stale valley after return");
    assert!(back.2 != lowered.2, "lowering the roof changed nothing");
    assert!(lowered.2 != noon.2, "noon light changed nothing");
}

#[test]
#[ignore = "streamed delivery and rendered carriers; requires a wgpu adapter"]
fn streamed_delivery_crosses_the_seam_while_the_camera_is_away() {
    let (mut driver, recipe, path) = live_river("grain", 4);
    let mut shot = 0;
    let mut home = [0.; 2];
    let mut origin = [0; 2];
    for line in include_str!("../../../tests/traces/streamed-delivery.jsonl").lines() {
        let frame = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(frame.world.is_none() && frame.view.editor_error.is_none());
        if frame.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let s = frame.view.regions.unwrap();
        let t = frame.traffic.unwrap();
        let cargo = t.census().supply.unwrap();
        assert!(s.covered && s.ready && s.pins.iter().all(|key| s.resident.contains(key)));
        match shot {
            1 => {
                home = s.requested;
                origin = key(s.side, t.agents[0].position.unwrap());
                assert_eq!(cargo.carried, 2);
                assert!(frame.view.stats.dynamic_upload_bytes > 0);
            }
            2 => {
                assert!(s.evicted > 0 && s.requested != home);
                let a = key(s.side, t.agents[0].position.unwrap());
                let b = key(s.side, t.agents[1].position.unwrap());
                assert!(a != b && s.pins.contains(&a) && s.pins.contains(&b));
            }
            3 => {
                assert!(!s.resident.contains(&origin));
                assert!(s.pins.contains(&key(s.side, t.agents[0].position.unwrap())));
            }
            4 => {
                assert_eq!(s.requested, home);
                assert_eq!(cargo.carried, 2);
                // Compare the actual scene texture to the same agents on a
                // full terrain oracle, not the sidebar or just the clock.
                let camera = frame.view.camera.unwrap();
                let world = recipe.build().unwrap();
                let mut poses = crate::render::Frame::default();
                t.poses(&world, &mut poses, camera, 0.);
                assert_eq!(poses.len(), 2);
                check_scene(&mut driver, &world, camera, poses);
            }
            5 => assert_eq!((cargo.delivered, t.census().returning), (2, 2)),
            6 => {
                assert!(frame.view.playing && s.pins.is_empty());
                assert_eq!(t.status, crate::traffic::TrafficStatus::Complete);
                let (_, target) = t.supply.as_ref().unwrap().bins(0);
                assert_eq!((target.site.as_str(), target.units), ("plot2", 2));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 6);
    drop(driver);
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "streamed production, fuel restock and cross-seam delivery; requires a wgpu adapter"]
fn bread_keeps_working_off_camera_even_with_every_carrier_home() {
    use crate::traffic::TrafficStatus;
    let (mut driver, _, path) = live_river("bread", 10);
    let mut shot = 0;
    let mut home = [0.; 2];
    for line in include_str!("../../../tests/traces/streamed-production.jsonl").lines() {
        let frame = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(frame.world.is_none() && frame.view.editor_error.is_none());
        if frame.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let s = frame.view.regions.unwrap();
        let t = frame.traffic.unwrap();
        let board = t.supply.as_ref().unwrap();
        let cargo = t.census().supply.unwrap();
        assert!(s.covered && s.ready && s.pins.iter().all(|key| s.resident.contains(key)));
        match shot {
            1 => {
                home = s.requested;
                assert_eq!((cargo.carried, cargo.idle), (2, carriers(t) - 2));
            }
            2 => {
                assert!(s.requested != home && s.evicted > 0);
                assert!(board.production[0].batch.is_some() && !s.pins.is_empty());
            }
            3 => assert_eq!((board.production[0].finished, cargo.carried), (1, 1)),
            4 => assert_eq!((board.production[1].finished, cargo.carried), (1, 2)),
            5 => {
                assert_eq!(t.status, TrafficStatus::Shortage);
                assert_eq!(board.requests[2].delivered, 2);
            }
            6 => {
                // Only the refuelled bakery can be keeping this region loaded.
                assert!(s.requested != home && board.production[1].batch.is_some());
                assert_eq!(cargo.idle, carriers(t));
                assert_eq!(s.pins.len(), 1);
            }
            7 => {
                assert_eq!(cargo.carried, 2);
                assert!(s.requested != home);
                let mut bread = t
                    .agents
                    .iter()
                    .filter(|a| a.lane == Some(2))
                    .filter_map(|a| a.position);
                let a = key(s.side, bread.next().unwrap());
                let b = key(s.side, bread.next().unwrap());
                assert!(a != b && s.pins.contains(&a) && s.pins.contains(&b));
            }
            8 => {
                assert_eq!(s.requested, home);
                assert!(frame.view.stats.dynamic_upload_bytes > 0);
            }
            9 => {
                let bread = &board.requests[2];
                assert_eq!(
                    (bread.demand.to.as_str(), bread.demand.good.as_str()),
                    ("plot1", "bread")
                );
                // All that can be baked is, and more houses want it.
                assert_eq!((t.status, bread.delivered), (TrafficStatus::Shortage, 4));
                assert!(s.pins.is_empty() && frame.view.playing);
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 9);
    drop(driver);
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "default launch, streamed production while the camera is away; requires a wgpu adapter"]
fn default_valley_finishes_the_bread_order_with_the_camera_away() {
    use crate::traffic::TrafficStatus::{Running, Shortage};
    let mut home = None;
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let ticks_per_frame = u64::from(crate::TICK_HZ / 10);
    let (mut shot, mut last) = (0, None);
    let (mut bakery_pinned, mut bread_crossed) = (false, false);
    for line in include_str!("../../../tests/traces/live-away.jsonl").lines() {
        let action = serde_json::from_str(line).unwrap();
        let f = driver.frame(action).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        let (Some(t), Some(s)) = (f.traffic, f.view.regions) else {
            continue;
        };
        let board = t.supply.as_ref().unwrap();
        let cargo = t.census().supply.unwrap();
        // The viewer never writes the package and never loses a carrier.
        assert_eq!(s.revision, 0);
        let carriers = carriers(t);
        let launch = *home.get_or_insert(s.requested);
        let away = glam::Vec2::from(s.requested).distance(launch.into()) > 120.;
        let bread: Vec<_> = t
            .agents
            .iter()
            .filter(|a| a.lane == Some(2))
            .map(|a| a.position.map(|p| key(s.side, p)))
            .collect();
        if away && line.contains("observe") {
            // With every carrier home, the working bakery alone keeps its
            // region loaded.
            bakery_pinned |= cargo.idle == carriers
                && board.production[1].batch.is_some()
                && s.pins.len() == 1
                && s.resident.contains(&s.pins[0]);
            if let Some((frame, tick, status, before)) =
                last.replace((f.view.frame, t.tick, t.status, bread.clone()))
            {
                // Streaming never pauses the clock: each running step is whole.
                if status == Running && t.status == Running {
                    assert_eq!(
                        t.tick,
                        tick + (f.view.frame - frame) * ticks_per_frame,
                        "{line}"
                    );
                }
                // A loaf carrier changes region between two off-camera steps.
                bread_crossed |= before
                    .iter()
                    .zip(&bread)
                    .any(|(a, b)| a.zip(*b).is_some_and(|(a, b)| a != b));
            }
        }
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        assert!(s.covered && s.ready && s.pins.iter().all(|k| s.resident.contains(k)));
        let bread = &board.requests[2];
        match shot {
            1 => {
                assert!(!away && f.view.playing && !s.pins.is_empty());
                assert!(f.view.turning_pieces > 0);
                assert!(f.view.roads.unwrap().gates.values().any(|closed| !closed));
            }
            2 => assert!(away && s.evicted > 0 && t.status == Running),
            3 => assert_eq!((away, t.status, bread.delivered), (true, Shortage, 2)),
            4 => {
                assert!(away && bakery_pinned && bread_crossed);
                assert_eq!(
                    (bread.demand.to.as_str(), bread.demand.good.as_str()),
                    ("plot1", "bread")
                );
                assert_eq!((t.status, bread.delivered), (Shortage, 4));
            }
            5 => assert_eq!(
                (s.requested, t.status, bread.delivered),
                (launch, Shortage, 4)
            ),
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 5);
}

#[test]
#[ignore = "streamed deck, feet and live closure; requires a wgpu adapter"]
fn streamed_bridge_carries_flour_and_lets_whoever_is_on_it_over() {
    use glam::Vec3Swizzles;
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/streamed-bridge.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let t = f.traffic.unwrap();
        match shot {
            1 | 3 => {
                let world = river();
                let (agent, good) = if shot == 1 {
                    (2, "flour")
                } else {
                    (4, "bread")
                };
                let carrier = &t.agents[agent];
                assert_eq!(
                    t.supply
                        .as_ref()
                        .unwrap()
                        .bins(carrier.lane.unwrap())
                        .1
                        .good,
                    good
                );
                let p = carrier.position.unwrap();
                let water = world.water(p.xz());
                assert!(water.discharge_lps > 0. && p.y > water.surface_elevation.unwrap());
                let camera = f.view.camera.unwrap();
                let mut poses = crate::render::Frame::default();
                t.poses(&world, &mut poses, camera, 0.);
                assert!(poses.len() > 0);
                check_scene(&mut driver, &world, camera, poses);
            }
            2 | 4 | 5 => {
                let edit = f.view.roads.unwrap().last_edit.as_ref().unwrap();
                assert!(f.view.playing && edit.id == "bridge");
                assert_eq!(edit.closed, shot != 5);
                assert!(edit.stranded.is_empty());
                assert_eq!(edit.past_fork.is_empty(), shot != 2);
            }
            6 => {
                assert_eq!(t.status, crate::traffic::TrafficStatus::Complete);
                assert_eq!(t.supply.as_ref().unwrap().bins(0).1.units, 2);
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 6);
}

#[test]
#[ignore = "streamed terrace, cart and feet; requires a wgpu adapter"]
fn streamed_terrace_sends_the_cart_round_and_walkers_up_the_steps() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/live-terrace.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let t = f.traffic.unwrap();
        let at = t.agents[0].position.unwrap();
        let census = t.census();
        let super::Mode::Survey(s) = &driver.viewer.mode else {
            unreachable!()
        };
        let p = glam::DVec2::new(at.x, at.z);
        let on = |id| crate::routes::closest(p, &s.live.roads.lines[id]).distance(p) < 0.25;
        if shot == 1 {
            assert!(census.supply.unwrap().carried > 0);
            assert!(on("ramp") && !on("stairs"));
        } else {
            assert!(census.returning > 0 && census.supply.unwrap().delivered > 0);
            assert!(on("stairs") && !on("ramp") && s.live.cache.on_deck(p));
        }
    }
    assert_eq!(shot, 2);
}

#[test]
#[ignore = "a bakery turned to a slanted lane; requires a wgpu adapter"]
fn live_bakery_turns_to_a_slanted_lane_and_still_bakes_and_sends_bread() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/live-turned.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let roads = f.view.roads.unwrap();
        let turned = roads.last_refit.as_ref().map(|fit| fit.turn);
        let ghost = roads.preview.as_ref().and_then(|p| p.plan.as_ref());
        match shot {
            1 => assert_eq!(ghost.unwrap().turn, 15.),
            // The west door looks across the lane, 28.6 degrees off the grid.
            2 => assert_eq!(turned, Some(28.6 - 90.)),
            // Over the lane the door turns round to face it again, and
            // the player can turn the building back to the grid.
            3 => {
                assert_eq!(ghost.unwrap().turn, 28.6 + 90.);
                assert!(roads.preview.as_ref().unwrap().refusal.is_none());
            }
            4 => assert_eq!(ghost.unwrap().turn, 0.),
            5 => {
                let board = f.traffic.unwrap().supply.as_ref().unwrap();
                for good in ["flour", "bread"] {
                    let order = board.requests.iter().find(|r| r.demand.good == good);
                    assert_eq!(order.unwrap().delivered, 2, "{good}");
                }
            }
            _ => assert_eq!(roads.undone.as_deref(), Some("plot3")),
        }
    }
    assert_eq!(shot, 6);
}

#[test]
#[ignore = "stone and timber crossings over a seam; requires a wgpu adapter"]
fn live_crossing_is_drawn_carries_bread_and_waits_for_its_carrier_to_be_undone() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/live-crossings.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let refused = f.view.editor_error.is_some();
        assert_eq!(refused, shot == 6, "{:?}", f.view.editor_error);
        let s = f.view.regions.unwrap();
        assert!(s.covered && s.ready);
        let roads = f.view.roads.unwrap();
        let aim = roads.road_preview.as_ref();
        let kit = |id| match roads.lines.get(id) {
            Some(crate::Road::Native {
                deck: Some(plan), ..
            }) => Some(plan.kit.as_str()),
            _ => None,
        };
        assert_eq!(kit("bridge"), Some("arch"));
        assert_eq!(kit("road1"), matches!(shot, 5 | 6).then_some("timber"));
        match shot {
            // A second road cannot take the standing bridge for its own.
            2 => {
                let no = aim.unwrap().refusal.as_ref().unwrap();
                assert!(no.contains("in the deck of road bridge"), "{no}");
            }
            // Out over the river there is no bank to land on yet.
            3 => assert!(aim.unwrap().refusal.is_some()),
            4 => {
                let aim = aim.unwrap();
                assert!(aim.refusal.is_none());
                assert_eq!(aim.crossing.as_ref().unwrap().kit, "timber");
            }
            7 => assert_eq!(roads.undone.as_deref(), Some("road1")),
            _ => {}
        }
    }
    assert_eq!(shot, 7);
}

fn assert_entry(at: glam::DVec3, door: glam::DVec2, outside: glam::DVec2) {
    let v = outside - door;
    let u = glam::DVec2::new(at.x, at.z) - door;
    let t = u.dot(v) / v.length_squared();
    assert!((0. ..1.).contains(&t) && (u - t * v).length() < 0.1);
}

/// How many carry in this delivery. They and the workers its processes ask
/// for all have a seat and a name.
fn carriers(t: &crate::traffic::Traffic) -> usize {
    let crews = t.crews();
    let carry = (crews.iter().filter(|(job, _)| job.makes.is_none())).map(|(_, n)| *n);
    let work = (t.supply.iter().flat_map(|board| &board.production)).map(|j| j.process.workers);
    let carry = usize::from(carry.sum::<u16>());
    let seats = t.agents.iter().filter(|a| a.lane.is_some()).count();
    assert_eq!(seats, carry + usize::from(work.sum::<u16>()));
    assert!(carry > 0 && t.agents.iter().all(|a| a.person.is_some()));
    carry
}

/// The land and buildings of the default valley, all of it in memory.
fn river() -> crate::World {
    let line = include_str!("../../../scenes/river.jsonl");
    let crate::Command::Generate { recipe } = serde_json::from_str(line).unwrap() else {
        unreachable!()
    };
    recipe.build().unwrap()
}

fn check_scene(
    driver: &mut Driver,
    world: &crate::World,
    camera: crate::Camera,
    mut poses: crate::render::Frame,
) {
    let v = &mut driver.viewer;
    let super::Mode::Survey(s) = &v.mode else {
        unreachable!()
    };
    poses.seconds = s.surface_seconds();
    // The valley's clock runs; the resident copy stands at the same moment.
    poses.stand_in(s.live.cache.environment.sample());
    let actual = v
        .renderer
        .png_base64(&v.surface.as_ref().unwrap().0.output)
        .unwrap();
    let expected = v.renderer.capture(world, camera, None, &poses).unwrap();
    assert!(
        actual == expected.png_base64,
        "streamed road or carriers differ from resident scene"
    );
}

#[test]
#[ignore = "direct placement in the built-in valley; requires a wgpu adapter"]
fn live_placement_tracks_the_pointer_and_commits_the_gesture() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let mut built = None;
    let mut moved = None;
    let mut doors = Vec::new();
    let mut blocked = false;
    let mut refitted = false;
    // Where the building stands while it is broken, and whether a drag of it
    // was refused.
    let mut broken = None;
    let mut held = false;
    let stands = |driver: &Driver| {
        let crate::viewer::Mode::Survey(s) = &driver.viewer.mode else {
            unreachable!("the built-in valley")
        };
        s.live.cache.loaded_site("site1").unwrap().center
    };
    for line in include_str!("../../../tests/traces/live-placement.jsonl").lines() {
        let action = serde_json::from_str(line).unwrap();
        match &action {
            Action::Control(crate::viewer::Control::Break { .. }) => broken = Some(stands(&driver)),
            Action::Key { .. } => {
                if let Some(center) = broken.take() {
                    assert_eq!(stands(&driver), center, "a broken building moved");
                }
            }
            _ => {}
        }
        let f = driver.frame(action).unwrap();
        let roads = f.view.roads.unwrap();
        if broken.is_some() {
            assert!(roads.tool.is_none() && roads.preview.is_none());
            held |= f.view.editor_error.is_some();
            continue;
        }
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        assert!(!roads.checking);
        if let Some(p) = &roads.preview {
            assert!(p.plan.is_some());
            if p.refusal.is_some() {
                blocked = true;
                assert!(built.is_none() && p.loaded.is_none());
            } else {
                assert!(
                    p.loaded
                        .as_ref()
                        .is_some_and(|m| m.status == crate::MotionStatus::Arrived)
                );
                assert!(!p.path.is_empty() && p.reserved.is_some());
                if built.is_none() {
                    doors.push(p.plan.as_ref().unwrap().door.unwrap());
                }
            }
        }
        if let Some(place) = &roads.last_place {
            built = Some(place.center);
        }
        if let Some(site) = &roads.last_move {
            assert_eq!(f.view.selected, Some(site.id.as_str()));
            assert!(site.center[1] > built.unwrap()[1] + 1.);
            moved = Some(site.center);
        }
        if let Some(fit) = &roads.last_refit {
            refitted = true;
            assert_eq!(fit.door, crate::Side::North);
            assert!(fit.size.iter().all(|v| *v < 5.));
        }
    }
    assert!(blocked && refitted && held);
    assert!(doors.starts_with(&[crate::Side::West, crate::Side::North]));
    let final_frame = driver.frame(Action::Observe {}).unwrap();
    let roads = final_frame.view.roads.unwrap();
    assert!(roads.preview.is_none() && roads.tool.is_none() && final_frame.view.selected.is_none());
    assert_eq!(roads.vacancy.as_ref().unwrap().center, moved.unwrap());
}

#[test]
#[ignore = "layout undo and stroke gestures on a running delivery; requires a wgpu adapter"]
fn live_undo_keeps_the_delivery_running_and_discards_blocked_points() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let mut shot = 0;
    let mut last_tick = 0;
    for line in include_str!("../../../tests/traces/live-undo.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let t = f.traffic.unwrap();
        assert!(t.tick > last_tick && t.census().supply.unwrap().carried > 0);
        last_tick = t.tick;
        let roads = f.view.roads.unwrap();
        assert!(!roads.checking && f.view.editor_error.is_none());
        match shot {
            1 | 2 => {
                assert!(roads.preview.as_ref().unwrap().refusal.is_some());
                assert!(roads.last_place.is_none());
            }
            3 => assert!(roads.last_place.is_some() && roads.tool.is_some()),
            4 => {
                assert_eq!(roads.undone.as_deref(), Some("site1"));
                assert!(roads.tool.is_none());
            }
            5 | 6 => {
                assert!(roads.road_preview.as_ref().unwrap().refusal.is_some());
                assert_eq!(roads.draft.as_ref().unwrap().len(), shot - 5);
            }
            7 | 8 => {
                let aim = roads.road_preview.as_ref().unwrap();
                assert!(aim.refusal.is_none());
                assert_eq!(roads.draft.as_ref().unwrap().as_slice(), &aim.points[..2]);
            }
            9 => assert!(roads.draft.is_none() && roads.lines.contains_key("road1")),
            10 => {
                assert_eq!(roads.undone.as_deref(), Some("road1"));
                assert!(!roads.lines.contains_key("road1"));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 10);
}

#[test]
#[ignore = "streamed wall edits during a delivery; requires a wgpu adapter"]
fn live_wall_gate_closes_mid_delivery_and_the_line_comes_down_and_back() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/live-walls.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let s = f.view.regions.unwrap();
        assert!(s.covered && s.ready);
        // Only the wall laid across the street without a gate is refused.
        assert_eq!(f.view.editor_error.is_some(), shot == 2, "shot {shot}");
        let roads = f.view.roads.unwrap();
        let gate = roads.gates.get("wall1-gate1").copied();
        let edit = roads.last_edit.as_ref();
        match shot {
            1 | 2 => assert_eq!(gate, None),
            3 => {
                assert_eq!(gate, Some(false));
                assert!(roads.last_wall.as_ref().unwrap().added.len() >= 4);
            }
            4 | 5 => {
                let edit = edit.unwrap();
                assert!(gate == Some(true) && edit.closed && edit.stranded.is_empty());
                assert_eq!(edit.rerouted[0].ids, [0, 1]);
                if shot == 5 {
                    // Both carriers took the bypass rather than the street.
                    let t = f.traffic.unwrap();
                    let bypass = &roads.lines["road1"];
                    for a in &t.agents[..2] {
                        let p = a.position.unwrap();
                        let at = glam::DVec2::new(p.x, p.z);
                        assert!(crate::routes::closest(at, bypass).distance(at) < 0.5);
                    }
                }
            }
            6 => assert!(gate == Some(false) && !edit.unwrap().closed),
            7 => {
                assert_eq!(gate, None);
                assert!(roads.last_wall.as_ref().unwrap().removed.len() >= 4);
            }
            8 => assert!(gate == Some(false) && roads.undone.as_deref() == Some("wall1")),
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 8);
}

#[test]
#[ignore = "walls on slopes and gates on fitted roads; requires a wgpu adapter"]
fn live_walls_step_down_a_slope_and_gate_the_ramp_during_a_delivery() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/live-slope-walls.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let roads = f.view.roads.unwrap();
        let (ramp, bridge) = (
            roads.gates.get("wall2-gate1"),
            roads.gates.get("wall3-gate1"),
        );
        let edit = roads.last_edit.as_ref();
        match shot {
            1 => {}
            2 => assert!(roads.last_wall.as_ref().unwrap().added.len() >= 5),
            // Said at the cursor, before the click.
            3 => {
                let aim = roads.wall_preview.as_ref().unwrap();
                assert!(aim.preview.refusal.as_ref().unwrap().contains("too steep"));
            }
            // There is a long way round the river: the bridge gate shuts.
            4 => assert!(ramp == Some(&false) && bridge == Some(&true)),
            5 | 6 => {
                let edit = edit.unwrap();
                assert!(ramp == Some(&true) && edit.closed && edit.stranded.is_empty());
                assert_eq!(edit.rerouted[0].ids, [0, 1]);
                if shot == 6 {
                    let at = f.traffic.unwrap().agents[0].position.unwrap();
                    let at = glam::DVec2::new(at.x, at.z);
                    let stairs = crate::routes::closest(at, &roads.lines["stairs"]);
                    assert!(stairs.distance(at) < 0.25);
                }
            }
            7 => {
                let supply = f.traffic.unwrap().census().supply.unwrap();
                assert!(ramp == Some(&false) && supply.delivered >= 2);
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 7);
}

#[test]
#[ignore = "a delivery through a breached wall; requires a wgpu adapter"]
fn live_breach_opens_a_way_for_a_delivery_and_undo_mends_the_gate() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/live-breach.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let roads = f.view.roads.unwrap();
        let closed = roads.gates["wall1-gate1"];
        let broken = roads.last_break.as_ref();
        match shot {
            1 | 2 => assert!(!closed && broken.is_none()),
            3 => assert_eq!(broken.unwrap().dropped.len(), 2),
            4 => {
                let edit = roads.last_edit.as_ref().unwrap();
                assert!(closed && edit.stranded.is_empty());
                assert_eq!(edit.rerouted[0].ids, [0, 1]);
            }
            5 => {
                // Under way with the gate shut, on the ground of the panel.
                let at = f.traffic.unwrap().agents[1].position.unwrap();
                assert!(closed && (131. ..134.).contains(&at.x) && at.z.abs() < 3.);
            }
            6 => assert!(!closed && broken.unwrap().rerouted[0].ids == [0, 1]),
            7 => assert!(closed && broken.is_none()),
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 7);
}

#[test]
#[ignore = "a repair ordered as work, beside a delivery; requires a wgpu adapter"]
fn live_repair_is_ordered_supplied_worked_on_and_closes_the_breach() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut shot, mut lengths, mut half) = (0, Vec::new(), None);
    for line in include_str!("../../../tests/traces/live-build.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let roads = f.view.roads.as_ref().unwrap();
        let works = f.traffic.as_ref().unwrap().builds();
        let phase = works.last().map(|b| b.phase.name());
        let there = |id: &str| f.view.labels.iter().any(|l| l.0.contains(id));
        match shot {
            1 => assert!(works.is_empty()),
            // Through the breach, and round the palisade once it is mended.
            2 | 7 => {
                let way = &roads.send_preview.as_ref().unwrap().way;
                assert!(way.refusal.is_none());
                lengths.push(
                    way.points
                        .windows(2)
                        .map(|p| p[0].distance(p[1]))
                        .sum::<f64>(),
                );
            }
            3 => assert!(phase == Some("gathers") && there("0 of 2 timber")),
            4 => assert!(phase == Some("runs") && there("works on it")),
            // Saved and loaded there, it is the same moment.
            5 | 6 => {
                assert!(phase == Some("waits") && there("Off the job"));
                let now = serde_json::to_value(works).unwrap();
                assert_eq!(*half.get_or_insert(now.clone()), now);
            }
            _ => unreachable!(),
        }
        if shot == 7 {
            assert_eq!(phase, Some("stands"));
        }
    }
    assert_eq!(shot, 7);
    assert!(lengths[1] > lengths[0] + 20., "{lengths:?}");
}

#[test]
#[ignore = "walls and repairs in stone and in timber; requires a wgpu adapter"]
fn live_walls_wait_for_what_they_are_made_of_and_say_so() {
    let mut driver = Driver::at_rate(None, 8).unwrap();
    let (mut shot, mut before) = (0, [None; 2]);
    for line in include_str!("../../../tests/traces/live-materials.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let t = f.traffic.as_ref().unwrap();
        let phase = |i: usize| t.builds()[i].phase.name();
        let sign = |of: &str| {
            let mut labels = f.view.labels.iter().map(|l| &l.0);
            labels.find(|l| l.contains(of)).expect("its sign").clone()
        };
        // What the work is called may name a good too.
        let names = |of: &str| {
            let says = sign(of)
                .split_once(" · ")
                .expect("what it waits for")
                .1
                .to_owned();
            ["stone", "timber"].map(|good| says.contains(good))
        };
        let spare = ["stone", "timber"].map(|good| t.spares("plot1", good));
        match shot {
            // Masonry with a roof on its tower takes both, and says both.
            1 => {
                assert_eq!(names("New palisade wall"), [false, true]);
                assert_eq!(names("New stone wall"), [true, true]);
                before = spare;
            }
            // Its builder is off the job, and it still says both.
            2 => {
                assert!(sign("New stone wall").contains("· waits for "));
                assert_eq!(names("New stone wall"), [true, true]);
            }
            // Those are called off, and two repairs ordered.
            3 | 4 => {
                assert_eq!([phase(0), phase(1)], ["cancelled"; 2]);
                assert_eq!([phase(2), phase(3)], ["gathers"; 2]);
                assert!((0..2).all(|i| spare[i] > before[i]));
                assert_eq!(names("Repair of Watch"), [true, false]);
            }
            5 => assert_eq!([phase(2), phase(3)], ["stands"; 2]),
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 5);
}

#[test]
#[ignore = "a wall and a house ordered as work, beside a delivery; requires a wgpu adapter"]
fn live_placing_as_work_shows_an_outline_waits_for_goods_and_people_and_then_bars() {
    use crate::traffic::build::Phase;
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut shot, mut lengths, mut as_work) = (0, Vec::new(), false);
    let mut opened = false;
    for line in include_str!("../../../tests/traces/live-placing.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if let Some(roads) = &f.view.roads {
            as_work = roads.as_work;
        }
        opened |= f.view.selected == Some("build#2");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let roads = f.view.roads.as_ref().unwrap();
        assert!(as_work);
        let works = f.traffic.as_ref().unwrap().builds();
        let phase = |i: usize| works[i].phase.name();
        let there = |text: &str| f.view.labels.iter().any(|l| l.0.contains(text));
        // Over the ground of the wall, and round it once it stands.
        if matches!(shot, 1 | 4) {
            let way = &roads.send_preview.as_ref().unwrap().way;
            assert!(way.refusal.is_none());
            let legs = way.points.windows(2).map(|p| p[0].distance(p[1]));
            lengths.push(legs.sum::<f64>());
        }
        match shot {
            // Somebody stood where the house was clicked.
            1 => {
                assert!(there("New palisade wall") && there("New house"));
                assert_eq!((phase(0), phase(1)), ("gathers", "gathers"));
            }
            2 => assert!(phase(0) == "runs" && there("at work")),
            // It knows who is in the way.
            3 => {
                // Called off by its card, which a click on its outline opened.
                assert!(opened && f.view.selected.is_none());
                assert_eq!((phase(0), phase(1)), ("held", "cancelled"));
                let Phase::Held { why, .. } = &works[0].phase else {
                    unreachable!("held");
                };
                assert!(why.contains("villager#1"), "{why}");
            }
            4 => assert_eq!(phase(0), "stands"),
            // The store had enough for one house, not for the other.
            5 => {
                assert_eq!((phase(2), phase(3)), ("stands", "gathers"));
                assert!(there("needs timber"));
            }
            _ => unreachable!(),
        }
    }
    assert!(shot == 5 && !as_work);
    assert!(lengths[1] > lengths[0] + 3., "{lengths:?}");
}

#[test]
#[ignore = "props broken by their menus beside a delivery; requires a wgpu adapter"]
fn live_props_break_by_their_parts_and_a_delivery_goes_on() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/live-props.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let broken = f.view.roads.unwrap().last_break.as_ref();
        match shot {
            1 | 4 => assert!(broken.is_none()),
            2 => assert_eq!(broken.unwrap().dropped, ["canopy"]),
            // The sign that hung on the wall goes with it.
            3 => assert_eq!(
                broken.unwrap().dropped,
                ["roof_right", "store_sign/bracket", "store_sign/board"]
            ),
            // Both ends of the delivery have a broken prop beside the door.
            5 => {
                let supply = f.traffic.unwrap().supply.as_ref().unwrap();
                assert!(supply.production.iter().any(|job| job.batch.is_some()));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 5);
}

#[test]
#[ignore = "a carrier picked and followed at speed; requires a wgpu adapter"]
fn live_carrier_is_picked_by_a_click_and_followed_until_the_view_is_moved() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut shot, mut people) = (0, Vec::new());
    for line in include_str!("../../../tests/traces/live-carrier.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        people.extend(f.view.people.iter().flatten().cloned());
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let picked = serde_json::to_value(&f.view.carrier).unwrap();
        // The tower beside a carrier takes its own click, and a loaded valley
        // opens with nobody picked.
        if matches!(shot, 2 | 6) {
            assert!(picked.is_null(), "{picked}");
            assert_eq!(f.view.selected, (shot == 2).then_some("watch"));
            continue;
        }
        assert_eq!(picked["person"]["id"], "plot12.1");
        let name = picked["person"]["name"].as_str().unwrap();
        assert_eq!(picked["name"], format!("Carrier {name}"));
        let says = |text: &str| f.view.labels.iter().any(|l| l.0 == text);
        let t = f.traffic.unwrap();
        // How far the view's centre is from whom it follows.
        let off = || {
            let (at, view) = (t.agents[0].position.unwrap(), f.view.camera.unwrap().target);
            (at.x as f32 - view[0]).hypot(at.z as f32 - view[1])
        };
        match shot {
            1 => {
                assert!(says("1 grain") && says("Store to Watermill"));
                assert_eq!(picked["following"], false);
            }
            3 => {
                assert!(says("Walks back to Store") && says("Nothing"));
                assert!(picked["following"] == true && off() < 0.5, "{}", off());
            }
            4 => assert!(picked["following"] == false && off() > 1., "{}", off()),
            // The bread came to the store and on to the house, as at any
            // other speed.
            5 => {
                let requests = &t.supply.as_ref().unwrap().requests;
                assert_eq!((requests[2].delivered, requests[3].delivered), (2, 2));
                assert!(f.view.speed == 4 && says("At Store · Nothing left to carry"));
                // The notice goes by what the houses wait for, not by any lack:
                // the good, what it takes and where that is missing.
                let names = |l: &str| ["bread", "fuel", "Bakery"].iter().all(|n| l.contains(n));
                assert!(f.view.labels.iter().any(|l| names(&l.0)));
            }
            // Taken off on the way, they bring back what they carry.
            7 => {
                assert!(says("Back to work") && says("1 grain"));
                assert!(t.agents[0].recall.is_some());
            }
            8 => assert!(says("At Store · Off the job")),
            // Both are named, each with the way to their card.
            9 => {
                assert!(says("3 grain at Store waits for a carrier"));
                let off = ["plot12.1", "plot12.2"].map(|id| {
                    let person = people.iter().find(|p| p.id.to_string() == id);
                    format!("Carrier {}", person.unwrap().name)
                });
                assert!(off.iter().all(|who| says(who)));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 9);
}

#[test]
#[ignore = "returning to a crew's current trip; requires a wgpu adapter"]
fn live_returning_carrier_explains_the_current_crew_trip() {
    use crate::traffic::State;
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut outbound, mut returning, mut passage, mut reloaded) = (false, false, false, false);
    let mut passing_crews = std::collections::BTreeSet::new();
    let mut passage_link = None;
    for line in include_str!("../../../tests/traces/live-returning-carrier.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        let t = f.traffic.unwrap();
        let seat = t.seat(&"plot12.1".parse().unwrap()).unwrap();
        let a = &t.agents[seat];
        let says = |text: &str| f.view.labels.iter().any(|l| l.0.contains(text));
        if let Some(p) = t.passage(seat) {
            assert!(p.shared_road && says("Trips share a road"));
            assert!(p.apart > 1. && says("m apart"));
            passing_crews.insert(t.agents[p.passing].lane.unwrap());
            passage_link = f
                .view
                .labels
                .iter()
                .find(|l| l.0.contains("m apart"))
                .cloned();
        } else {
            assert!(!says("m apart"), "an old wait must not survive its grant");
        }
        if a.off {
            assert!(says("Off the job") && !says("crew's current trip"));
        } else if a.state == State::Idle {
            // Goods and orders wait, but this crew already has a trip. A
            // returned person joins its next load, not its current manifest.
            let board = t.supply.as_ref().unwrap();
            assert!(board.stock.iter().any(|s| s.good == "grain" && s.units > 0));
            assert!(
                board
                    .requests
                    .iter()
                    .any(|r| r.demand.good == "grain" && r.unclaimed > 0)
            );
            let crew = t.resident(t.first_of(a.lane.unwrap()).unwrap()).unwrap();
            assert!(says("Waits for the crew's current trip") && says("Crew"));
            assert!(!says("Waits for the next load"));
            assert!(says("Nothing"));
            outbound |= !crew.returning && crew.agent.state == State::Walking;
            returning |= crew.returning && crew.agent.state == State::Walking;
            if let Some(other) = crew.yield_to {
                assert!(says("Passage"));
                let granted = t.resident(t.first_of(other).unwrap()).unwrap();
                assert!(granted.agent.state != State::Idle);
                passage = true;
            } else {
                assert!(!says("Passage"));
            }
        } else {
            // The same person receives a reservation once the crew is back.
            assert!(t.reservations().any(|(who, _)| who == seat));
            assert!(says("is set aside") && !says("crew's current trip"));
            reloaded = true;
        }
    }
    assert!(outbound && returning && passage && reloaded);
    assert!(
        passing_crews.len() >= 2,
        "a later wait names its new holder"
    );
    // The existing GoTo control locates a distant holder without selecting
    // them or changing who has passage. This is a real click on the card.
    let pause = serde_json::from_value(serde_json::json!({
        "op":"control", "control":"speed", "rate":0
    }))
    .unwrap();
    let before = driver.frame(pause).unwrap();
    let camera = serde_json::to_value(before.view.camera).unwrap();
    let selected = serde_json::to_value(before.view.carrier).unwrap();
    let click = serde_json::from_value(serde_json::json!({
        "op":"click", "label":passage_link.unwrap().0
    }))
    .unwrap();
    let after = driver.frame(click).unwrap();
    assert!(after.view.editor_error.is_none());
    let after = driver.frame(Action::Settle {}).unwrap();
    assert_ne!(serde_json::to_value(after.view.camera).unwrap(), camera);
    assert_eq!(serde_json::to_value(after.view.carrier).unwrap(), selected);
    for action in [
        serde_json::json!({"op":"control", "control":"speed", "rate":4}),
        serde_json::json!({"op":"advance", "frames":800}),
    ] {
        driver
            .frame(serde_json::from_value(action).unwrap())
            .unwrap();
    }
    let end = driver.frame(Action::Inspect {}).unwrap();
    let board = end.traffic.unwrap().supply.as_ref().unwrap();
    assert!(
        board
            .requests
            .iter()
            .any(|r| { r.demand.good == "bread" && r.demand.to == "plot4" && r.delivered > 0 })
    );
}

#[test]
#[ignore = "a direct dependency is not necessarily a grant; requires a wgpu adapter"]
fn live_crew_passage_shows_a_waiting_dependency() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    for line in include_str!("../../../tests/traces/live-passage-chain.jsonl").lines() {
        driver.frame(serde_json::from_str(line).unwrap()).unwrap();
    }
    let f = driver.frame(Action::Capture {}).unwrap();
    let t = f.traffic.unwrap();
    let p = t
        .passage(t.seat(&"plot12.1".parse().unwrap()).unwrap())
        .unwrap();
    let middle = t.resident(p.passing).unwrap();
    assert!(middle.yield_to.is_some() && middle.agent.state == crate::traffic::State::Queued);
    let link = f
        .view
        .labels
        .iter()
        .find(|l| l.0.contains("m apart"))
        .unwrap()
        .0
        .clone();
    assert!(link.contains("Fenna") && link.contains("also waits for Hanna"));
    assert!(!link.contains("first"));
    let selected = serde_json::to_value(f.view.carrier).unwrap();
    let click = serde_json::json!({"op":"click", "label":link});
    driver
        .frame(serde_json::from_value(click).unwrap())
        .unwrap();
    let f = driver.frame(Action::Settle {}).unwrap();
    assert_eq!(serde_json::to_value(f.view.carrier).unwrap(), selected);
    assert!(
        f.view
            .labels
            .iter()
            .any(|l| l.0.contains("also waits for Hanna"))
    );
    assert!(!f.view.labels.iter().any(|l| l.0.contains("passes first")));
    for action in [
        serde_json::json!({"op":"control", "control":"speed", "rate":4}),
        serde_json::json!({"op":"advance", "frames":70}),
    ] {
        driver
            .frame(serde_json::from_value(action).unwrap())
            .unwrap();
    }
    let f = driver.frame(Action::Capture {}).unwrap();
    let t = f.traffic.unwrap();
    let p = t
        .passage(t.seat(&"plot12.1".parse().unwrap()).unwrap())
        .unwrap();
    let middle = t.resident(p.passing).unwrap();
    assert!(middle.yield_to.is_none() && middle.agent.state == crate::traffic::State::Walking);
    assert!(f.view.labels.iter().any(|l| l.0.contains("passes first")));
}

/// Only the player pauses: with no delivery, over a delivery that is done or
/// short, and when one starts or ends.
#[test]
#[ignore = "the clock with and without a delivery; requires a wgpu adapter"]
fn live_clock_runs_until_the_player_pauses() {
    use crate::traffic::TrafficStatus;
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut playing, mut minute, mut shot) = (true, 720, 0);
    let mut done = None;
    for line in include_str!("../../../tests/traces/live-clock.jsonl").lines() {
        let act: serde_json::Value = serde_json::from_str(line).unwrap();
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        match (act["control"].as_str(), act["key"].as_str()) {
            (Some("speed"), _) => playing = act["rate"] != 0,
            (_, Some("P")) => playing = !playing,
            (_, Some("N")) => playing = false,
            // Paused once the saved valley is there, which `settle` waits for.
            (Some("load"), _) => playing = false,
            _ => assert_eq!(f.view.playing, playing, "{line}"),
        }
        if act["frames"].as_u64() >= Some(20) {
            assert_eq!(f.view.minute != minute, playing, "{line}");
        }
        minute = f.view.minute;
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        // Those at home are there without a delivery too.
        let status = (f.traffic.filter(|t| !t.crews().is_empty())).map(|t| t.status);
        let at = f.traffic.map(|t| (t.tick, minute));
        match shot {
            1 | 2 | 9 | 11 => assert_eq!(status, None),
            3 | 10 => assert_eq!(status, Some(TrafficStatus::Running)),
            4 => assert_eq!(status, Some(TrafficStatus::Shortage)),
            5 => {
                assert_eq!(status, Some(TrafficStatus::Complete));
                done = at;
            }
            6 | 7 => {
                assert_eq!(status, Some(TrafficStatus::Shortage));
                let waits = "1 grain at Store waits for a carrier";
                assert!(f.view.labels.iter().any(|l| l.0 == waits));
            }
            8 => assert_eq!(at, done, "as it was saved"),
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 11);
}

#[test]
#[ignore = "one person over open ground, a breach and shut gates; requires a wgpu adapter"]
fn live_open_ground_is_crossed_round_walls_and_through_what_opens() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let (mut shot, mut lengths) = (0, Vec::new());
    for line in include_str!("../../../tests/traces/live-open-ground.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        // A person is read by name, also in the words by the pointer.
        assert!(
            !f.view.labels.iter().any(|l| l.0.contains("plot12.")),
            "{line}"
        );
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let says = |text: &str| f.view.labels.iter().any(|l| l.0.contains(text));
        let walk = f.traffic.as_ref().unwrap().agents[0].walk.as_ref();
        let near = |x: f64, z: f64| {
            let at = walk.unwrap().position.unwrap();
            (at.x - x).hypot(at.z - z) < 3.
        };
        match shot {
            // Round the palisade, through its breach, round it once mended,
            // over the bridge, and through a gate drawn since.
            1 | 4 | 5 | 7 | 8 | 10 | 13 => {
                let aim = f.view.roads.as_ref().unwrap().send_preview.as_ref();
                let way = &aim.unwrap().way;
                assert!(aim.unwrap().found && way.refusal.is_none());
                let far: f64 = way.points.windows(2).map(|p| p[0].distance(p[1])).sum();
                assert!((40. ..250.).contains(&far), "{shot}: {far}");
                lengths.push(far);
            }
            // The bank is too steep, and the tool stays in hand after the click.
            3 => {
                let aim = f.view.roads.as_ref().unwrap().send_preview.as_ref();
                assert!(aim.unwrap().way.refusal.is_some() && says("too steep"));
            }
            2 => assert!(near(110., 30.)),
            6 | 11 => assert!(walk.unwrap().phase == crate::traffic::walk::Phase::Walks),
            // On the deck, above the water.
            9 => assert!(walk.unwrap().position.unwrap().y > 1.8 && near(127., -56.)),
            12 => assert!(near(136., 5.)),
            14 => {
                assert!(walk.unwrap().barred && !near(98., -68.));
                assert!(says("Goes on once a way opens"));
            }
            15 => assert!(!walk.unwrap().barred && near(98., -68.)),
            // Aimed once and walked on since: the way still starts at them.
            16 => {
                let aim = f.view.roads.as_ref().unwrap().send_preview.as_ref();
                let start = aim.unwrap().way.points[0];
                assert!(aim.unwrap().found && near(start.x, start.z) && !near(98., -68.));
            }
            // The tool put down by its own button takes the way with it.
            17 => {
                let roads = f.view.roads.as_ref().unwrap();
                assert!(roads.send_preview.is_none() && !says("Click to send"));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 17);
    // The breach saves a detour, and mending it brings the detour back.
    assert!(lengths[2] < lengths[1] - 20. && lengths[3] > lengths[2] + 20.);
}

#[test]
#[ignore = "loads round a shut gate, a closed bridge and a mended breach; requires a wgpu adapter"]
fn live_crews_leave_the_road_where_it_is_shut() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut shot, mut saved, mut far) = (0, None, Vec::new());
    for line in include_str!("../../../tests/traces/live-crews-off-road.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let t = f.traffic.as_ref().unwrap();
        let at = t.agents[0].position;
        let off = at.is_some_and(|p| p.x > 143.5 && p.z > -27. && p.z < -12.);
        let says = |text: &str| f.view.labels.iter().any(|l| l.0.contains(text));
        let roads = f.view.roads.as_ref().unwrap();
        // The way of the flour over the bridge, by the one of its crew who
        // is still at the door: whoever is past the wall keeps theirs.
        let flour = t.crew_legs()[3].as_ref().unwrap().length();
        match shot {
            1 => assert!(!off && !says("open ground")),
            2 => {
                assert!(!roads.last_edit.as_ref().unwrap().rerouted.is_empty());
                assert!(says("over open ground · Watch gate is closed"));
            }
            3 | 4 => {
                assert!(off && *saved.get_or_insert(at) == at);
            }
            // Open again: what sent them round is told as it was.
            5 => {
                assert!(off && roads.gates.values().all(|shut| !shut));
                assert!(says("over open ground · Watch gate was closed"));
            }
            // Round the river and the end of a wall, through its breach, and
            // round it again once that is mended, which nobody can refuse,
            // and they set out anew.
            6..=8 => {
                assert!(roads.closed_road.as_deref() == Some("bridge"));
                far.push(flour);
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 8);
    assert!(
        far[0] > 250. && far[1] < far[0] && far[2] > far[1],
        "{far:?}"
    );
}

#[test]
#[ignore = "timber over open ground to a wall and a breach, and a raid; requires a wgpu adapter"]
fn live_goods_are_brought_to_the_work_over_open_ground() {
    use glam::Vec3Swizzles;
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let (mut shot, mut half, mut passed) = (0, None, false);
    for line in include_str!("../../../tests/traces/live-goods-to-work.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        let error = f.view.editor_error;
        assert!(error.is_none() || shot == 5, "{line}: {error:?}");
        if let Some(t) = f.traffic.as_ref().filter(|_| shot == 6) {
            // The builder stood by the breach inside the wall, whose other ways
            // round are far from it. The strangers begin outside.
            let by = t.builds()[1].spot;
            passed |= (1..=3).any(|i| {
                let seat = t.seat(&format!("stranger#{i}").parse().unwrap());
                let at = seat.and_then(|seat| t.agents[seat].at());
                at.is_some_and(|p| p.x >= by.x && p.xz().distance(by) < 4.)
            });
        }
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let roads = f.view.roads.as_ref().unwrap();
        let t = f.traffic.as_ref().unwrap();
        let works = t.builds();
        let stands = |i: usize| works[i].phase.name() == "stands";
        let off = |p: glam::DVec2| {
            let far = |line: &crate::Road| crate::routes::closest(p, line).distance(p);
            roads.lines.values().map(far).fold(f64::INFINITY, f64::min)
        };
        match shot {
            // Where the timber would lie, and that it comes there on foot.
            1 => {
                let goods = roads.wall_preview.as_ref().unwrap().preview.goods.as_ref();
                let goods = goods.unwrap();
                let end = goods.ways[0].last().unwrap();
                assert!(off(goods.at) > 10. && goods.at.distance(end.xz()) < 0.1);
                half = Some(goods.at);
            }
            2 => assert!(half == Some(works[0].drop.side) && !stands(0)),
            3 => assert!(stands(0)),
            // Beside the breach, with the gate between it and the Store shut.
            4 => assert!(works[1].drop.side.distance(works[1].spot) < 4. && !stands(1)),
            5 => assert!(roads.gates["watch-gate1"] && stands(1)),
            6 => {
                assert!(error.unwrap().contains("wall2-gate1"), "{error:?}");
                assert_eq!(works.len(), 2);
            }
            // Through the breach, to those who hold the gate.
            7 => {
                let at = |who: &str| {
                    let seat = t.seat(&who.parse().unwrap()).unwrap();
                    t.agents[seat].at().unwrap()
                };
                assert!(passed && at("stranger#1").distance(at("plot4.1")) < 15.);
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 7);
}

#[test]
#[ignore = "one order for a crew and for twelve on the ground; requires a wgpu adapter"]
fn live_group_musters_from_work_and_goes_back_to_it() {
    use crate::traffic::TrafficStatus;
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let (mut shot, mut jobs) = (0, Vec::new());
    for line in include_str!("../../../tests/traces/live-group.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        // Only the order with somebody who has no part in it is refused.
        assert_eq!(f.view.refusal.is_some(), shot == 2, "{shot}");
        let groups = &f.view.groups;
        let says = |text: &str| f.view.labels.iter().any(|l| l.0.contains(text));
        let work = || {
            let t = f.traffic.as_ref().unwrap();
            let seats = t.agents.iter().filter(|a| a.lane.is_some());
            Vec::from_iter(seats.map(|a| (a.person.clone(), a.lane, a.off)))
        };
        let preview = || {
            let aim = f.view.roads.as_ref().unwrap().group_preview.as_ref();
            aim.filter(|p| p.found && p.look.refused.is_empty())
                .map(|p| p.look.ways.len())
        };
        match shot {
            1 => jobs = work(),
            2 => assert!(groups.is_empty() && work() == jobs),
            // Everyone who cannot go is named with the reason, and still is
            // once the order was refused and one is taken out of the choice.
            3 | 4 => {
                assert_eq!(f.view.refused.len(), 6);
                assert!(f.view.chosen.len() == 9 - shot && groups.is_empty());
                assert!(f.view.refused.iter().all(|no| says(&no.why)) && work() == jobs);
            }
            5 => assert!(preview() == Some(6) && says("Click to send 6 people here")),
            6 => assert!(groups[0].people.iter().any(|p| !p.holds)),
            // The list names what each left, and what waits for them.
            7 | 8 => {
                let people = &groups[0].people;
                assert!(people.len() == 6 && people.iter().all(|p| p.holds));
                assert!(people.iter().all(|p| p.site.is_some()));
                assert!(says("makes no flour") && says("grain for Watermill left at Store"));
            }
            9 => assert!(groups.is_empty() && work() == jobs),
            10 => {
                assert_eq!(f.traffic.as_ref().unwrap().status, TrafficStatus::Running);
                assert!(work() == jobs && !says("waits for"));
            }
            11 => {
                assert!(groups[0].people.is_empty() && groups[0].parted.len() == 6);
                assert!(says("as the delivery ended") && f.view.parted_unread);
            }
            12 => assert!(preview() == Some(12) && !f.view.parted_unread),
            13 => {
                let people = &groups[0].people;
                assert!(people.len() == 12 && people.iter().all(|p| p.holds));
            }
            // One of the group is left out for somebody who is of none.
            14 => {
                let kind = crate::Kind::all().nth(1).unwrap();
                assert!(groups[0].people.iter().all(|p| p.kind == kind));
                assert!(says("12 people chosen") && says("11 Strangers hold · 1 without an order"));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 14);
}

#[test]
#[ignore = "a night with a breach, by its marks and lines; requires a wgpu adapter"]
fn live_night_says_who_is_who_who_strikes_and_where_the_wall_is_open() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/live-night.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if line.contains("\"broken\"") {
            // Their order ended with the wall, not who they are. Of the
            // villagers only those under orders have a mark.
            let crate::viewer::Mode::Survey(survey) = &driver.viewer.mode else {
                unreachable!()
            };
            assert_eq!(survey.kept_clear().filter(|who| who.1).count(), 6);
            continue;
        }
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let open = &f.view.roads.as_ref().unwrap().breached;
        let strikes = f.traffic.as_ref().unwrap().agents.iter();
        let strikes = strikes.filter(|a| a.strikes()).count();
        // The line of the notice has the wall as its button, the pin more.
        let told = f.view.labels.iter().any(|l| l.0 == "Watch 2 wall");
        let says = |text: &str| f.view.labels.iter().any(|l| l.0.contains(text));
        let at = glam::Vec2::from(f.view.camera.unwrap().target);
        let off = at.distance(glam::vec2(107., -66.));
        let kinds = |group: usize| {
            let people = f.view.groups[group].people.iter();
            people.map(|p| p.kind.name()).collect::<Vec<_>>()
        };
        assert_eq!(kinds(0), ["villager"; 3]);
        match shot {
            1 | 2 => assert!(strikes == 3 && open.is_empty() && told, "{shot}"),
            3 | 4 => {
                assert!(
                    strikes == 0 && open.contains_key("watch2-b3") && told,
                    "{shot}"
                );
                assert_eq!(kinds(1), ["stranger"; 3]);
            }
            // Looked at, and after a load not yet.
            5 | 6 => assert!(open.len() == 1 && told == (shot == 6), "{shot}"),
            7 => assert!(open.is_empty() && !told),
            // Whoever strikes is of no group, yet has an order.
            8 => assert!(says("1 Stranger comes to strike · 1 Villager holds")),
            // The notice brings a whole panel into view whose land is not
            // loaded.
            9 => assert!(off > 200.),
            10 => assert!(off < 20.),
            // The way to somebody was shut behind the order.
            11 => assert!(says("1 Stranger finds no way to strike")),
            // And is open again, before anybody has moved.
            12 => assert!(!says("no way to strike") && says("comes to strike")),
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 12);
}

#[test]
#[ignore = "a second kind beside the carriers, with and without them; requires a wgpu adapter"]
fn live_actor_kinds_walk_their_own_ways_and_outlast_every_delivery() {
    use crate::traffic::walk::Phase;
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut shot, mut ways, mut census) = (0, Vec::new(), Vec::new());
    let mut refused = Vec::new();
    for line in include_str!("../../../tests/traces/live-actor-kinds.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        if let Some(why) = &f.view.refusal {
            assert!(line.contains("duty") || line.contains("settle"), "{line}");
            refused.push(why.clone());
        }
        let out = |p: &crate::Listed| p.id.to_string().contains('#');
        if let Some(people) = &f.view.people {
            census.push(
                people
                    .iter()
                    .filter(|p| out(p))
                    .cloned()
                    .collect::<Vec<_>>(),
            );
        }
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        // Those who were put there, and not the villagers.
        let put = |a: &&crate::traffic::Agent| {
            (a.person.as_ref()).is_some_and(|id| id.to_string().contains('#'))
        };
        let on_ground = (f.traffic.as_ref()).map_or(0, |t| t.agents.iter().filter(put).count());
        match shot {
            1 => assert_eq!(on_ground, 0),
            3 | 4 => {
                let aim = f.view.roads.as_ref().unwrap().send_preview.as_ref();
                assert!(aim.unwrap().found && aim.unwrap().way.refusal.is_none());
                ways.push(aim.unwrap().way.points.clone());
            }
            5 => {
                let t = f.traffic.as_ref().unwrap();
                let walk = |a: &&crate::traffic::Agent| {
                    put(a) && a.walk.as_ref().is_some_and(|w| w.phase == Phase::Walks)
                };
                assert!(t.agents.iter().filter(walk).count() >= 2);
            }
            // The delivery ended, another began, and one was taken away.
            2 | 6 | 7 => assert_eq!(on_ground, 5),
            8 => assert_eq!(on_ground, 4),
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 8);
    // Between the same places, each kind by its own gait.
    let apart = (ways[0].iter())
        .map(|p| {
            (ways[1].iter())
                .map(|q| p.distance(*q))
                .fold(f64::MAX, f64::min)
        })
        .fold(0., f64::max);
    assert!(apart > 5., "{apart}");
    assert!(!refused.is_empty());
    // As they were saved, though they had walked on, and past the delivery.
    assert_eq!(census[0], census[1]);
    assert!(census[0].len() == 5 && census[2].len() == 5 && census[4].len() == 4);
}

#[test]
#[ignore = "strikes on a wall and on a carrier; requires a wgpu adapter"]
fn live_harm_opens_a_wall_and_outlasts_a_load_and_a_delivery() {
    let mut driver = Driver::at_rate(None, 5).unwrap();
    let (mut shots, mut left, mut ways) = (Vec::new(), Vec::new(), Vec::new());
    let (mut census, mut lost, mut last) = (Vec::new(), false, None);
    let (mut undos, mut told) = (0, std::collections::BTreeSet::new());
    for line in include_str!("../../../tests/traces/live-harm.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        // The player opened the gate since the wall broke, and can undo that.
        // The break is not theirs: each further undo is refused and names it.
        undos += usize::from(line.contains("Ctrl+Z"));
        if undos > 1 && f.view.editor_error.is_some() {
            let names = |l: &str| l.contains("undo") && l.contains("Wall 1");
            if f.view.labels.iter().any(|l| names(&l.0)) {
                told.insert(undos);
            }
            let roads = f.view.roads.as_ref().unwrap();
            assert!(roads.gates["wall1-gate1"] && roads.undo_depth == 0);
            assert!(roads.undone.is_none(), "an old note waits behind it");
            continue;
        }
        if let Some(aim) = f.view.roads.as_ref().and_then(|r| r.send_preview.as_ref()) {
            // Only the wall across the tongue of land keeps anybody out.
            ways.extend(aim.found.then(|| aim.way.refusal.is_none()));
        } else {
            assert!(f.view.editor_error.is_none(), "{line}");
        }
        let valley = serde_json::to_value(&f.view.valley).unwrap();
        let harm = valley["harm"].as_array().cloned().unwrap_or_default();
        let t = f.traffic.as_ref().unwrap();
        if let Some(people) = &f.view.people {
            left.push(harm.first().map(|h| h["condition"]["left"].clone()));
            let struck = people.iter().filter(|p| p.condition.is_some());
            census.push(struck.cloned().collect::<Vec<_>>());
        }
        if f.view.png_base64.is_some() {
            let lies = (t.agents.iter()).filter_map(|a| a.fallen.as_ref());
            shots.push((harm.len(), lies.map(|b| b.at).collect::<Vec<_>>()));
            lost |= (f.view.labels.iter()).any(|l| l.0.contains("resident → lost"));
            last = t
                .agents
                .last()
                .and_then(|a| Some((a.person.clone()?, a.at()?.x)));
        }
    }
    let harmed: Vec<_> = shots.iter().map(|s| s.0).collect();
    assert_eq!(harmed, [0, 1, 1, 0, 0, 0, 0, 0, 0]);
    // Loaded between two blows, it is as it was, and comes down once more.
    assert!(left[0].is_some() && left[0] == left[1]);
    // The carrier lies where they fell, their job and the lost load on record.
    let [.., struck] = &census[..] else {
        panic!("nobody was asked for")
    };
    assert!(struck.len() == 1 && struck[0].work.is_some() && lost);
    assert!(shots[2].1.is_empty() && shots[3].1.len() == 1);
    assert!(shots[4..].iter().all(|s| s.1 == shots[3].1));
    assert!(ways.first() == Some(&true) && ways.last() == Some(&false));
    // Through the breach, which Ctrl+Z left, to where there was no way.
    // The last of them came once the note of the one before had faded.
    assert!(undos == 3 && told.into_iter().eq([2, 3]));
    let (who, x) = last.unwrap();
    assert!(who.to_string() == "stranger#5" && x < 100., "{who} {x}");
}

#[test]
#[ignore = "a gate struck open, a load taken up and somebody healed; requires a wgpu adapter"]
fn live_harm_opens_a_shut_gate_and_a_load_and_the_hurt_come_right() {
    use crate::traffic::haul::Now;
    let mut driver = Driver::at_rate(None, 5).unwrap();
    let (mut shut, mut struck, mut ways) = (Vec::new(), Vec::new(), Vec::new());
    let (mut loads, mut hurt, mut through) = (Vec::new(), Vec::new(), None);
    let mut refusals = 0;
    for line in include_str!("../../../tests/traces/live-harm-rest.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        // Whoever cannot carry is told to take the load, and it stays.
        let refused = f.view.editor_error.is_some();
        refusals += usize::from(refused && line.contains("take_load"));
        assert!(!refused || loads == [Now::Lies], "{line}");
        let roads = f.view.roads.as_ref().unwrap();
        let t = f.traffic.as_ref().unwrap();
        t.sound().unwrap();
        if let Some(aim) = roads.send_preview.as_ref().filter(|aim| aim.found) {
            ways.push(
                aim.way
                    .points
                    .windows(2)
                    .map(|p| p[0].distance(p[1]))
                    .sum::<f64>(),
            );
        }
        let Some(people) = &f.view.people else {
            continue;
        };
        shut.push(roads.gates["watch-gate1"]);
        let harm = serde_json::to_value(&f.view.valley).unwrap()["harm"].clone();
        struck.push(harm.as_array().map_or(0, Vec::len));
        if let Some(seat) = t.seat(&"stranger#1".parse().unwrap()) {
            through = through.or(t.agents[seat].at().filter(|p| p.z > -20.));
        }
        if let Some(loss) = t.losses().first()
            && loads.last() != Some(&loss.now)
        {
            loads.push(loss.now.clone());
        }
        let of = |id: &str| {
            let person = people.iter().find(|p| p.id.to_string() == id)?;
            Some(person.condition.map_or(100, |c| c.left))
        };
        hurt.push((of("villager#2"), of("plot12.2")));
    }
    // A leaf was struck from either side, open and then shut, and the way
    // through is shorter than the way round.
    assert!(
        !shut[0] && shut[1] && struck[0] > 0 && struck[1] > 0,
        "{shut:?} {struck:?}"
    );
    assert!(ways.last() < ways.first(), "{ways:?}");
    assert!(through.is_some());
    // Both leaves were mended as work, and it shuts again.
    assert!(shut.last() == Some(&true) && struck.last() == Some(&0));
    // The load goes where its order wants it, once somebody can carry it.
    assert!(refusals > 0);
    let [
        Now::Lies,
        Now::Awaits { .. },
        Now::Carried { .. },
        Now::Brought { to, .. },
    ] = &loads[..]
    else {
        panic!("{loads:?}")
    };
    assert_eq!(to, "plot2");
    // Whoever was hurt is whole again. Whoever fell is not.
    let [.., (Some(then), _), (Some(now), Some(fell))] = hurt[..] else {
        panic!("{hurt:?}")
    };
    assert!(then < 100 && now == 100 && fell == 0);
}

#[test]
#[ignore = "what a carrier and a tower see, laid on the valley; requires a wgpu adapter"]
fn live_sight_follows_a_walk_a_breach_the_night_and_a_load() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let (mut views, mut points, mut undo) = (Vec::new(), Vec::new(), false);
    for line in include_str!("../../../tests/traces/live-sight.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        // The drawer's None took the view off before the load.
        assert!(!line.contains(r#""load""#) || f.view.sight.is_none());
        if let Some(sees) = &f.view.sees {
            points.push(sees["point"]["look"].as_str().unwrap().to_owned());
        } else if f.view.png_base64.is_some() {
            let view = serde_json::to_value(&f.view.sight).unwrap();
            views.push(["seen_m2", "dark_m2"].map(|k| view[k].as_u64().unwrap_or(0)));
            undo = f.view.labels.iter().any(|l| l.0.starts_with("Undo"));
        }
    }
    // Past the gate, from the tower near and far, and through the breach until
    // it is mended.
    let looks = [
        "hidden", "seen", "seen", "far", "hidden", "seen", "hidden", "hidden",
    ];
    assert_eq!(points, looks);
    assert_eq!(views.len(), 15);
    let seen = |shot: usize| views[shot - 1][0];
    let [street, gate, night, storm, rain, tower] = [2, 3, 4, 5, 6, 9].map(seen);
    assert!(seen(1) == 0 && gate > 3 * street && tower > gate);
    assert!(night < gate / 2 && storm < night && rain < gate);
    assert!(views[3][1] > 1000 && views[6][1] == 0);
    // Nothing the camera does, and nothing undone or loaded, leaves a trace.
    assert_eq!(views[7], views[6]);
    assert!(seen(11) > seen(10) + 50);
    assert!([12, 13, 14].map(seen) == [seen(10); 3]);
    // A tower taken down takes its view along, and its notice keeps the undo.
    assert!(seen(15) == 0 && undo);
}

#[test]
#[ignore = "a scout's report over a longer way home; requires a wgpu adapter"]
fn live_sightings_wait_for_the_scout_and_come_later_past_a_closed_gate() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut told, mut shots) = (Vec::new(), Vec::new());
    for line in include_str!("../../../tests/traces/live-sightings.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        told.extend(f.view.sightings.clone());
        if f.view.png_base64.is_some() {
            let says = |text: &str| f.view.labels.iter().any(|l| l.0.contains(text));
            shots.push([says("Not told yet"), says(" were here · "), f.view.reports]);
        }
    }
    let [
        carried,
        before,
        first,
        empty,
        again,
        none,
        later,
        far,
        loaded,
    ] = &told[..]
    else {
        panic!("{} answers", told.len());
    };
    use crate::sightings::Known;
    // Only whoever saw it has it, before and after a load.
    assert!(carried.sightings.len() == 3 && carried.sightings[0].reported.is_none());
    assert_eq!(again.sightings, carried.sightings);
    for unknown in [before, none] {
        assert!(unknown.sightings.is_empty() && unknown.at == Some(Known::Unseen));
    }
    // It is told once, and later where the gate is shut on the way.
    assert!(empty.sightings.is_empty());
    let [first, late] = [first, later].map(|t| {
        assert!(matches!(t.at, Some(Known::Taken { .. })));
        &t.sightings[0]
    });
    let ticks = |s: &crate::Sighting| (s.seen.tick, s.reported.unwrap().tick);
    assert!(ticks(first).0 < ticks(first).1 && ticks(late).1 > ticks(first).1 + 600);
    assert!(late.age_minutes > first.age_minutes + 5);
    assert_eq!(far.at, Some(Known::Unseen));
    assert_eq!(loaded.sightings, later.sightings);
    // The card, then the pin; the ground is shaded only while asked for.
    let [card, pin, _, _, ground, plain] = shots[..] else {
        panic!("{} shots", shots.len());
    };
    assert_eq!(card, [true, false, false]);
    assert_eq!(pin, [false, true, false]);
    assert_eq!((ground, plain), ([false, true, true], [false, true, false]));
}

#[test]
#[ignore = "one person through jobs, a save and a load; requires a wgpu adapter"]
fn live_person_keeps_home_and_work_off_the_job_and_after_a_load() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut shot, mut census) = (0, Vec::new());
    // What a player reads of plot12.1 all along.
    let mut name = String::new();
    for line in include_str!("../../../tests/traces/live-people.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        assert!(
            !f.view.labels.iter().any(|l| l.0.contains("plot12.")),
            "{line}"
        );
        census.extend(f.view.people.clone());
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let says = |text: &str| f.view.labels.iter().any(|l| l.0.starts_with(text));
        match shot {
            1 | 5 => {
                let house = f.view.household.as_ref().unwrap();
                assert!(house.works.is_empty() && !house.lives.is_empty());
                let first = &house.lives[0];
                assert_eq!(first.id.to_string(), "plot12.1");
                if shot == 1 {
                    name = first.name.clone();
                }
                let line = format!("{name} · Works at Store · ");
                assert!(says(&format!("Lives here · {}", house.lives.len())) && says(&line));
            }
            2 | 3 => {
                assert!(says(&format!("Carrier {name}")) && says("House 9") && says("Works at"));
                assert!(shot == 2 || says("Waits by House"));
            }
            4 => assert!(f.view.carrier.is_none()),
            6 => {
                let row = |l: &str| l.contains(&name) && l.contains("Store[0] → Watermill[1]");
                assert!(f.view.labels.iter().any(|l| row(&l.0)));
                // They were sent to a house that is gone by now.
                let sent = |l: &str| l.contains("send") && l.contains(&name);
                assert!(f.view.labels.iter().any(|l| sent(&l.0)));
                assert!(!says("plot") && !f.view.labels.iter().any(|l| l.0.contains(" plot")));
            }
            // Somebody without work can be picked like anybody.
            7 => {
                let idle = census[0].iter().find(|p| p.id.to_string() == "plot6.1");
                let name = &idle.unwrap().name;
                assert!(f.view.labels.iter().any(|l| l.0.contains(name)));
                assert!(f.view.carrier.is_some() && f.view.refusal.is_none());
            }
            _ => unreachable!(),
        }
    }
    assert_eq!((shot, census.len()), (7, 2));
    // The load brings back everyone, with their home, work and place.
    assert!(census[0].len() > 6 && census[0] == census[1]);
}

#[test]
#[ignore = "the mill of the default valley without its miller; requires a wgpu adapter"]
fn live_mill_waits_for_its_miller_and_goes_on_with_them() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut shot, mut miller) = (0, None);
    for line in include_str!("../../../tests/traces/live-staffed.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let says = |text: &str| f.view.labels.iter().any(|l| l.0.contains(text));
        let mill = &f.traffic.unwrap().supply.as_ref().unwrap().production[0];
        let house = f.view.household.as_ref().unwrap();
        let worker = (house.works.iter())
            .find(|p| f.traffic.unwrap().seat(&p.id) == Some(6))
            .map(|p| (p.id.clone(), p.name.clone()));
        match shot {
            1 => {
                assert!(house.waits_for.is_empty() && mill.due().is_some());
                miller = worker;
                // Streamed, they look as they do in the whole valley.
                let t = f.traffic.unwrap();
                assert!(t.figures().any(|(seat, ..)| seat == 6));
                let (world, camera) = (river(), f.view.camera.unwrap());
                let mut poses = crate::render::Frame::default();
                t.poses(&world, &mut poses, camera, 0.);
                check_scene(&mut driver, &world, camera, poses);
            }
            2 => {
                let (id, who) = miller.as_ref().unwrap();
                assert_eq!(house.waits_for.first(), Some(id));
                assert!(mill.finished == 0 && mill.batch.is_some() && mill.due().is_none());
                assert!(says(&format!("Flour maker {who}")) && !says("plot5."));
                assert!(
                    says(&format!("\nWaits for {who} · Cannot move yet"))
                        && says(&format!("Work here waits for {who}"))
                        && says(&format!("· waits for {who}"))
                );
            }
            3 => {
                assert!(house.waits_for.is_empty() && worker == miller);
                assert!(mill.finished > 0);
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 3);
}

#[test]
#[ignore = "the mill and the bakery of the default valley change hands; requires a wgpu adapter"]
fn live_work_is_given_to_somebody_else_and_goes_on() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut shot, mut census) = (0, Vec::new());
    for line in include_str!("../../../tests/traces/live-another-job.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none() || census.len() == 1, "{line}");
        if let Some(people) = &f.view.people {
            // Neither a stranger as miller nor a third carrier at the Store.
            assert_eq!(f.view.refusal.is_some(), census.len() == 1, "{line}");
            census.push(people.clone());
        }
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let short = f.view.labels.iter().any(|l| l.0.contains("carrier short"));
        let left = |who: &str| (f.view.left_work.iter()).any(|l| l.resident.to_string() == who);
        let works = |job: usize| {
            let board = f.traffic.unwrap().supply.as_ref().unwrap();
            board.production[job].due().is_some()
        };
        match shot {
            1 => assert!(!short && f.view.left_work.is_empty()),
            2 => assert!(works(0) && short && left("plot5.1") && left("plot12.1")),
            3 => assert!(!short && !works(1)),
            4 => assert!(!short && works(1) && left("plot5.2")),
            _ => unreachable!(),
        }
    }
    assert_eq!((shot, census.len()), (4, 3));
    assert!(census[0] == census[1]);
    let job = |who: &str| {
        let p = census[2].iter().find(|p| p.id.to_string() == who).unwrap();
        (p.work.as_deref(), p.makes.as_deref())
    };
    assert_eq!(job("plot12.1"), (Some("plot2"), Some("flour")));
    assert_eq!(job("plot5.1"), (Some("plot1"), None));
    assert_eq!(job("plot6.1"), (Some("plot3"), Some("bread")));
}

/// Somebody without work comes out of a house when told to and goes back by
/// themselves, also after a load on the way. Without the house
/// they are where the data says, and have work from there.
#[test]
#[ignore = "people without work in the default valley; requires a wgpu adapter"]
fn live_everybody_stands_somewhere() {
    use crate::people::At;
    use glam::DVec2;
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let mut seen = Vec::new();
    for line in include_str!("../../../tests/traces/live-everybody.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        let wrong = f.view.editor_error.is_some() || f.view.refusal.is_some();
        assert!(!wrong, "{line}: {:?}", f.view.editor_error);
        if let Some(people) = &f.view.people {
            seen.push(people.clone());
        }
    }
    let of = |then: usize, who: &str| {
        let p = seen[then].iter().find(|p| p.id.to_string() == who);
        p.unwrap().clone()
    };
    let near = |then: usize, who: &str, at: DVec2, reach: f64| match of(then, who).at {
        At::Ground(p) => DVec2::from(p).distance(at) < reach,
        At::Site(_) => false,
    };
    let in_house = |then: usize, who: &str| {
        let p = of(then, who);
        p.home.is_some() && p.at == At::Site(p.home.unwrap())
    };
    let (gate, group) = (DVec2::new(136., -20.), ["plot10.1", "plot12.1", "plot12.2"]);
    assert!(in_house(0, group[0]) && near(1, group[0], gate, 8.));
    assert!(group.iter().all(|who| near(2, who, gate, 8.)));
    // On the way home when it was saved, and once it is loaded.
    assert!(matches!(of(3, group[0]).at, At::Ground(_)));
    assert_eq!(seen[3], seen[4]);
    assert!(in_house(5, group[0]) && of(5, group[1]).work.as_deref() == Some("plot1"));
    // Out of the house that was, also who had been away, then by the Store.
    let homeless = ["plot10.1", "plot10.2", "plot10.3"];
    let house = DVec2::new(141., 7.);
    assert!(homeless.iter().all(|who| near(6, who, house, 8.)));
    let door = |who| matches!(of(7, who).at, At::Ground(_)) && of(7, who).home.is_none();
    assert!(homeless.iter().all(|who| door(who)));
    assert_eq!(of(8, group[0]).work.as_deref(), Some("plot2"));
    // So do crews that walked home once the delivery was over.
    let house = ["plot4.1", "plot4.2", "plot4.3", "plot4.4"];
    let (door, store) = (DVec2::new(138.5, -17.), DVec2::new(136., 15.));
    assert!((house.iter()).all(|who| in_house(9, who) && near(10, who, door, 8.)));
    assert!(house.iter().all(|who| near(11, who, store, 16.)));
    assert!((seen.iter()).all(|people| people.len() == seen[0].len()));
}

/// Two buildings placed by hand: a second mill, and a workshop that only
/// assets/roles.json knows. Both are supplied, staffed and at work.
#[test]
#[ignore = "a second mill and a workshop from data in the default valley; requires a wgpu adapter"]
fn live_roles_put_a_second_mill_and_a_workshop_to_work() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/live-roles.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let says = |text: &str| f.view.labels.iter().any(|l| l.0.contains(text));
        let supply = f.traffic.unwrap().supply.as_ref().unwrap();
        let work = |id: &str| supply.production.iter().find(|p| p.process.site == id);
        let named = |makes: &str| {
            let house = f.view.household.as_ref().unwrap();
            let mut works = house.works.iter();
            works.any(|p| p.makes.as_deref() == Some(makes) && says(&p.name))
        };
        match shot {
            // Placed while the valley works, it has its part in it.
            1 => assert!(work("site1").is_some() && !says("Not part of the work under way")),
            2 => assert!(work("site2").unwrap().due().is_some() && named("flour")),
            3 => assert!(work("site1").unwrap().due().is_some() && named("planks")),
            4 => {
                // The first mill has its share of the grain too.
                assert!(supply.production.iter().all(|p| p.finished > 0));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 4);
}

/// A house placed and a workshop built as work while the valley works: with no
/// new start both have their part in it, also after a save and a load.
#[test]
#[ignore = "buildings that join the work under way in the default valley; requires a wgpu adapter"]
fn live_buildings_join_the_work_that_runs() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut shot, mut met) = (0, Vec::new());
    for line in include_str!("../../../tests/traces/live-joins.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let supply = f.traffic.unwrap().supply.as_ref().unwrap();
        let bread = supply.requests.iter().find(|r| r.demand.to == "site1");
        let work = supply.production.iter().find(|p| p.process.site == "site2");
        let was = std::mem::replace(&mut met, supply.needs.iter().map(|n| n.met).collect());
        match shot {
            1 => assert!(bread.is_none() && work.is_none()),
            2 => assert!(bread.is_some_and(|r| !r.closed) && work.is_none()),
            3 => {
                assert!(work.unwrap().due().is_some());
                // The card names whoever was given work there.
                let house = f.view.household.as_ref().unwrap();
                let read = |name: &str| f.view.labels.iter().any(|l| l.0.contains(name));
                assert!(house.works.len() == 2 && house.works.iter().all(|p| read(&p.name)));
            }
            4 => {
                let mut out = supply.requests.iter().filter(|r| r.demand.from == "site2");
                assert!(bread.unwrap().delivered > 0 && work.unwrap().finished > 0);
                assert!(out.any(|r| r.delivered > 0), "no planks in a store");
                // A second store came with nothing in it, then the first got
                // bread: what was ordered from the empty one comes from there.
                assert!(supply.requests.iter().any(|r| r.demand.from == "site3"));
                assert!(was.len() == met.len() && was.iter().zip(&met).all(|(a, b)| a < b));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 4);
}

/// A kiln in a shape that only assets/buildings.json knows, of parts that
/// other shapes carry too: it works, breaks by its supports and is saved so.
#[test]
#[ignore = "a shape from data in the default valley; requires a wgpu adapter"]
fn live_shapes_put_a_building_of_known_parts_to_work_and_in_a_save() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let (mut shot, mut done) = (0, Vec::new());
    for line in include_str!("../../../tests/traces/live-shapes.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let supply = f.traffic.unwrap().supply.as_ref().unwrap();
        let mut works = supply.production.iter();
        let work = works.find(|p| p.process.site == "site1").unwrap();
        assert!(work.due().is_some() || work.finished > 0);
        done.push(work.finished);
        let super::Mode::Survey(s) = &driver.viewer.mode else {
            unreachable!()
        };
        let kiln = s.live.cache.loaded_site("site1").unwrap();
        assert_eq!(kiln.shape(), crate::kit::shape("shed"));
        assert_eq!(kiln.role().id(), "kiln");
        let up = kiln.standing_parts();
        let stands = |part: &str| up.contains(&part);
        assert!(stands("wall_left") && stands("canopy"));
        // Its stack rests on the back of its roof, and falls with it.
        assert_eq!([stands("roof_back"), stands("stack_back")], [shot == 1; 2]);
    }
    // After the load the kiln goes on.
    assert!(shot == 3 && done[2] > done[1], "{done:?}");
}

#[test]
#[ignore = "wall and gate tools by their dock labels; requires a wgpu adapter"]
fn live_wall_tools_say_no_before_the_click_and_build_what_they_show() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/live-wall-tools.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let s = f.view.regions.unwrap();
        assert!(s.covered && s.ready);
        let roads = f.view.roads.unwrap();
        assert!(!roads.checking);
        let aim = roads.wall_preview.as_ref().map(|p| &p.preview);
        let refused = aim.is_some_and(|p| p.refusal.is_some());
        let wall = roads.gates.contains_key("wall1-gate1");
        let change = roads.last_wall.as_ref();
        match shot {
            // A click on a blocked spot, or a line given up half way,
            // leaves the live map as it was.
            1 | 4 => assert!(aim.is_none() && roads.tool.is_none()),
            2 => assert!(refused),
            3 => assert!(aim.is_some() && !refused),
            5 => assert!(refused && aim.unwrap().roads == [crate::generate::PASS]),
            6 => assert!(aim.is_some() && !refused && !wall),
            7 => assert!(wall && roads.tool.is_none() && change.unwrap().added.len() >= 4),
            8 => {
                // The cursor is a metre off; the gate goes where the lane points.
                let at = crate::regions::WallEdit::FitOpening {
                    wall: "watch2".into(),
                    at: [119, 3],
                };
                assert!(!refused && aim.unwrap().edit == at);
                assert!(!roads.gates.contains_key("watch2-gate1"));
            }
            9 | 10 => {
                assert_eq!(f.view.selected, Some("watch2-gate1"));
                assert_eq!(roads.gates["watch2-gate1"], shot == 10);
                assert!(roads.lines.contains_key("road2"));
            }
            11 => {
                assert!(!wall && f.view.selected.is_none());
                assert!(change.unwrap().removed.len() >= 4);
            }
            12 => assert!(wall && roads.undone.is_some()),
            _ => unreachable!(),
        }
        if shot <= 6 {
            assert_eq!(roads.undo_depth, if shot <= 4 { 0 } else { 2 });
            assert_eq!(roads.gates.len(), 1);
        }
    }
    assert_eq!(shot, 12);
}

#[test]
#[ignore = "roles, links, widths and a bent street by label; requires a wgpu adapter"]
fn live_layout_previews_and_applies_each_change_by_its_label() {
    use crate::regions::view::LinkChange;
    let mut driver = Driver::at_rate(None, 4).unwrap();
    let mut street = None;
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/live-layout.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if line.contains("\"home\"") {
            // The town, though its street is bent by now.
            let roads = f.view.roads.as_ref().unwrap();
            let street = &roads.lines[crate::generate::PASS];
            let at = glam::Vec2::from(f.view.regions.as_ref().unwrap().requested);
            let near = crate::routes::closest(at.as_dvec2(), street).distance(at.as_dvec2());
            assert!(
                street.len() > 2 && near < 10.,
                "{at} is {near} m off the street"
            );
        }
        if f.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let s = f.view.regions.unwrap();
        assert!(s.covered && s.ready);
        let roads = f.view.roads.unwrap();
        assert!(!roads.checking);
        let ghost = roads.preview.as_ref();
        let clear = ghost.is_some_and(|p| p.refusal.is_none());
        let pass = &roads.lines[crate::generate::PASS];
        let link = roads.last_link.as_ref();
        match shot {
            1 => assert!(clear && roads.last_refit.is_none()),
            2 => {
                let fit = roads.last_refit.as_ref().unwrap();
                assert_eq!(fit.shell, crate::kit::shape("bakery"));
            }
            3 => assert!(clear && roads.reaches["plot10"] > 0),
            4 => assert!(roads.reaches["plot10"] == 0 && f.view.selected == Some("plot10")),
            5 => assert!(matches!(
                link,
                Some(LinkChange::Connected { connected: true, reaches, .. }) if *reaches > 0
            )),
            6 => {
                assert!(roads.width_preview.as_ref().unwrap().refusal.is_none());
                assert_eq!(roads.lines["road1"].width(), 1.2);
            }
            7 => assert_eq!(roads.lines["road1"].width(), 3.),
            // The street passes a gate, and it is pinned from the start.
            8 => {
                let refusal = roads.width_preview.as_ref().unwrap().refusal.as_ref();
                assert!(refusal.unwrap().starts_with("gate "));
            }
            9 => {
                assert!(!clear && ghost.unwrap().bent.is_empty());
                street = Some(pass.to_vec());
            }
            10 => {
                assert!(clear && ghost.unwrap().bent.contains_key(crate::generate::PASS));
                assert_eq!(Some(pass.to_vec()), street);
            }
            // Off centre, the way round doubles back on itself.
            11 => assert!(!clear && ghost.unwrap().bent.is_empty()),
            12 => assert!(pass.len() > street.as_ref().unwrap().len()),
            13 => assert!(Some(pass.to_vec()) == street && roads.undone.is_some()),
            // The bakery is a house now; the house made a bakery bakes.
            14 => {
                let board = f.traffic.unwrap().supply.as_ref().unwrap();
                assert_eq!(board.production[1].process.site, "plot5");
            }
            15 => {
                let reason = |(s, _): &(String, _)| s == "No other building makes bread or has any";
                assert!(f.view.labels.iter().any(reason));
                assert!(f.traffic.is_none_or(|t| t.crews().is_empty()));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 15);
}

#[test]
#[ignore = "new houses, streaming and loaded stair travel; requires a wgpu adapter"]
fn live_houses_on_natural_ground_receive_grain_after_reload() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let mut sites = std::collections::BTreeMap::new();
    let mut raised = None;
    let mut refused = false;
    let mut away = false;
    let mut climbed = false;
    for line in include_str!("../../../tests/traces/live-foundations.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(f.view.editor_error.is_none(), "{line}");
        if f.view.png_base64.is_none() {
            continue;
        }
        let s = f.view.regions.unwrap();
        assert!(s.covered && s.ready);
        let roads = f.view.roads.unwrap();
        if let Some(p) = &roads.preview {
            if p.refusal.is_some() {
                refused = true;
                continue;
            }
            assert_eq!(
                p.loaded.as_ref().unwrap().status,
                crate::MotionStatus::Arrived
            );
            let plan = p.plan.as_ref().unwrap();
            let base = p.foundation.as_ref().unwrap();
            if base.steps > 1 {
                raised = Some(base.elevation);
            }
            let crate::regions::SiteEdit::PlaceSite { id, .. } = &p.edit else {
                unreachable!()
            };
            sites.insert(id.clone(), plan.center.to_array());
        }
        if let Some(built) = &roads.last_place {
            assert_eq!(built.center, sites[&built.id]);
        }
        if !sites.is_empty() && s.requested[0] < -100. {
            away = sites.values().all(|p| {
                !s.resident
                    .contains(&crate::regions::owner(s.side, (*p).into()))
            });
        }
        if away && let Some(t) = f.traffic {
            let crew = t.agents.iter().filter(|a| a.lane.is_some());
            climbed |= crew.filter_map(|a| a.position).any(|at| {
                let floor = at.y - crate::geometry::BODY_CLEARANCE - crate::traffic::BODY.y * 0.5;
                (floor - raised.unwrap()).abs() < 0.1
            });
        }
    }
    let frame = driver.frame(Action::Observe {}).unwrap();
    let t = frame.traffic.unwrap();
    let target = t.supply.as_ref().unwrap().bins(0).1;
    assert!(refused && away && climbed);
    assert_eq!(t.status, crate::traffic::TrafficStatus::Complete);
    assert_eq!((target.site.as_str(), target.units), ("site2", 2));
}

#[test]
#[ignore = "streamed refit and loaded arrival; requires a wgpu adapter"]
fn streamed_refit_keeps_the_bread_order_at_the_new_door() {
    let (mut driver, recipe, path) = live_river("refit", 10);
    let mut fitted_door = None;
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/streamed-refit.jsonl").lines() {
        let frame = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        if frame.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let s = frame.view.regions.unwrap();
        let t = frame.traffic.unwrap();
        let edits = frame.view.roads.unwrap();
        assert!(s.covered && s.ready && frame.view.editor_error.is_none());
        match shot {
            1 => {
                assert!(edits.preview.is_none() && t.site_in_use("plot2"));
                assert!(
                    driver
                        .controls
                        .iter()
                        .any(|w| !w.enabled && w.names.iter().any(|name| name == "Refit"))
                );
            }
            2 | 3 => {
                let plan = edits.preview.as_ref().unwrap().plan.as_ref().unwrap();
                assert_eq!(plan.door, Some(crate::Side::North));
                if shot == 3 {
                    assert_eq!(plan.size, glam::DVec2::splat(4.));
                }
                assert!(edits.last_refit.is_none());
                // The order was planned for a bakery: it cannot become a store.
                let role = |w: &&super::Widget| w.names.iter().any(|name| name == "Role");
                assert!(driver.controls.iter().filter(role).all(|w| !w.enabled));
            }
            4 => {
                let fit = edits.last_refit.as_ref().unwrap();
                fitted_door = Some(fit.door);
                assert_eq!(fit.door, crate::Side::North);
                assert_eq!(fit.size, [4., 4.]);
                assert!(frame.view.playing && !fit.production_changed);
                assert_eq!(fit.shell, crate::kit::shape("bakery"));
                assert_eq!(t.census().supply.unwrap().carried, 2);
            }
            5 => {
                let mut world = recipe.build().unwrap();
                let mut plan = world.sites["plot3"].plan.clone();
                plan.door = fitted_door;
                plan.size = glam::DVec2::splat(4.);
                let at = t.agents[2].position.unwrap();
                let (door, outside) = plan.entrance().unwrap();
                // The load has turned onto the straight approach.
                assert_entry(at, door, outside);
                world.place("plot3".into(), plan).unwrap();
                let camera = frame.view.camera.unwrap();
                let mut poses = crate::render::Frame::default();
                t.poses(&world, &mut poses, camera, 0.);
                check_scene(&mut driver, &world, camera, poses);
            }
            6 => {
                // The new door took in all the flour that the grain made, and
                // bread left by it.
                assert!(all_brought(t, "grain") && all_brought(t, "flour"));
                let mut orders = t.supply.as_ref().unwrap().requests.iter();
                assert!(orders.any(|r| r.demand.from == "plot3" && r.delivered > 0));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 6);
    drop(driver);
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "streamed vacancy and delivery to a new store; requires a wgpu adapter"]
fn streamed_vacancy_becomes_a_working_store() {
    let (mut driver, recipe, path) = live_river("plots", 10);
    let mut world = recipe.build().unwrap();
    let center = world.sites["plot4"].center.to_array();
    let mut vacant_tick = None;
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/streamed-plots.jsonl").lines() {
        let frame = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        if frame.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let s = frame.view.regions.unwrap();
        let edits = frame.view.roads.unwrap();
        assert!(s.covered && s.ready);
        assert!(frame.view.editor_error.is_none());
        if shot == 1 {
            let ghost = edits.preview.as_ref().unwrap();
            assert!(ghost.refusal.as_ref().unwrap().contains("pass"));
            continue;
        }
        let t = frame.traffic.unwrap();
        match shot {
            2 => {
                assert!(edits.vacancy.is_none());
                assert!(t.site_in_use("plot2"));
                assert!(
                    driver.controls.iter().any(
                        |w| !w.enabled && w.names.iter().any(|name| name.starts_with("Vacate"))
                    )
                );
            }
            3 | 5 => {
                let vacant = edits.vacancy.as_ref().unwrap();
                assert_eq!(vacant.id, "plot4");
                assert!(edits.preview.is_none() && edits.last_place.is_none());
                if shot == 3 {
                    vacant_tick = Some(t.tick);
                    world.remove(&vacant.id).unwrap();
                } else {
                    assert!(
                        t.tick > vacant_tick.unwrap(),
                        "building must not pause play"
                    );
                }
                let camera = frame.view.camera.unwrap();
                let mut poses = crate::render::Frame::default();
                t.poses(&world, &mut poses, camera, 0.);
                check_scene(&mut driver, &world, camera, poses);
            }
            4 => {
                let ghost = edits.preview.as_ref().unwrap();
                assert!(ghost.refusal.is_none() && !ghost.path.is_empty());
                assert!(ghost.plan.as_ref().unwrap().loading_bay());
                assert_eq!(
                    ghost.loaded.as_ref().unwrap().status,
                    crate::MotionStatus::Arrived
                );
                assert!(edits.last_place.is_none());
            }
            6 => {
                let placed = edits.last_place.as_ref().unwrap();
                assert_eq!(placed.center, center);
                assert_eq!(placed.role, crate::Role::of(crate::kit::shape("store")));
                assert!(frame.view.playing);
                assert_eq!(t.census().supply.unwrap().carried, 2);
            }
            7 => {
                // The new store took nothing from the load that was on its way.
                let board = t.supply.as_ref().unwrap();
                let first = &board.requests[0];
                assert_eq!((first.demand.to.as_str(), first.delivered), ("plot2", 2));
                assert!(board.requests.iter().any(|r| r.demand.to == "site1"));
            }
            9 => {
                let target = t.supply.as_ref().unwrap().bins(0).1;
                assert_eq!((target.site.as_str(), target.units), ("site1", 2));
                assert_eq!(t.status, crate::traffic::TrafficStatus::Complete);
            }
            8 => assert!(t.census().on_road > 0),
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 9);
    drop(driver);
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "live building move and reloaded door path; requires a wgpu adapter"]
fn streamed_bakery_receives_flour_at_the_moved_door() {
    let (mut driver, recipe, path) = live_river("move", 10);
    let mut world = recipe.build().unwrap();
    let original = world.sites["plot3"].center;
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/streamed-move.jsonl").lines() {
        let frame = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        if frame.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let s = frame.view.regions.unwrap();
        let t = frame.traffic.unwrap();
        let edits = frame.view.roads.unwrap();
        let moved = edits.last_move.as_ref();
        assert!(s.covered && s.ready && frame.view.editor_error.is_none());
        if shot == 2 {
            assert_eq!(frame.view.selected, Some("plot2"));
            assert!(t.site_in_use("plot2") && edits.tool.is_none() && edits.preview.is_none());
        }
        match shot {
            1 | 2 => {
                assert!(moved.is_none());
                assert_eq!(t.census().supply.unwrap().carried, 2);
            }
            3 => {
                let edit = moved.unwrap();
                assert_eq!(edit.id, "plot3");
                assert!(original.distance(edit.center.into()) > 1.);
                assert!(frame.view.playing);
            }
            4 => assert!(
                !s.resident
                    .contains(&crate::regions::owner(s.side, original))
            ),
            5 => {
                let at = t.agents[2].position.unwrap();
                let mut site = world.sites["plot3"].plan.clone();
                site.center = moved.unwrap().center.into();
                let (door, outside) = site.entrance().unwrap();
                assert_entry(at, door, outside);
                world.place("plot3".into(), site).unwrap();
                let camera = frame.view.camera.unwrap();
                let mut poses = crate::render::Frame::default();
                t.poses(&world, &mut poses, camera, 0.);
                check_scene(&mut driver, &world, camera, poses);
            }
            6 => {
                // The new door took in all the flour that the grain made, and
                // bread left by it.
                assert!(all_brought(t, "grain") && all_brought(t, "flour"));
                let mut orders = t.supply.as_ref().unwrap().requests.iter();
                assert!(orders.any(|r| r.demand.from == "plot3" && r.delivered > 0));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 6);
    drop(driver);
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "streamed curtain colour and shadows; requires a wgpu adapter"]
fn streamed_curtain_matches_the_same_line_in_the_resident_scene() {
    let crate::Command::Generate { mut recipe } =
        serde_json::from_str(include_str!("../../../scenes/river.jsonl")).unwrap()
    else {
        unreachable!()
    };
    recipe.walls = [crate::RecipeWall {
        points: [[-8, 0], [4, 0], [8, 0]],
        openings: [[0, 0], [-6, 0]][..].try_into().unwrap(),
        ..Default::default()
    }][..]
        .try_into()
        .unwrap();
    let mut resident = crate::Session::default();
    resident
        .execute(crate::Command::Generate { recipe })
        .unwrap();
    assert!(resident.world.sites["watch-gate1"].gate());
    let path = std::env::temp_dir().join(format!("curtain-{}.sqlite", std::process::id()));
    crate::regions::bake_with_navigation(recipe, &path).unwrap();
    let mut driver = Driver::new(Some(&path)).unwrap();
    let frame = driver.frame(Action::Settle {}).unwrap();
    assert!(frame.view.regions.unwrap().covered);
    let camera = frame.view.camera.unwrap();
    let [left, top] = frame.view.viewport[0];
    check_scene(&mut driver, &resident.world, camera, Default::default());
    for (id, action) in [
        ("watch-gate2", crate::ClosureAction::Close),
        ("watch-gate1", crate::ClosureAction::Close),
        ("watch-gate2", crate::ClosureAction::Open),
        ("watch-gate1", crate::ClosureAction::Open),
    ] {
        let gate = serde_json::json!({
            "op": "control", "control": "gate", "id": id, "action": action,
        });
        driver.frame(serde_json::from_value(gate).unwrap()).unwrap();
        let frame = driver.frame(Action::Settle {}).unwrap();
        assert!(frame.view.regions.unwrap().covered);
        resident.gate_closure(id.into(), action).unwrap();
        let roads = frame.view.roads.unwrap();
        assert!(roads.closed_road.is_none());
        assert_eq!(roads.gates[id], resident.world.sites[id].gate_closed());
        check_scene(&mut driver, &resident.world, camera, Default::default());
    }
    // Clicking the lookout tower's roof selects it, as in the resident
    // scene, so L lifts it.
    let [x, z] = resident.world.sites["watch"].center.as_vec2().to_array();
    let pixel = camera.project(glam::vec3(x, 6., z));
    let click = [left + pixel.x, top + pixel.y];
    driver
        .execute(Action::Drag {
            from: click,
            to: click,
        })
        .unwrap();
    let f = driver
        .frame(Action::Key {
            key: "L".into(),
            hold: 0,
        })
        .unwrap();
    assert_eq!(
        (f.view.selected, f.view.cutaway),
        (Some("watch"), Some("watch"))
    );
    drop(driver);
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "live road edits and reloaded pass; requires a wgpu adapter"]
fn streamed_closure_reroutes_grain_and_reopens_across_the_seam() {
    let mut driver = Driver::at_rate(None, 10).unwrap();
    let mut shot = 0;
    for line in include_str!("../../../tests/traces/streamed-closure.jsonl").lines() {
        let frame = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        assert!(frame.world.is_none() && frame.view.editor_error.is_none());
        if frame.view.png_base64.is_none() {
            continue;
        }
        shot += 1;
        let s = frame.view.regions.unwrap();
        let t = frame.traffic.unwrap();
        let roads = frame.view.roads.unwrap();
        let change = roads.last_edit.as_ref().unwrap();
        assert!(s.covered && s.ready && s.pins.iter().all(|key| s.resident.contains(key)));
        assert_eq!(roads.gates[&change.id], change.closed);
        match shot {
            1 => {
                assert!(frame.view.playing && !change.closed);
                // The grain has a way round. Only somebody on foot to work,
                // whose stretch that way would cross, has to pass first.
                assert!(!change.stranded.is_empty());
                for no in &change.stranded {
                    let walks = |a: &crate::traffic::Agent| a.lane == no.lane && a.walk.is_some();
                    assert!(no.request.is_none() && t.agents.iter().any(walks), "{no:?}");
                }
            }
            2 => {
                assert!(s.evicted > 0 && !frame.view.playing);
                assert!(change.closed && change.stranded.is_empty());
                assert!(roads.lines.contains_key("road1"));
                assert!(roads.draft.is_none());
                assert_eq!(change.rerouted[0].ids, [0, 1]);
            }
            3 | 5 => {
                let a = key(s.side, t.agents[0].position.unwrap());
                let b = key(s.side, t.agents[1].position.unwrap());
                assert!(a != b && s.pins.contains(&a) && s.pins.contains(&b));
                if shot == 5 {
                    assert!(!change.closed && change.stranded.is_empty());
                    assert_eq!(change.past_fork[0].ids, [0, 1]);
                    let orders = &t.supply.as_ref().unwrap().requests;
                    assert!(orders.iter().all(|r| r.delivered == 0));
                }
            }
            4 => {
                // The bypass was built while these pages were evicted.
                let mut resident = crate::Session::default();
                resident
                    .execute(
                        serde_json::from_str(include_str!("../../../scenes/river.jsonl")).unwrap(),
                    )
                    .unwrap();
                resident.world.roads.clone_from(&roads.lines);
                resident
                    .gate_closure(change.id.clone(), crate::ClosureAction::Close)
                    .unwrap();
                let world = resident.world;
                let camera = frame.view.camera.unwrap();
                let mut poses = crate::render::Frame::default();
                t.poses(&world, &mut poses, camera, 0.);
                // Both carriers, and whoever else is out: the miller and the
                // baker take the bypass to work too.
                let out: Vec<_> = t.figures().map(|(seat, ..)| seat).collect();
                assert!([0, 1].iter().all(|seat| out.contains(seat)));
                assert_eq!(poses.len(), out.len());
                check_scene(&mut driver, &world, camera, poses);
            }
            6 => {
                assert_eq!(t.census().returning, 2);
                let pass = &roads.lines[crate::generate::PASS];
                for a in &t.agents[..2] {
                    let p = a.position.unwrap();
                    let at = glam::DVec2::new(p.x, p.z);
                    assert!(crate::routes::closest(at, pass).distance(at) < 0.5);
                }
            }
            7 => {
                // Both carriers have hauled over the reopened pass, and all
                // the grain there was arrived, and the flour made of it.
                assert!(all_brought(t, "grain") && all_brought(t, "flour"));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(shot, 7);
}

#[test]
#[ignore = "low-sun streamed shadows; requires a wgpu adapter"]
fn dusk_shadows_do_not_depend_on_where_the_camera_has_been() {
    // A forest's long evening shadows reach west across region seams.
    let scene = RANGE.replace(r#""rocks":64"#, r#""rocks":64,"forest":true"#);
    let crate::Command::Generate { recipe } = serde_json::from_str(&scene).unwrap() else {
        unreachable!()
    };
    let path = std::env::temp_dir().join(format!("survey-{}-dusk.sqlite", std::process::id()));
    crate::regions::bake(recipe, &path).unwrap();
    // The zoomed-out case clips the shadow reach exactly on a region seam
    // (x = 48); the region west of it must be drawn only when requested.
    for (size, zoom_out, clicks) in [
        (
            super::WINDOW_SIZE,
            false,
            [113.28, 24.96, 0., 24.96].map(|x| [x, 23.04]),
        ),
        (
            [984, 740],
            true,
            [176.64, 143., 134.4, 143.].map(|x| [x, -9.6]),
        ),
    ] {
        let source = crate::viewer::Input::Scene(Some(&path)).open().unwrap();
        let mut driver = Driver::with_size(source, 4, false, size).unwrap();
        driver.execute(Action::Settle {}).unwrap();
        driver
            .execute(Action::Control(crate::viewer::Control::SetTime {
                minute: 1020,
            }))
            .unwrap();
        let span = |d: &mut Driver| {
            d.frame(Action::Settle {})
                .unwrap()
                .view
                .camera
                .unwrap()
                .span
        };
        if zoom_out {
            // The widest view that still fits the two retained rings.
            let near = crate::regions::SURVEY_NEAR_SPAN;
            let delta = -(near / span(&mut driver)).ln() / 0.003;
            let at = [600., 400.];
            driver.execute(Action::Scroll { at, delta }).unwrap();
            assert!((span(&mut driver) - near).abs() < 0.01);
        }
        let mut views = Vec::new();
        for at in clicks {
            driver.execute(Action::ClickMap { at }).unwrap();
            let f = driver.frame(Action::Settle {}).unwrap();
            let s = f.view.regions.unwrap();
            assert!(s.ready && s.covered && f.view.minute == 1020);
            let camera = f.view.camera.unwrap();
            let v = &driver.viewer;
            let pixels = v
                .renderer
                .png_base64(&v.surface.as_ref().unwrap().0.output)
                .unwrap();
            views.push((camera, pixels));
        }
        assert_ne!(views[1].0.target, views[2].0.target);
        assert_eq!(views[1].0, views[3].0);
        assert!(
            views[1].1 == views[3].1,
            "the same dusk view at {size:?} differs after visiting its western neighbour"
        );
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "survey daylight control; requires a wgpu adapter"]
fn daylight_sets_the_clock_of_a_package_without_navigation() {
    let (mut driver, _, path) = survey_fixture_at_rate("noon", RANGE, Some(4));
    driver.execute(Action::Settle {}).unwrap();
    let f = driver
        .frame(Action::Key {
            key: "F6".into(),
            hold: 0,
        })
        .unwrap();
    // Opening the panel alone does not redraw the held scene.
    assert_eq!((f.view.minute, f.view.stats.draw_calls), (720, 0));
    let f = driver
        .frame(Action::Set {
            label: "Time".into(),
            value: 600.,
        })
        .unwrap();
    assert!(f.view.editor_error.is_none());
    assert_eq!(f.view.minute, 600);
    drop(driver);
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "streamed viewer and full-map oracle; requires a wgpu adapter"]
fn survey_holds_last_image_until_the_new_camera_is_covered() {
    let (mut driver, recipe, path) = survey_fixture("parity", RANGE);
    let world = recipe.build().unwrap();
    let mut captures = 0;
    let mut home = None;
    for line in include_str!("../../../tests/traces/survey.jsonl").lines() {
        let frame = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        let s = frame.view.regions.unwrap();
        assert!(frame.world.is_none() && s.resident.len() <= 25);
        assert!(s.gpu_bytes < 3 * 1024 * 1024);
        let stats = frame.view.stats;
        assert_eq!(
            s.gpu_bytes,
            stats.scene_vertex_bytes + stats.scene_index_bytes
        );
        if frame.view.png_base64.is_none() {
            continue;
        }
        let camera = frame.view.camera.unwrap();
        if captures == 1 {
            assert!(!s.covered && !s.ready);
            assert!(glam::Vec2::from(s.requested).abs_diff_eq(glam::vec2(96., -96.), 0.01));
            assert_eq!(camera.target, [0., 0.]);
            assert_eq!(frame.view.stats.draw_calls, 0);
        } else {
            assert!(s.covered && s.ready);
            assert_eq!(camera.target, s.requested);
        }
        if captures > 0 {
            let counts = format!("{} loaded · {} needed", s.resident.len(), s.missing.len());
            assert!(frame.view.labels.iter().any(|(s, _)| s.ends_with(&counts)));
        }
        match captures {
            0 => assert!(frame.view.frame <= s.published, "settle spun on the worker"),
            2 => {
                assert!(glam::Vec2::from(camera.target).abs_diff_eq(glam::vec2(96., -96.), 0.01));
                assert!(camera.target_y > 1.);
                assert!(s.evicted > 0);
            }
            3 => assert!(camera.target[0] < 96. && camera.target[1] < -96.),
            4 => assert!(camera.span < 40. && camera.yaw < 320.),
            5 => assert_eq!(camera.target, [0., 0.]),
            _ => {}
        }
        // Compare the actual scene texture under the egui overlays, not
        // a second render of the streamed window.
        let v = &mut driver.viewer;
        let actual = v
            .renderer
            .png_base64(&v.surface.as_ref().unwrap().0.output)
            .unwrap();
        let full = v
            .renderer
            .capture(&world, camera, None, &Default::default())
            .unwrap();
        assert!(
            actual == full.png_base64,
            "survey image {captures} differed"
        );
        if captures == 0 {
            home = Some(actual.clone());
        }
        assert_eq!(
            home.as_ref() == Some(&actual),
            matches!(captures, 0 | 1 | 5)
        );
        captures += 1;
    }
    assert_eq!(captures, 6);
    // No other input or damping to keep the driver advancing after a
    // wheel event at the same timestamp as the last settled frame.
    driver
        .execute(Action::Scroll {
            at: [600., 400.],
            delta: 400.,
        })
        .unwrap();
    let zoomed = driver
        .frame(Action::Settle {})
        .unwrap()
        .view
        .camera
        .unwrap();
    assert!(zoomed.span < 17.);
    assert_eq!(
        driver
            .frame(Action::Advance { frames: 3 })
            .unwrap()
            .view
            .camera,
        Some(zoomed)
    );
    check_relayout(&mut driver);
    drop(driver);
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "streamed water and resident oracle; requires a wgpu adapter"]
fn survey_river_matches_resident_at_spring_seam_corner_and_pass() {
    let (mut driver, recipe, path) = survey_fixture_at_rate(
        "water",
        include_str!("../../../scenes/river.jsonl"),
        Some(4),
    );
    let world = recipe.build().unwrap();
    let mut stops = vec![];
    for line in include_str!("../../../tests/traces/river-survey.jsonl").lines() {
        let frame = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        if frame.view.png_base64.is_none() {
            continue;
        }
        let s = frame.view.regions.unwrap();
        assert!(s.ready && s.covered);
        let camera = frame.view.camera.unwrap();
        stops.push(camera.target.map(|v| v.round() as i32));
        if stops.len() < 4 {
            assert!(
                world
                    .water(glam::DVec2::from(camera.target.map(f64::from)))
                    .depth
                    > 0.
            );
        }
        // Capture the resident river at the surface clock the survey drew.
        let v = &mut driver.viewer;
        let super::Mode::Survey(survey) = &v.mode else {
            unreachable!()
        };
        let mut frame = crate::render::Frame::default();
        frame.seconds = survey.surface_seconds();
        let actual = v
            .renderer
            .png_base64(&v.surface.as_ref().unwrap().0.output)
            .unwrap();
        let expected = v.renderer.capture(&world, camera, None, &frame).unwrap();
        assert!(
            actual == expected.png_base64,
            "different pixels at {:?}",
            camera.target
        );
    }
    assert_eq!(stops, [[48, -40], [96, -77], [144, -48], [0, 0]]);
    drop(driver);
    std::fs::remove_file(path).unwrap();
}

fn check_relayout(driver: &mut Driver) {
    use super::egui;
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1024., 720.),
        )),
        ..Default::default()
    };
    let mut draws = 0;
    let mut passes = 0;
    let _ = driver.ctx.run_ui(input(), |ui| {
        if passes == 1 {
            ui.set_max_width(920.);
        }
        driver.viewer.show(ui).unwrap();
        if passes == 0 {
            draws = driver.viewer.stats.draw_calls;
            assert!(draws > 0);
            ui.ctx().request_discard("simulate a sizing pass");
        }
        passes += 1;
    });
    assert_eq!(passes, 2);
    assert_eq!(driver.viewer.stats.draw_calls, draws);
    let crate::viewer::Mode::Survey(s) = &driver.viewer.mode else {
        unreachable!()
    };
    assert!(!s.ready());
    let _ = driver.ctx.run_ui(input(), |ui| {
        ui.set_max_width(920.);
        driver.viewer.show(ui).unwrap();
    });
    let crate::viewer::Mode::Survey(s) = &driver.viewer.mode else {
        unreachable!()
    };
    assert_eq!(s.displayed.unwrap().size, [920, 582]);
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "3 km offscreen traversal; requires a wgpu adapter"]
fn long_range_survey() {
    cross_range("long", include_str!("../../../scenes/long-range.jsonl"));
    cross_range(
        "long-river",
        include_str!("../../../scenes/long-river.jsonl"),
    );
}

#[cfg(not(debug_assertions))]
fn cross_range(name: &str, scene: &str) {
    let (mut driver, recipe, path) = survey_fixture(name, scene);
    println!("{name}");
    if let Some(h) = recipe.hydrology {
        let start = driver.frame(Action::Settle {}).unwrap();
        // No editable land here, so no valley panel whose edits must fail.
        assert!(start.view.valley.is_none());
        assert_eq!(
            start.view.camera.unwrap().target,
            h.spillway.at.map(|v| v as f32)
        );
        driver
            .execute(Action::Key {
                key: "Home".into(),
                hold: 0,
            })
            .unwrap();
    }
    let mut stops = Vec::new();
    let mut home = None;
    for line in include_str!("../../../tests/traces/long-range.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        let s = f.view.regions.unwrap();
        assert_eq!(s.cells, 64);
        assert!(s.peak_resident <= 25);
        assert!(s.peak_gpu_bytes < 4 * 1024 * 1024);
        if f.view.png_base64.is_none() {
            continue;
        }
        let camera = f.view.camera.unwrap();
        assert!(s.ready && s.covered);
        stops.push((glam::Vec2::from(camera.target), s.uncovered_frames));
        println!(
            "{:?}: {} regions published, {} evicted, peak {} regions / {} bytes, {} uncovered frames",
            camera.target,
            s.published,
            s.evicted,
            s.peak_resident,
            s.peak_gpu_bytes,
            s.uncovered_frames
        );
        if camera.target == [0., 0.] {
            let v = &driver.viewer;
            let image = v
                .renderer
                .png_base64(&v.surface.as_ref().unwrap().0.output)
                .unwrap();
            if let Some(first) = home.take() {
                assert!(image == first, "different view after returning to the pass");
            } else {
                home = Some(image);
            }
        }
        assert!(driver.in_flight.len() <= 3);
    }
    assert_eq!(stops.len(), 7);
    assert_eq!(stops[0].0, glam::Vec2::ZERO);
    assert!(home.is_none());
    assert_eq!(stops[6].0, glam::Vec2::ZERO);
    let distance = stops[1].0.distance(stops[5].0);
    assert!(distance > 3000.);
    println!(
        "{distance:.1} m travelled, {} frames held during pan",
        stops[5].1 - stops[1].1
    );
    drop(driver);
    if recipe.hydrology.is_some() {
        // The pan itself crosses the river, not just its prefetch halo.
        use crate::regions::{Action, Reply, Stream};
        let (a, b) = (stops[3].0, stops[4].0);
        let at = a.lerp(b, (91. - a.x) / (b.x - a.x)).as_dvec2().to_array();
        let mut stream = Stream::open(&path, false).unwrap();
        stream.execute(Action::Focus { at, pins: vec![] }).unwrap();
        stream.execute(Action::Settle {}).unwrap();
        let Reply::Water { sample, .. } = stream.execute(Action::Water { at }).unwrap() else {
            unreachable!()
        };
        assert!(sample.depth > 0.);
        println!("River at {at:?}: {} m deep", sample.depth);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "built-in live valley; requires a wgpu adapter"]
fn streamed_valley_previews_commits_and_undoes_new_land() {
    let mut driver = Driver::at_rate(None, 4).unwrap();
    // A recording spans the swaps between committed and previewed land.
    driver.execute(Action::ProfileStart {}).unwrap();
    let mut shots = Vec::new();
    let mut refused = None;
    let mut unfit_seed = None;
    for line in include_str!("../../../tests/traces/streamed-valley.jsonl").lines() {
        let f = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
        let valley = f.view.valley.clone().unwrap();
        // A held preview refuses other edits; Cancel resumes the delivery.
        if line.contains("set_time") || line.contains("soak") {
            assert!(f.view.editor_error.is_some());
        }
        if line.contains("Cancel") {
            assert!(f.view.playing && f.traffic.is_some());
        }
        // Flooding the graded bench is refused; the delivery runs on.
        if refused.is_none() && valley["error"].is_string() {
            assert!(f.traffic.is_some());
            refused = Some(valley.clone());
        } else if valley["error"].is_string()
            && valley["draft"]["relief"]["seed"] != valley["land"]["relief"]["seed"]
        {
            unfit_seed = Some(valley["land"].clone());
        }
        if f.view.png_base64.is_some() {
            let heatmap = serde_json::to_value(&f.view.heatmap).unwrap();
            shots.push((valley, f.traffic.map(|t| t.tick), heatmap));
            if shots.len() == 3 {
                let super::Mode::Survey(s) = &driver.viewer.mode else {
                    unreachable!()
                };
                // On the dry pass there is no water to drive the mill.
                let mill = s.live.cache.loaded_site("plot2").unwrap();
                assert_eq!(
                    mill.construction.unwrap().archetype,
                    crate::kit::shape("mill")
                );
            }
        }
    }
    let refused = refused.expect("a refused valley edit");
    assert_eq!(refused["phase"], "idle");
    assert_ne!(
        refused["land"]["hydrology"]["spillway"]["release_lps"],
        8000
    );
    let land = |shot: usize| &shots[shot].0["land"];
    let phase = |shot: usize| shots[shot].0["phase"].as_str().unwrap().to_owned();
    assert_eq!(shots.len(), 11);
    assert_eq!(phase(0), "idle");
    assert!(shots[0].1.is_some());
    // A new seed fits a new town. Preview pauses the trial but leaves
    // the committed land alone; undo recovers its bridge.
    assert_eq!(phase(1), "preview");
    assert_eq!(land(1), land(0));
    assert_ne!(
        shots[1].0["draft"]["relief"]["seed"],
        land(0)["relief"]["seed"]
    );
    assert!(shots[1].0["notice"].is_string());
    assert!(shots[1].1.is_none());
    assert_eq!(phase(2), "idle");
    assert_eq!(land(2), &shots[1].0["draft"]);
    assert_eq!(&shots[2].0["undo"], land(0));
    assert_eq!(unfit_seed.as_ref(), Some(land(2)));
    assert!(shots[2].1.is_none());
    assert_eq!(phase(3), "idle");
    assert_eq!(land(3), land(0));
    assert!(shots[3].0["notice"].is_null());
    assert!(shots[3].0["undo"].is_null());
    // Light rain committed, then heavier rain previewed: more of it runs
    // off the same land, so the river carries more.
    assert_eq!(shots[4].0["land"]["hydrology"]["rainfall_mm_day"], 10);
    assert_eq!(phase(5), "preview");
    assert_eq!(shots[5].0["draft"]["hydrology"]["rainfall_mm_day"], 100);
    let river = |shot: usize| shots[shot].0["river_lps"].as_f64().unwrap();
    assert!(river(5) > river(4), "{} vs {}", river(5), river(4));
    // Heatmaps lay the previewed land's fields on the ground; streamed
    // regions keep no drainage graph, so soak was refused above.
    for (shot, field) in [(6, "slope"), (7, "discharge"), (8, "depth")] {
        let map = &shots[shot].2;
        assert_eq!(
            (phase(shot).as_str(), map["field"].as_str()),
            ("preview", Some(field))
        );
        assert!(map["max"].as_f64() > map["min"].as_f64(), "{map}");
    }
    assert!(shots[7].2["max"].as_f64().unwrap() >= river(5));
    // The overview click put the camera on the river at the spillway.
    assert!(shots[7].2["value"].as_f64() > Some(0.) && shots[8].2["value"].as_f64() > Some(0.));
    // Heavy rain committed, then a dry patch painted round the spillway:
    // the rain heatmap shows it and the previewed river carries less.
    let rain = |shot: usize| {
        let map = &shots[shot].2;
        assert_eq!(map["field"], "rain");
        [
            map["min"].as_f64(),
            map["max"].as_f64(),
            map["value"].as_f64(),
        ]
        .map(Option::unwrap)
    };
    assert_eq!((phase(9), rain(9)), ("idle".into(), [100.; 3]));
    assert_eq!(phase(10), "preview");
    assert!(shots[10].0["draft"]["hydrology"]["paint"]["rain"].is_array());
    assert_eq!(rain(10)[..2], [40., 100.]);
    assert!(rain(10)[2] < 100. && river(10) < river(9));
}

#[test]
#[ignore = "cached sky map against a redrawn one through every edit; requires a wgpu adapter"]
fn the_cached_sky_map_matches_a_redrawn_one_capture_for_capture() {
    // Zoom across quarter-octave steps, switch scene, close a gate and
    // come back: every input of the still map's key changes somewhere.
    const STEPS: &str = r#"{"op":"settle"}
{"op":"capture"}
{"op":"scroll","at":[700,370],"delta":-60}
{"op":"settle"}
{"op":"capture"}
{"op":"scroll","at":[700,370],"delta":-60}
{"op":"settle"}
{"op":"capture"}
{"op":"scroll","at":[700,370],"delta":120}
{"op":"settle"}
{"op":"capture"}
{"op":"click","label":"View  F8"}
{"op":"click","label":"Scenes  F9"}
{"op":"click","label":"Terrace"}
{"op":"capture"}
{"op":"click","label":"Close gate: watch-gate1"}
{"op":"capture"}
{"op":"click","label":"Scenes  F9"}
{"op":"click","label":"Live valley"}
{"op":"settle"}
{"op":"capture"}"#;
    // Streaming over a seam with load and evict, a move, refits, a place
    // and walkers passing wall feet; a valley preview and commit.
    let cases = [
        ("steps", STEPS),
        (
            "move",
            include_str!("../../../tests/traces/streamed-move.jsonl"),
        ),
        (
            "plots",
            include_str!("../../../tests/traces/streamed-plots.jsonl"),
        ),
        (
            "valley",
            include_str!("../../../tests/traces/valley-preview.jsonl"),
        ),
    ];
    std::thread::scope(|s| {
        for (name, trace) in cases {
            s.spawn(move || {
                let (mut driver, path) = match name {
                    "steps" => (Driver::at_rate(None, 10).unwrap(), None),
                    "valley" => {
                        let river = std::path::Path::new("scenes/river.jsonl");
                        (Driver::new(Some(river)).unwrap(), None)
                    }
                    _ => {
                        let (driver, _, path) = live_river(&format!("sky-{name}"), 10);
                        (driver, Some(path))
                    }
                };
                // Settling a live edit can take a different number of display
                // frames per run. Redraw this very scene at its actual clock;
                // comparing two replays would also compare the moving water.
                let mut captured = false;
                for line in trace.lines() {
                    let frame = driver.frame(serde_json::from_str(line).unwrap()).unwrap();
                    if frame.view.png_base64.is_some() {
                        captured = true;
                        driver.viewer.renderer.uncached_sky = true;
                        still(&mut driver);
                        driver.viewer.renderer.uncached_sky = false;
                    }
                }
                assert!(captured, "{name}");
                drop(driver);
                if let Some(path) = path {
                    std::fs::remove_file(path).unwrap();
                }
            });
        }
    });
}
