//! Scripts through the built engine, with the strict checker beside it.
#![cfg(feature = "luau-dispatch")]
mod common;

use common::TempDir;
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::slice::from_ref as slice;
use std::time::Duration;

#[path = "../src/dispatch/check.rs"]
mod client;

const ENGINE: &str = env!("CARGO_BIN_EXE_strategy-engine");
const STREET: &str = include_str!("dispatch/working-street.jsonl");
const NATIVE: &[u8] = include_bytes!("dispatch/working-street.stdout.jsonl");
const REFERENCE: &str = include_str!("dispatch/working-street.luau");

/// A module whose load handler has this body.
fn load(body: &str) -> String {
    format!("--!strict\nreturn {{ version = 2, load = function(job) {body} end }}\n")
}

#[cfg(feature = "viewer")]
#[test]
#[ignore = "offscreen draft controls require a wgpu adapter"]
fn applying_a_draft_uses_the_same_refusal_in_the_viewer() {
    let dir = TempDir::new("viewer-dispatch");
    let script = dir.0.join("street.luau");
    fs::write(&script, REFERENCE).unwrap();
    let scene = STREET.lines().take(4).collect::<Vec<_>>().join("\n");
    fs::write(
        script.with_extension("jsonl"),
        format!("{scene}\n{}\n", json!({"op":"step","ticks":2226})),
    )
    .unwrap();
    let mut viewer = Viewer::open(Some(&script), 60);
    let mut send = |action| viewer.send(action);
    let apply = || json!({"op":"click","label":"Apply dispatch"});
    let state = || json!({"op":"replay_state"});
    let before = send(state())["replay_state"].clone();
    fs::write(&script, load("return job.last_eligible")).unwrap();
    let refused = send(apply());
    assert!(
        refused["editor_error"]
            .as_str()
            .unwrap()
            .contains("line 2:")
    );
    send(json!({"op":"click","label":"Rejected script (rule kept)"}));
    assert_eq!(send(state())["replay_state"], before);
    fs::write(&script, load("return 99")).unwrap();
    assert!(send(apply())["editor_error"].is_null());
    assert_eq!(send(json!({"op":"key","key":"P"}))["playing"], true);
    let stopped = send(json!({"op":"advance","frames":5}));
    assert_eq!(stopped["playing"], false);
    assert_eq!(stopped["traffic"]["tick"], 2227);
    assert_eq!(
        stopped["editor_error"],
        "crew 0: load exceeds stock, demand or crew capacity"
    );
    fs::write(&script, load("return 1")).unwrap();
    assert_eq!(send(apply())["playing"], false);
    let next = send(json!({"op":"key","key":"N"}));
    assert_eq!(next["traffic"]["tick"], 2228);
    assert_eq!(next["traffic"]["lanes"][0]["active"], 1);
}

/// What the default valley shows after each line of a trace.
#[cfg(feature = "viewer")]
fn play(lines: &str) -> Vec<Value> {
    show(Viewer::open(None, 4), lines)
}

/// Bread has a way, but the Store's hands are stranded with timber. The
/// shortage and house card name that same current cause, not an old miss.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "stranded crews and saved shortages in the default valley require a wgpu adapter"]
fn a_shortage_traces_carriers_stranded_on_another_good() {
    let frames = show(
        Viewer::open(None, 5),
        include_str!("traces/live-stranded-carriers.jsonl"),
    );
    assert!(frames.iter().all(|f| f["editor_error"].is_null()));
    let shots: Vec<_> = frames
        .iter()
        .filter(|f| f["png_base64"].is_string())
        .collect();
    let [blocked, card, open, loaded, resumed] = shots[..] else {
        panic!("{} captures", shots.len());
    };
    let explanation = |f: &Value| {
        f["labels"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| {
                let s = l[0].as_str().unwrap();
                s.contains("bread") && s.contains("carrier") && s.contains("Wall 1 gate")
            })
            .count()
    };
    assert!(explanation(blocked) > 0);
    assert!(explanation(card) >= 2 && card["selected"] == "plot4");
    assert!(explanation(open) == 0 && explanation(resumed) == 0);
    // Load clears the selection; reselect the house. Its toast can temporarily
    // take the notice's place, but the card must already explain the blockage.
    assert!(explanation(loaded) > 0);
    assert_eq!(blocked["traffic"]["tick"], loaded["traffic"]["tick"]);
    fn board(f: &Value) -> &Value {
        &f["traffic"]["supply"]
    }
    let timber = |f: &Value| {
        board(f)["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["good"] == "timber")
            .unwrap()
            .clone()
    };
    assert_eq!(timber(blocked)["shut_by"], "wall1-gate1");
    assert!(board(blocked)["stock"].as_array().unwrap().iter().any(|b| {
        b["site"] == "plot1" && b["good"] == "bread" && b["units"].as_u64() > Some(0)
    }));
    assert!(timber(open)["shut_by"].is_null());
    assert_eq!(timber(blocked), timber(loaded));
    assert!(timber(resumed)["delivered"].as_u64() > timber(blocked)["delivered"].as_u64());
}

#[cfg(feature = "viewer")]
fn send_lines(viewer: &mut Viewer, lines: &[&str]) -> Vec<Value> {
    lines
        .iter()
        .map(|line| viewer.send(serde_json::from_str(line).unwrap()))
        .collect()
}

/// Run a trace up through its `save slot1` + `settle`, then execute its primary
/// continuation and every subsequent `load slot1` branch in parallel subprocesses
/// using isolated copies of `slot1.sqlite`.
#[cfg(feature = "viewer")]
fn play_branched(trace: &str) -> Vec<Value> {
    let lines: Vec<_> = trace.lines().collect();
    let save = lines
        .iter()
        .position(|line| line.contains(r#""control":"save""#))
        .unwrap();
    let loads: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains("\"load\""))
        .map(|(n, _)| n)
        .collect();
    let cache = seeded_cache("luau-drive");
    let mut viewer = Viewer::with(None, 4, |engine| {
        engine.env("STRATEGY_DRIVE_CACHE", &cache.0);
    });
    let mut frames = send_lines(&mut viewer, &lines[..save + 2]);
    let branches: Vec<_> = loads
        .iter()
        .enumerate()
        .map(|(i, &start)| {
            let end = loads.get(i + 1).copied().unwrap_or(lines.len());
            let branch_cache = seeded_cache_with_slot("luau-drive-branch", &cache.0, "slot1");
            (branch_cache, &lines[start..end])
        })
        .collect();
    let (main_branch, tail_branches) = std::thread::scope(|s| {
        let handles: Vec<_> = branches
            .into_iter()
            .map(|(branch_cache, branch_lines)| {
                s.spawn(move || {
                    let mut v = Viewer::with(None, 4, |engine| {
                        engine.env("STRATEGY_DRIVE_CACHE", &branch_cache.0);
                    });
                    let out = send_lines(&mut v, branch_lines);
                    drop(v);
                    drop(branch_cache);
                    out
                })
            })
            .collect();
        let main_branch = send_lines(&mut viewer, &lines[save + 2..loads[0]]);
        let tail_branches: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        (main_branch, tail_branches)
    });
    frames.extend(main_branch);
    for branch in tail_branches {
        frames.extend(branch);
    }
    frames
}

#[cfg(feature = "viewer")]
fn show(mut viewer: Viewer, lines: &str) -> Vec<Value> {
    (lines.lines())
        .map(|line| viewer.send(serde_json::from_str(line).unwrap()))
        .collect()
}

/// Someone leaves the job when the script says so, stands where it sent them
/// and comes back. Behind a shut gate it finds no way and does something else.
/// A load gives nobody an order twice.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_script_posts_a_lookout_where_there_is_a_way() {
    let frames = play(include_str!("traces/live-lookout.jsonl"));
    for f in &frames {
        let script = &f["script"];
        let wrong = [&f["editor_error"], &script["order_refused"]];
        assert!(wrong.iter().all(|w| w.is_null()), "{wrong:?}");
        assert!(script["failed"].is_null() && script["refused"].is_null());
    }
    let last = frames.last().unwrap();
    let orders = last["script"]["orders"].as_array().unwrap();
    let given: Vec<_> = (orders.iter())
        .map(|o| {
            assert_eq!(o["by"]["on"]["tick"]["tick"], o["tick"]);
            (o["by"]["script"].as_str().unwrap(), &o["order"])
        })
        .collect();
    let [
        ("lookout", off),
        ("lookout", out),
        ("lookout", back),
        ("edited", _),
        ("edited", near),
    ] = given[..]
    else {
        panic!("{given:?}");
    };
    assert_eq!((&off["on"], &back["on"]), (&json!(false), &json!(true)));
    assert_eq!(off["resident"], back["resident"]);
    assert_ne!(out["to"], near["to"]);
    for sent in [out, near] {
        let stood = |f: &Value| {
            let mut agents = f["traffic"]["agents"].as_array().unwrap().iter();
            agents.any(|a| {
                a["person"] == sent["resident"]
                    && a["walk"]["phase"] == "stands"
                    && a["walk"]["to"] == sent["to"]
            })
        };
        assert!(frames.iter().any(stood), "{sent}");
    }
    let saved = frames
        .iter()
        .rposition(|f| f["script"]["running"]["name"] == "edited");
    let (before, after) = frames.split_at(saved.unwrap() + 1);
    let kept = &before.last().unwrap()["script"]["orders"];
    assert_eq!(kept, &last["script"]["orders"]);
    // A notice and their card say who sent them. Once the script is gone, and
    // after a load, a notice still leads to whom it left there, until they
    // are back at work.
    let says = |frames: &[Value], what: &str| {
        let labels = |f: &Value| f["labels"].as_array().unwrap().clone();
        let mut all = frames.iter().flat_map(labels);
        all.any(|l| l[0].as_str().unwrap().contains(what))
    };
    assert!(says(before, "sent to open ground") && says(before, "Told by"));
    let loaded = after.iter().position(|f| says(slice(f), "Loaded")).unwrap();
    assert!(says(&after[loaded..], "Edited script no longer runs"));
    assert!(says(&after[loaded..], "No longer runs"));
    assert!(!says(slice(last), "no longer runs"));
}

/// A scout tells of strangers at home, and that alone calls two people from
/// their work to the gate, until the news is old. A gate shut on the scout's
/// way makes all of it later. Without the script nobody goes.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_script_stands_to_when_a_scout_has_told_of_strangers() {
    let trace = include_str!("traces/live-reports.jsonl");
    let frames = play(trace);
    for f in &frames {
        let script = &f["script"];
        let wrong = [&f["editor_error"], &script["order_refused"]];
        assert!(wrong.iter().all(|w| w.is_null()), "{wrong:?}");
        assert!(script["failed"].is_null() && script["refused"].is_null());
    }
    let loads: Vec<_> = (trace.lines().enumerate())
        .filter(|(_, line)| line.contains("\"load\""))
        .map(|(n, _)| n)
        .collect();
    let [shut, without] = loads[..] else {
        panic!("{loads:?}");
    };
    let given = |frames: &[Value]| -> Vec<Value> {
        let orders = frames.last().unwrap()["script"]["orders"].as_array();
        orders.cloned().unwrap_or_default()
    };
    let open = given(&frames[..shut]);
    let [off, out, off2, out2, back, back2] = &open[..] else {
        panic!("{open:?}");
    };
    let news = &off["by"]["on"]["sighting"];
    for [off, out, back] in [[off, out, back], [off2, out2, back2]] {
        assert_eq!(&off["by"]["on"]["sighting"], news);
        assert_eq!(
            (&off["order"]["on"], &back["order"]["on"]),
            (&json!(false), &json!(true))
        );
        let who = &off["order"]["resident"];
        assert_eq!(
            (who, who),
            (&out["order"]["resident"], &back["order"]["resident"])
        );
        assert!(!back["by"]["on"]["tick"].is_null());
        let stood = |f: &Value| {
            let mut agents = f["traffic"]["agents"].as_array().unwrap().iter();
            agents.any(|a| &a["person"] == who && a["walk"]["phase"] == "stands")
        };
        assert!(frames[..shut].iter().any(stood), "{who}");
        assert!(!frames[without..].iter().any(stood), "{who}");
    }
    assert_eq!(news["people"].as_array().unwrap().len(), 3);
    let time = |news: &Value| news["time"].as_f64().unwrap();
    assert!(
        news["people"][0]["seen"]["lived"].as_u64()
            < news["people"][0]["reported"]["lived"].as_u64()
    );
    let late = given(&frames[shut..without]);
    assert!(time(&late[0]["by"]["on"]["sighting"]) > time(news) + 1.);
    assert!(given(&frames[without..]).is_empty());
    // The notice says why they go.
    let says = |f: &Value| {
        let labels = f["labels"].as_array().unwrap();
        labels.iter().any(|l| {
            let text = l[0].as_str().unwrap();
            text.contains(" tells: ") && text.contains("sent to open ground")
        })
    };
    assert!(frames[..shut].iter().any(says) && !frames[without..].iter().any(says));
}

/// On a scout's news a script calls three people to the gate by one order.
/// Another has strangers strike the palisade and pass where it stood, on the
/// blow that broke it. An order that cannot be followed moves nobody, and
/// without a script nobody goes.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn scripts_muster_a_group_and_send_a_raid_through_the_breach() {
    let trace = include_str!("traces/live-raid.jsonl");
    let frames = play_branched(trace);
    for f in &frames {
        assert!(f["editor_error"].is_null(), "{}", f["editor_error"]);
        assert!(f["script"]["failed"].is_null() && f["script"]["refused"].is_null());
    }
    let loads: Vec<_> = (trace.lines().enumerate())
        .filter(|(_, line)| line.contains("\"load\""))
        .map(|(n, _)| n)
        .collect();
    let [refused, without] = loads[..] else {
        panic!("{loads:?}");
    };
    let orders = |frames: &[Value]| -> Vec<Value> {
        let orders = frames.last().unwrap()["script"]["orders"].as_array();
        orders.cloned().unwrap_or_default()
    };
    let by = |on: &str| {
        let given = orders(&frames[..refused]);
        let mut given = given.into_iter().filter(|o| o["order"]["op"] == "group");
        given.find(|o| !o["by"]["on"][on].is_null()).unwrap()
    };
    let stand = |f: &Value, people: &Value| {
        let agents = f["traffic"]["agents"].as_array();
        agents.is_some_and(|agents| {
            people.as_array().unwrap().iter().all(|id| {
                let mut agents = agents.iter();
                agents.any(|a| &a["person"] == id && a["walk"]["phase"] == "stands")
            })
        })
    };
    let muster = by("sighting");
    assert_eq!(muster["by"]["script"], "muster");
    let called = &muster["order"]["people"];
    assert!(called.as_array().unwrap().len() > 1);
    assert!(frames[..refused].iter().any(|f| stand(f, called)));
    // They hold there while the others come through.
    let raid = by("strike");
    assert_eq!(raid["by"]["on"]["strike"]["blow"]["outcome"], "breaks");
    let through = &raid["order"]["people"];
    assert!(stand(&frames[refused - 1], called) && stand(&frames[refused - 1], through));

    // The answer to a load still shows what was before it.
    for (frames, says) in [
        (&frames[refused + 1..without], true),
        (&frames[without + 1..], false),
    ] {
        assert!(orders(frames).is_empty());
        assert!(!frames.iter().any(|f| stand(f, called)));
        let why = |f: &Value| f["script"]["order_refused"]["reason"].is_string();
        assert_eq!(frames.iter().any(why), says);
    }
}

/// A script asks for strangers on every tick. It is answered as if they never
/// were until the scout is home, and then with where they were seen. They left
/// meanwhile, by the voice that knows them all along.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_script_knows_strangers_from_when_a_scout_is_home() {
    let trace = include_str!("traces/live-told-only.jsonl");
    // The asking lasts some frames, so the rate sets when the scout goes.
    let frames = show(Viewer::open(None, 10), trace);
    let line = |what: &str| trace.lines().position(|l| l.contains(what)).unwrap();
    let mut reasons: Vec<&str> = (frames.iter())
        .filter_map(|f| f["script"]["failed"]["reason"].as_str())
        .collect();
    reasons.dedup();
    let never = reasons.pop().unwrap();
    assert!(!reasons.is_empty() && never.contains("stranger#9"));
    let same = never.replace("#9", "#1");
    assert!(reasons.iter().all(|why| *why == same), "{reasons:?}");

    let (seen, told) = (line("\"standing\""), line("\"reported\""));
    let orders = |f: &Value, voice: bool| -> Vec<Value> {
        let orders = f["script"]["orders"].as_array().into_iter().flatten();
        let by = |o: &&Value| o["by"]["voice"].is_array() == voice;
        orders.filter(by).cloned().collect()
    };
    let last = frames.last().unwrap();
    for f in &frames[seen..] {
        let script = &f["script"];
        assert!(script["failed"].is_null() && script["order_refused"].is_null());
        assert!(f["editor_error"].is_null(), "{}", f["editor_error"]);
    }
    assert!(orders(&frames[told - 1], false).is_empty());
    let given = orders(last, false);
    let [off, out] = &given[..] else {
        panic!("{given:?}");
    };
    // They set out before the news was told, and it names where they were.
    let raid = orders(last, true);
    let gone = raid.last().unwrap();
    assert_eq!(gone["order"]["op"], "group");
    assert!(gone["tick"].as_u64() < off["tick"].as_u64());
    let known = frames[told..].iter().find_map(|f| {
        let mut list = f["sightings"]["sightings"].as_array()?.iter();
        list.find(|s| s["who"] == "stranger#1")
    });
    let place = &out["order"]["to"]["ground"];
    assert_eq!(place, &known.unwrap()["at"]);
    let mut agents = last["traffic"]["agents"].as_array().unwrap().iter();
    let now = &agents.find(|a| a["person"] == "stranger#1").unwrap()["walk"]["position"];
    let away = |i: usize, j: usize| place[i].as_f64().unwrap() - now[j].as_f64().unwrap();
    assert!(away(0, 0).hypot(away(1, 2)) > 10.);
}

/// A narrow standing place by a door is reachable, but a shut approach is not.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "door approaches in the default valley require a wgpu adapter"]
fn live_contact_reaches_a_door_but_not_across_a_shut_gate() {
    let trace = include_str!("traces/live-door-reach.jsonl");
    let frames = play(trace);
    let blocked = trace
        .lines()
        .position(|line| line.contains("\"carrier\":\"stranger#2\",\"target\""))
        .unwrap();
    for (line, f) in trace.lines().zip(&frames).take(blocked) {
        assert!(f["editor_error"].is_null(), "{line}: {}", f["editor_error"]);
    }
    assert!(frames[blocked]["editor_error"].is_string());
    let parts: Vec<_> = frames.iter().filter(|f| f["people"].is_array()).collect();
    let [before, direct, sight, shut] = parts[..] else {
        panic!("{} inspections", parts.len());
    };
    let person = |f: &Value, id: &str| {
        f["traffic"]["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["person"] == id)
            .unwrap()
            .clone()
    };
    assert!(person(before, "villager#1")["fallen"].is_null());
    assert!(person(direct, "villager#1")["fallen"].is_object());
    assert!(person(sight, "villager#2")["fallen"].is_object());
    assert_eq!(shut["roads"]["gates"]["wall1-gate1"], true);
    assert!(person(shut, "villager#3")["fallen"].is_null());
}

/// A siege day in the default valley by one script, from the scout's morning
/// over the fight at the shut gate to the mended palisade at the next dawn. What
/// was saved while that repair ran plays on to the same end in another process,
/// by the rule it was saved with.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn one_script_runs_a_siege_day_from_the_report_to_the_repair() {
    let cache = seeded_cache("siege-day");
    let trace = include_str!("traces/live-day.jsonl");
    let lines: Vec<_> = trace.lines().collect();
    let at = |what: &str| lines.iter().position(|line| line.contains(what)).unwrap();
    let (save, load) = (at(r#""control":"save""#), at(r#""control":"load""#));
    let another = at(r#""named":"muster""#);
    let mut viewer = Viewer::with(None, 4, |engine| {
        engine.env("STRATEGY_DRIVE_CACHE", &cache.0);
    });
    let mut frames = send_lines(&mut viewer, &lines[..save + 2]);
    let again_cache = seeded_cache_with_slot("siege-day-again", &cache.0, "slot1");
    let again_lines: Vec<_> = [lines[load], r#"{"op":"settle"}"#]
        .into_iter()
        .chain(lines[save + 2..another].iter().copied())
        .collect();
    let (rest_frames, again) = std::thread::scope(|s| {
        let again = s.spawn(|| {
            let mut v = Viewer::with(None, 4, |engine| {
                engine.env("STRATEGY_DRIVE_CACHE", &again_cache.0);
            });
            let out = send_lines(&mut v, &again_lines);
            drop(v);
            out
        });
        let rest_frames = send_lines(&mut viewer, &lines[save + 2..]);
        (rest_frames, again.join().unwrap())
    });
    drop(viewer);
    drop(again_cache);
    frames.extend(rest_frames);
    for (line, f) in trace.lines().zip(&frames) {
        let script = &f["script"];
        let wrong = [&f["editor_error"], &script["order_refused"]];
        assert!(wrong.iter().all(|w| w.is_null()), "{line}: {wrong:?}");
        assert!(script["failed"].is_null() && script["refused"].is_null());
    }
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    // The replies to `inspect`, one for each part of the day.
    let parts: Vec<_> = frames.iter().filter(|f| f["people"].is_array()).collect();
    let [morning, short, fed, dusk, broken, fight, dawn, mended] = parts[..] else {
        panic!("{} parts", parts.len());
    };

    // Morning: what the scout saw is known only once it is told at home.
    let news: Vec<_> = (frames.iter().map(|f| &f["sightings"]))
        .filter(|s| s.is_object())
        .collect();
    let [seen, unknown, told] = news[..] else {
        panic!("{news:?}");
    };
    assert!(seen["sightings"][0]["reported"].is_null());
    assert!(list(&unknown["sightings"]).is_empty());
    let placed = list(&morning["people"]).into_iter();
    let placed: Vec<_> = placed.filter(|p| p["kind"] == "stranger").collect();
    let told = list(&told["sightings"]);
    assert!(
        !placed.is_empty()
            && placed
                .iter()
                .all(|p| told.iter().any(|s| s["who"] == p["id"]))
    );
    for one in told {
        assert!(one["seen"]["tick"].as_u64() < one["reported"]["tick"].as_u64());
    }

    // Day: one house goes short, and its missing loaf leads to the mill that the
    // miller was called from.
    let lacks = list(&short["unmet"]["latest"]);
    assert!(lacks.iter().all(|l| l["site"] == "plot4"), "{lacks:?}");
    let lack = &lacks[0];
    assert_eq!(
        (&lack["cause"], &lack["cause_site"]),
        (&json!("no_worker"), &json!("plot2"))
    );
    let made = |f: &Value, site: &str| {
        let all = list(&f["traffic"]["supply"]["production"]);
        let one = all.iter().find(|p| p["site"] == site).unwrap();
        one["finished"].as_u64().unwrap()
    };
    assert!(made(short, "plot2") == 0 && made(fed, "plot2") > 0 && made(fed, "plot3") > 0);

    // Dusk: one order of the script holds them by the gate all night, and the
    // list says what each left and what waits.
    let levy = |f: &Value| {
        let mut people = list(&f["groups"][0]["people"]);
        people.retain(|p| p["holds"] == true && p["site"].is_string());
        Vec::from_iter(people.iter().map(|p| p["resident"].clone()))
    };
    let called = levy(dusk);
    assert!(called.len() > 1 && !levy(morning).contains(&called[0]));
    // Also whom the player took off the job by day and put back.
    assert!(called.contains(&json!("plot4.1")));
    assert!(
        list(&dusk["groups"][0]["people"])
            .iter()
            .any(|p| p["waits"][0]["process"]["site"] == "plot3")
    );
    assert_eq!(levy(broken), called);

    // Night: the script's raiders come after dark, pass where the wall was and
    // reach the levy. Who has not fallen still holds.
    let minute = |f: &Value| f["minute"].as_u64().unwrap();
    assert!(minute(broken) >= 1320 || minute(broken) < 360);
    let given: Vec<_> = (frames.iter().flat_map(|f| list(&f["script"]["orders"])))
        .filter(|o| o["by"]["script"].is_string())
        .collect();
    let by = |on: &str, what: &Value| {
        (given.iter()).any(|o| !o["by"]["on"][on].is_null() && &o["order"]["order"] == what)
    };
    assert!(by("tick", &json!("stand_down")));
    // They were told to strike whom they see, and nobody by name.
    let aims = || given.iter().map(|o| &o["order"]["target"]);
    assert!(aims().any(|t| t["kinds"] == json!(["villager"])));
    assert!(aims().all(|t| t["person"].is_null()));
    let fell = |id: &Value| {
        let people = list(&fight["groups"][0]["people"]);
        people
            .iter()
            .any(|p| &p["resident"] == id && p["fallen"] == true)
    };
    let (fallen, left): (Vec<_>, Vec<_>) = called.iter().cloned().partition(fell);
    assert!(!fallen.is_empty() && !left.is_empty());
    assert_eq!(levy(fight), left);

    // The script shuts the gate for the night, and orders the repair after it.
    let shut = |f: &Value| f["roads"]["gates"]["watch-gate1"] == true;
    assert!([dusk, broken, fight].into_iter().all(shut));
    assert!(![morning, short, fed, dawn, mended].into_iter().any(shut));
    let repairs = |o: &Value| o["order"]["work"]["kind"] == "repair";
    assert!(given.iter().any(repairs));

    // Dawn: the same people in the same homes and jobs, those who are left at
    // work, and the part stands again.
    let register = |f: &Value| {
        let mut people = list(&f["people"]);
        people.retain(|p| p["home"].is_string());
        Vec::from_iter(
            people
                .iter()
                .map(|p| ["id", "name", "home", "work", "makes"].map(|key| p[key].clone())),
        )
    };
    assert_eq!(register(morning), register(mended));
    let off = |f: &Value| {
        let agents = list(&f["traffic"]["agents"]);
        let mut agents = agents.iter();
        agents.any(|a| left.contains(&a["person"]) && a["off"] == true)
    };
    assert!(off(dusk) && !off(dawn));
    for one in list(&mended["people"]) {
        assert!(!left.contains(&one["id"]) || one["at"]["site"] == one["work"]);
    }
    let phase = |f: &Value| f["traffic"]["supply"]["works"][0]["phase"].clone();
    assert_eq!(
        (phase(dawn), phase(mended)),
        (json!("runs"), json!("stands"))
    );

    // The save while it ran, here after another rule and in a new process.
    let rule = |f: &Value| f["script"]["running"].clone();
    let saved = &frames[save];
    assert_eq!(rule(saved)["name"], "siege_day");
    assert_eq!(rule(&frames[load - 1])["name"], "muster");
    for f in [frames.last().unwrap(), &again[1]] {
        assert_eq!((rule(f), &f["traffic"]), (rule(saved), &saved["traffic"]));
    }
    let end = again.iter().rfind(|f| f["people"].is_array()).unwrap();
    for part in ["traffic", "people", "minute"] {
        assert!(end[part] == mended[part], "{part} after the load");
    }
}

/// The driver draws the frame it replies with and none before it. The siege day
/// looks and goes the same with every frame drawn. The GPU refuses none of
/// them: that would end the engine without a reply.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_siege_day_is_the_same_with_every_frame_drawn() {
    let trace = include_str!("traces/live-day.jsonl");
    let day = |draw: &str| {
        let cache = seeded_cache(&format!("siege-day-{draw}"));
        let viewer = Viewer::with(None, 4, |engine| {
            engine.env("STRATEGY_DRIVE_CACHE", &cache.0);
            engine.env("STRATEGY_DRIVE_DRAW", draw);
        });
        show(viewer, &format!("{trace}{{\"op\":\"gpu_status\"}}\n"))
    };
    let (replies, every) = std::thread::scope(|s| {
        let every = s.spawn(|| day("every"));
        (day("replies"), every.join().unwrap())
    });
    for ((line, a), b) in trace.lines().zip(&replies).zip(&every) {
        for part in ["png_base64", "traffic", "people", "minute", "script"] {
            assert!(a[part] == b[part], "{line}: {part}");
        }
    }
    let drawn = |frames: &[Value]| frames.last().unwrap()["drawn"].as_u64().unwrap();
    let lines = trace.lines().count() as u64;
    assert!(drawn(&replies) < 2 * lines && drawn(&every) > 10 * lines);
}

/// Whom the player sends into the street strikes the raiders they see once they
/// hold there, by a rule that names nobody, and stays one group with the
/// others. Whoever ran after a raider who fell walks back to their place. Both
/// sides lose people, and the raiders fight on after the first fall.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn whom_the_player_sends_strikes_the_raiders_and_keeps_their_place() {
    let cache = seeded_cache("live-fight");
    let viewer = Viewer::with(None, 4, |engine| {
        engine.env("STRATEGY_DRIVE_CACHE", &cache.0);
    });
    let trace = include_str!("traces/live-fight.jsonl");
    let frames = show(viewer, trace);
    for f in &frames {
        assert!(f["editor_error"].is_null(), "{}", f["editor_error"]);
        assert!(f["script"]["failed"].is_null() && f["script"]["refused"].is_null());
    }
    let group = trace.lines().find(|l| l.contains(r#""control":"group""#));
    let group: Value = serde_json::from_str(group.unwrap()).unwrap();
    let called = group["people"].as_array().unwrap();
    let seen: Vec<_> = frames.iter().filter(|f| f["people"].is_array()).collect();
    let agent = |f: &Value, id: &Value| {
        let agents = f["traffic"]["agents"].as_array().unwrap();
        agents.iter().find(|a| &a["person"] == id).unwrap().clone()
    };
    let fallen = |f: &Value, kind: &str| {
        let people = f["people"].as_array().unwrap().iter();
        let lies = |p: &&Value| p["kind"] == kind && p["condition"]["left"] == 0;
        people.filter(lies).count()
    };
    // How far from where they hold somebody out on their feet is.
    let post = |a: &Value| {
        let at = &a["walk"]["position"];
        Some((at[0].as_f64()? - 126.).hypot(at[2].as_f64()? + 6.))
    };
    // All of them look out for raiders, and are one group.
    let one = agent(seen[0], &called[0])["called"]["group"].clone();
    for id in called {
        let a = agent(seen[0], id);
        assert!(one.is_u64() && a["called"]["group"] == one, "{id}");
        assert_eq!(a["strike"]["target"]["kinds"], json!(["stranger"]));
    }
    let last = seen.last().unwrap();
    assert!(fallen(last, "stranger") >= 1 && fallen(last, "villager") >= 1);
    let raider = seen.iter().position(|f| fallen(f, "stranger") > 0).unwrap();
    let agents = seen[raider]["traffic"]["agents"].as_array().unwrap().iter();
    let mut raiders = agents.filter(|a| a["person"].as_str().unwrap().starts_with("stranger"));
    assert!(raiders.any(|a| a["walk"].is_object() && !a["strike"].is_null()));
    // Somebody ran after a raider and is back where they hold, still looking out.
    let back = called.iter().any(|id| {
        let away = |f: &&Value| agent(f, id)["strike"]["prey"]["chase"] == true;
        let holds = |f: &Value| {
            let a = agent(f, id);
            let near = post(&a).is_some_and(|far| far < 6.);
            a["walk"]["phase"] == "stands" && near && a["strike"]["prey"].is_null()
        };
        let left = seen.iter().position(away);
        left.is_some_and(|l| seen[l.max(raider)..].iter().any(|f| holds(f)))
    });
    assert!(back);
}

/// Raiders struck in the hollow by day strike back, and then stand in the
/// hollow again with no order to strike: nobody else falls that day, their
/// voice orders nothing over the quiet hours, that night they go in by the way
/// round the palisade and strike whom they see, and those still in the
/// settlement before dawn are all back an hour after it. Meeting nobody inside,
/// they break the houses there and no wall of the palisade. What was lost reads
/// both sides' fallen and those houses.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn raiders_who_struck_back_by_day_go_back_and_raid_that_night() {
    let cache = seeded_cache("live-fight-day");
    let viewer = Viewer::with(None, 4, |engine| {
        engine.env("STRATEGY_DRIVE_CACHE", &cache.0);
    });
    let trace = include_str!("traces/live-fight-day.jsonl");
    let frames = show(viewer, trace);
    for (line, f) in trace.lines().zip(&frames) {
        assert!(f["editor_error"].is_null(), "{line}: {}", f["editor_error"]);
        assert!(f["script"]["failed"].is_null() && f["script"]["refused"].is_null());
    }
    let seen: Vec<_> = frames.iter().filter(|f| f["people"].is_array()).collect();
    let [fought, after, quiet, night, dawn, morning] = seen[..] else {
        panic!("{} inspections", seen.len());
    };
    let fallen = |f: &Value, kind: &str| {
        let people = f["people"].as_array().unwrap().iter();
        let lies = |p: &&Value| p["kind"] == kind && p["condition"]["left"] == 0;
        people.filter(lies).count()
    };
    // Every raider on their feet stands in the hollow and strikes nobody, and
    // some are on their feet.
    let home = |f: &Value| {
        let agents = f["traffic"]["agents"].as_array().unwrap().iter();
        let raiders = agents.filter(|a| a["person"].as_str().unwrap().starts_with("stranger"));
        let up: Vec<_> = raiders.filter(|a| a["walk"].is_object()).collect();
        assert!(!up.is_empty(), "no raider stands at {}", f["minute"]);
        up.iter().all(|a| {
            let at = &a["walk"]["position"];
            let off = (at[0].as_f64().unwrap() - 108.).hypot(at[2].as_f64().unwrap() - 2.);
            a["walk"]["phase"] == "stands" && off <= 7. && a["strike"].is_null()
        })
    };
    let minute = |f: &Value| f["minute"].as_u64().unwrap() % 1440;
    assert!(fallen(fought, "villager") == 1 && minute(fought) < 1080);
    assert!(home(after) && minute(after) < 1080);
    // From then until the raid their voice gives no order.
    let since = after["traffic"]["tick"].as_u64().unwrap();
    let orders = quiet["script"]["orders"].as_array().unwrap().iter();
    let voiced = |o: &&Value| o["by"]["voice"].is_array() && o["tick"].as_u64().unwrap() > since;
    assert!(orders.filter(&voiced).count() == 0 && (1080..1320).contains(&minute(quiet)));
    // That night they go in to strike whom they see before they strike a part.
    let orders = night["script"]["orders"].as_array().unwrap().iter();
    let raid: Vec<_> = orders.filter(&voiced).collect();
    assert!(minute(night) >= 1320 && !raid.is_empty());
    let first = raid.iter().find(|o| o["order"]["op"] == "strike").unwrap();
    assert!(first["order"]["target"]["kinds"].is_array(), "{first}");
    // Meeting nobody, they break what they see and go home once nothing is left.
    assert!(home(dawn) && minute(dawn) < 360);
    assert!(home(morning) && (360..=420).contains(&minute(morning)));
    // What was lost since the start names the fallen of both sides, and
    // houses broken but no wall.
    let lost = |key: &str, field: &str, of: &str| {
        let all = morning["losses"][key].as_array().unwrap().iter();
        all.filter(|l| l[field] == of).count() == 1
    };
    assert!(lost("fallen", "person", "plot6.1") && lost("fallen", "person", "stranger#1"));
    let broken = morning["losses"]["broken"].as_array().unwrap();
    let house = |b: &Value| b["site"].as_str().unwrap().starts_with("plot");
    assert!(!broken.is_empty() && broken.iter().all(house));
}

/// The siege starts with a settlement that is closed but for its gate. As it
/// starts the raiders walk in by that and break no wall. Once the player shuts
/// it at dusk they have no way in, break a panel of the palisade and go through.
/// Whoever is in the settlement before dawn is back in the hollow an hour after
/// it, and so is whoever ran out of houses to break before it. Once two of the
/// three lie fallen by day, after the band struck back, the last stays in the
/// hollow all night. Of two called to the gate one carries the
/// mark to stay whatever comes, and stays. The other is sent into the street once
/// the panel broke, and stands by what the player orders then.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn raiders_come_in_where_they_see_a_way_and_stop_at_dawn_or_beaten() {
    let trace = include_str!("traces/live-raiders.jsonl");
    let frames = play_branched(trace);
    for f in &frames {
        assert!(f["editor_error"].is_null(), "{}", f["editor_error"]);
        assert!(f["script"]["failed"].is_null() && f["script"]["refused"].is_null());
    }
    let loads: Vec<_> = (trace.lines().enumerate())
        .filter(|(_, line)| line.contains("\"load\""))
        .map(|(n, _)| n)
        .collect();
    let [as_is, shut, beaten, called, all] = loads[..] else {
        panic!("{loads:?}");
    };
    let seen = |from: usize, to: usize| -> Vec<&Value> {
        (frames[from..to].iter())
            .filter(|f| f["people"].is_array())
            .collect()
    };
    let voiced = |f: &Value| -> Vec<Value> {
        let orders = f["script"]["orders"].as_array().unwrap().iter();
        orders
            .filter(|o| o["by"]["voice"].is_array())
            .cloned()
            .collect()
    };
    let walls = |f: &Value| -> Vec<String> {
        let orders = voiced(f).into_iter();
        let site = |o: Value| Some(o["order"]["target"]["part"]["site"].as_str()?.to_owned());
        orders.filter_map(site).collect()
    };
    // Where each raider on their feet stands, and whether they strike. Some
    // are on their feet.
    let raiders = |f: &Value| -> Vec<(f64, f64, bool, bool)> {
        let agents = f["traffic"]["agents"].as_array().unwrap().iter();
        let raiders = agents.filter(|a| a["person"].as_str().unwrap().starts_with("stranger"));
        let up: Vec<_> = (raiders.filter(|a| a["walk"].is_object()))
            .map(|a| {
                let at = &a["walk"]["position"];
                let stands = a["walk"]["phase"] == "stands";
                let x = at[0].as_f64().unwrap();
                (x, at[2].as_f64().unwrap(), stands, a["strike"].is_null())
            })
            .collect();
        assert!(!up.is_empty(), "no raider stands at {}", f["minute"]);
        up
    };
    let home = |f: &Value| {
        let near = |x: f64, z: f64| (x - 108.).hypot(z - 2.) <= 7.;
        raiders(f)
            .iter()
            .all(|&(x, z, stands, calm)| near(x, z) && stands && calm)
    };
    // Inside the palisade, which runs north and south at x = 119.
    let inside = |f: &Value| raiders(f).iter().all(|&(x, ..)| x > 119.5);
    let minute = |f: &Value| f["minute"].as_u64().unwrap() % 1440;

    let unharmed = |f: &Value| f["valley"]["harm"].as_array().unwrap().is_empty();
    let [night, dawn, morning] = seen(as_is, shut)[..] else {
        panic!("as it starts");
    };
    assert!(minute(night) >= 1320 && walls(night).is_empty() && inside(night));
    assert!(unharmed(night));
    assert!(minute(dawn) < 360 && !home(dawn));
    assert!((360..=420).contains(&minute(morning)) && home(morning));

    let [night, late] = seen(shut, beaten)[..] else {
        panic!("with the gate shut");
    };
    assert_eq!(night["roads"]["gates"]["watch-gate1"], true);
    // What broke first is the wall they were told to strike, and after it only
    // houses inside.
    assert!((300..360).contains(&minute(late)));
    let broken = late["losses"]["broken"].as_array().unwrap().iter();
    let broken: Vec<_> = broken.map(|b| b["site"].as_str().unwrap()).collect();
    assert!(walls(night).iter().any(|s| s == broken[0]), "{broken:?}");
    let house = |b: &&str| b.starts_with("plot");
    assert!(broken[1..].iter().all(house), "{broken:?}");

    let [fought, night] = seen(beaten, called)[..] else {
        panic!("beaten");
    };
    assert_eq!(raiders(fought).len(), 1);
    let kinds = |o: &Value| o["order"]["target"]["kinds"].is_array();
    assert!(voiced(fought).iter().any(kinds));
    let since = fought["traffic"]["tick"].as_u64().unwrap();
    let later = voiced(night)
        .into_iter()
        .filter(|o| o["tick"].as_u64().unwrap() > since);
    assert!(later.into_iter().all(|o| o["order"]["op"] == "group"));
    assert!(minute(night) >= 1320 && home(night) && unharmed(night));

    let [broken, later] = seen(called, all)[..] else {
        panic!("with some called");
    };
    let agent = |f: &Value, id: &str| {
        let agents = f["traffic"]["agents"].as_array().unwrap();
        agents.iter().find(|a| a["person"] == id).unwrap().clone()
    };
    // Whether each of the two outside is to be at the gate.
    let posts = |f: &Value| {
        ["plot9.1", "plot9.2"]
            .map(|id| agent(f, id)["strike"]["post"] == json!({"ground": [134.0, -31.0]}))
    };
    assert_eq!(posts(broken), [true, false]);
    assert_eq!(posts(later), [true, true]);
    // The two whom the gate shut in were called as well: they go to the street
    // by the same order, and not out through the breach.
    let group = |id: &str| agent(broken, id)["called"]["group"].clone();
    assert!(
        ["plot6.1", "plot6.2"]
            .iter()
            .all(|id| group(id) == group("plot9.2"))
    );

    // Everybody called and alive at dawn stands down, more than one order has
    // steps for.
    let [night, morning] = seen(all, frames.len())[..] else {
        panic!("with all called");
    };
    let strike = |f: &Value| {
        let agents = f["traffic"]["agents"].as_array().unwrap().iter();
        let ours = |a: &&Value| {
            a["person"]
                .as_str()
                .is_some_and(|id| id.starts_with("plot"))
        };
        agents
            .filter(ours)
            .filter(|a| a["strike"].is_object())
            .count()
    };
    assert!(
        minute(night) < 360 && strike(night) == 24,
        "{}",
        strike(night)
    );
    assert!(minute(morning) <= 380 && strike(morning) == 0);
}

/// A script orders a broken panel up again, and shuts a gate on a scout's news
/// until that is old. Keep stocked adds nothing to a repair, orders that cannot
/// be followed change nothing, and without a script nothing is ordered.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_script_orders_a_repair_and_keeps_a_gate() {
    let trace = include_str!("traces/live-gatekeeper.jsonl");
    let frames = play_branched(trace);
    for f in &frames {
        assert!(f["editor_error"].is_null(), "{}", f["editor_error"]);
        assert!(f["script"]["failed"].is_null() && f["script"]["refused"].is_null());
    }
    let loads: Vec<_> = (trace.lines().enumerate())
        .filter(|(_, line)| line.contains("\"load\""))
        .map(|(n, _)| n)
        .collect();
    let [stocked, refused, without] = loads[..] else {
        panic!("{loads:?}");
    };
    let shut = |f: &Value| f["roads"]["gates"]["wall1-gate1"] == true;
    let no = |f: &Value| f["script"]["order_refused"]["reason"].as_str().is_some();
    let given = |frames: &[Value]| -> Vec<Value> {
        let orders = frames.last().unwrap()["script"]["orders"].as_array();
        orders.cloned().unwrap_or_default()
    };

    let kept = &frames[..stocked];
    let on = |op: &str, news: &str| {
        let orders = given(kept);
        let on = |o: &&Value| o["order"]["op"] == op && !o["by"]["on"][news].is_null();
        orders.iter().filter(on).count()
    };
    assert_eq!(on("order_work", "tick"), 1, "{:?}", given(kept));
    assert!(on("gate_closure", "sighting") > 0 && on("gate_closure", "tick") > 0);
    // What the player opens stays open on the same news, until they undo it.
    // Then the script's word holds, and it opens the gate when that is old.
    let line = |what: &str| trace.lines().position(|line| line.contains(what)).unwrap();
    let (open, undo) = (line("\"action\":\"open\""), line("Ctrl+Z"));
    assert!(kept[..open].iter().any(shut) && !kept[open + 1..undo].iter().any(shut));
    assert!(kept[undo + 1..].iter().any(shut) && !shut(&kept[stocked - 1]));
    assert!(!kept.iter().any(no));

    // The answer to a load still shows what was before it.
    let stocks = &frames[stocked + 1..refused];
    let more = |o: &Value| o["order"]["op"] == "reorder";
    assert!(!stocks.iter().any(no) && given(stocks).iter().all(more));
    // Not even what was ordered beside them: the panel stands, and somebody is
    // in the gateway.
    let vain = &frames[refused + 1..without];
    for about in ["watch2-b3", "wall1-gate1"] {
        let refused = |f: &Value| {
            let tried = &f["script"]["order_refused"]["tried"][0]["order"];
            tried.to_string().contains(about)
        };
        assert!(vain.iter().any(refused), "{about}");
    }
    for frames in [vain, &frames[without + 1..]] {
        assert!(given(frames).is_empty(), "{:?}", given(frames));
        assert!(!frames.iter().any(shut));
    }
    assert!(!frames[without + 1..].iter().any(no));
}

/// The orders of the rule in force on a frame, by what they are.
#[cfg(feature = "viewer")]
fn ordered<'a>(f: &'a Value, op: &str) -> Vec<&'a Value> {
    let orders = f["script"]["orders"].as_array();
    let given = orders.into_iter().flatten();
    given
        .filter(|o| o["order"]["op"] == op && o["by"].is_object())
        .collect()
}

/// A stranger fells the baker. The script gives the bakery to somebody else,
/// who bakes on with the last fuel. Without it nobody gets it.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_script_gives_the_place_of_the_fallen_to_somebody_else() {
    let trace = include_str!("traces/live-stand-in.jsonl");
    let frames = play(trace);
    for f in &frames {
        let script = &f["script"];
        let wrong = [
            &f["editor_error"],
            &script["order_refused"],
            &script["failed"],
        ];
        assert!(wrong.iter().all(|w| w.is_null()), "{wrong:?}");
    }
    let load = trace
        .lines()
        .position(|line| line.contains("\"load\""))
        .unwrap();
    let baked = |f: &Value| f["traffic"]["supply"]["production"][1]["finished"].as_u64();
    let kept = &frames[load - 1];
    let given = ordered(kept, "employ");
    assert!(!given.is_empty());
    let without = frames.last().unwrap();
    assert!(ordered(without, "employ").is_empty());
    assert!(baked(kept) > baked(without));
}

/// A script has a workshop and a piece of wall built as work. The workshop joins
/// the delivery that runs and works, and a gate is fitted into the palisade. A
/// place that is taken and a building in the river are refused, with what was
/// ordered beside them.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_script_has_a_wall_and_a_workshop_built() {
    let trace = include_str!("traces/live-script-build.jsonl");
    let frames = play(trace);
    for f in &frames {
        assert!(f["editor_error"].is_null() && f["script"]["failed"].is_null());
    }
    let refused = |f: &Value| !f["script"]["order_refused"].is_null();
    let vain = trace
        .lines()
        .position(|line| line.contains("order.reorder"));
    let (built, vain) = frames.split_at(vain.unwrap());
    assert!(!built.iter().any(refused));
    let phases = |f: &Value| -> Vec<Value> {
        let works = f["traffic"]["supply"]["works"].as_array();
        let phase = works.into_iter().flatten().map(|w| w["phase"].clone());
        phase.collect()
    };
    let first = built.iter().find(|f| !phases(f).is_empty()).unwrap();
    assert_eq!(phases(first), ["gathers", "gathers"]);
    assert_eq!(ordered(first, "order_work").len(), 2);
    let last = built.last().unwrap();
    assert_eq!(phases(last), ["stands"; 3], "the gate too");
    let shop = &last["traffic"]["supply"]["production"];
    let shop = shop
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["site"] == "shop");
    assert!(shop.unwrap()["finished"].as_u64() > Some(0));
    let tries: Vec<_> = (vain.iter().filter(|f| !f["png_base64"].is_null())).collect();
    assert_eq!(tries.len(), 2);
    for (f, op) in tries.into_iter().zip(["employ", "order_work"]) {
        let tried = &f["script"]["order_refused"]["tried"];
        assert_eq!(tried[0]["order"]["op"], op, "{tried}");
    }
    for op in ["reorder", "employ", "order_work"] {
        let more = |f: &Value| ordered(f, op).len() > ordered(last, op).len();
        assert!(!vain.iter().any(more), "{op}");
    }
}

/// At a window's pace a slow script holds the clock and nothing else. What
/// the player orders meanwhile comes after what the script orders.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_script_that_thinks_holds_the_clock_and_not_the_view() {
    let frames = play(include_str!("traces/live-thinking.jsonl"));
    assert!(frames.iter().all(|f| f["editor_error"].is_null()));
    let hearing = |f: &Value| f["script"]["hearing_ms"].as_u64();
    let first = frames.iter().position(|f| hearing(f).is_some()).unwrap();
    let last = frames.iter().rposition(|f| hearing(f).is_some()).unwrap();
    let held = &frames[first..=last];
    assert!(held.iter().all(|f| f["playing"] == true
        && f["traffic"]["tick"] == held[0]["traffic"]["tick"]
        && f["script"]["orders"].is_null()));
    assert_ne!(
        held[0]["camera"]["target"],
        frames[last]["camera"]["target"]
    );
    // Both on the tick that the clock stood at.
    let end = frames.last().unwrap();
    let labels = end["labels"].as_array().unwrap();
    let row = |order: &str, by: &str| {
        let is = |l: &Value| {
            l[0].as_str()
                .is_some_and(|l| l.contains(order) && l.contains(by))
        };
        (labels.iter().position(is)).unwrap_or_else(|| panic!("{order} {by}"))
    };
    assert!(row("· reorder", "← edited") < row("· duty", "← player"));
    let orders = &end["script"]["orders"];
    assert_eq!(orders[0]["tick"], held[0]["traffic"]["tick"]);
    let off = |f: &Value| {
        let agents = f["traffic"]["agents"].as_array().unwrap();
        (agents.iter()).any(|a| a["person"] == "plot12.1" && a["off"] == true)
    };
    assert!(!off(&frames[last]) && off(end));
}

/// The roadmap's exit check, in the default valley.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn scripts_take_over_during_live_play_and_a_broken_one_does_not() {
    let end = |f: &Value| {
        let requests = f["traffic"]["supply"]["requests"].as_array().unwrap();
        let delivered = requests.iter().map(|r| r["delivered"].as_u64().unwrap());
        (f["traffic"]["tick"].clone(), delivered.collect::<Vec<_>>())
    };
    let shortage = r#"{"op":"wait_for","until":{"state":"shortage"},"max_frames":3600}"#;
    let named = |name: &str| {
        let script = json!({"op":"control","control":"apply_script","script":{"named":name}});
        play(&format!("{script}\n{shortage}"))
    };
    // Prime the shared baked valley once before fanning out the 5 subprocesses.
    let _ = valley_cache();
    let (built_in, full, script_frames, rules_frames, needs_frames) = std::thread::scope(|s| {
        let full = s.spawn(|| named("full_loads"));
        let script_frames = s.spawn(|| play(include_str!("traces/live-script.jsonl")));
        let rules_frames = s.spawn(|| play(include_str!("traces/live-rules.jsonl")));
        let needs_frames = s.spawn(|| play(include_str!("traces/live-needs.jsonl")));
        let built_in = play(shortage);
        (
            built_in,
            full.join().unwrap(),
            script_frames.join().unwrap(),
            rules_frames.join().unwrap(),
            needs_frames.join().unwrap(),
        )
    });
    assert_eq!(full[0]["script"]["running"]["name"], "full_loads");
    assert_eq!(end(&full[1]), end(&built_in[0]));

    let frames = script_frames;
    let ran = |f: &Value| f["script"]["running"]["name"].clone();
    let refused = frames
        .iter()
        .position(|f| f["script"]["refused"].is_object())
        .expect("the broken edit is refused");
    let (before, after) = (&frames[refused - 1], &frames[refused + 1]);
    assert_eq!(
        (ran(before), ran(after)),
        ("one_carrier".into(), "one_carrier".into())
    );
    assert!(
        after["playing"] == true
            && after["traffic"]["tick"].as_u64() > before["traffic"]["tick"].as_u64()
    );
    // A slower rule brings the same loaves, though not to the same houses.
    let ((late, slow), (tick, own)) = (end(frames.last().unwrap()), end(&built_in[0]));
    assert_eq!(slow[..3], own[..3]);
    assert_eq!(slow.iter().sum::<u64>(), own.iter().sum::<u64>());
    assert!(late.as_u64() > tick.as_u64());

    // An arrival leads to an order, a wrong type is refused with its line,
    // and a loop that never ends gives way to the script before it.
    let frames = rules_frames;
    let refused = |f: &Value| f["script"]["refused"]["reason"].as_str().map(str::to_owned);
    let refused = frames.iter().find_map(refused).unwrap();
    assert!(refused.starts_with("line 3: "), "{refused}");
    let script = &frames.last().unwrap()["script"];
    assert_eq!(script["running"]["name"], "keep_stocked");
    let failed = script["failed"]["tick"].as_u64().unwrap();
    let orders = script["orders"].as_array().unwrap();
    assert!(orders.iter().all(|o| {
        o["order"]["op"] == "reorder"
            && o["by"]["script"] == "keep_stocked"
            && o["by"]["on"]["arrival"]["tick"] == o["tick"]
    }));
    let at = |o: Option<&Value>| o.unwrap()["tick"].as_u64().unwrap();
    assert!(at(orders.first()) < failed && failed < at(orders.last()));

    // A house goes short while the carriers are off the job, and is fed once
    // they are back. What it lacks is on order by itself.
    let frames = needs_frames;
    assert!(frames.iter().all(|f| f["editor_error"].is_null()));
    // Every house misses the same meal, each for want of a carrier on its order.
    let short = |f: &&Value| f["unmet"]["latest"].is_array();
    let first = frames.iter().find(short).unwrap();
    for lack in first["unmet"]["latest"].as_array().unwrap() {
        let order = lack["order"].as_u64().unwrap() as usize;
        let to = &first["traffic"]["supply"]["requests"][order]["to"];
        assert_eq!((to, &lack["cause"]), (&lack["site"], &json!("no_carrier")));
    }
    // The card's button is the player's order, with no script behind it.
    let clicked = include_str!("traces/live-needs.jsonl")
        .lines()
        .position(|line| line.contains("Order +1 bread"))
        .unwrap();
    let ordered = |f: &Value| f["traffic"]["supply"]["requests"][3]["units"].as_u64();
    let before = ordered(&frames[clicked - 1]).unwrap();
    // What the house lacked was on order before, so the script that feeds the
    // short had nothing to add.
    let script = &frames[clicked - 1]["script"];
    assert_eq!(script["running"]["name"], "feed_the_short");
    assert!(script["orders"].is_null() && Some(before) > ordered(&frames[0]));
    assert_eq!(ordered(&frames[clicked + 1]), Some(before + 1));
    // The next loaves go to those who have had none yet.
    let delivered = |to: &str| {
        let requests = &frames.last().unwrap()["traffic"]["supply"]["requests"];
        let mut requests = requests.as_array().unwrap().iter();
        requests
            .find(|r| r["to"] == to && r["good"] == "bread")
            .unwrap()["delivered"]
            .as_u64()
    };
    assert!(delivered("plot4") == Some(2) && delivered("plot5") > Some(0));
}

/// A house asks for who lives there. Nobody is fed where a house was, and those
/// who lived there go short by name; one who fell needs nothing more.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_house_asks_for_its_people_and_whoever_has_none_goes_short_by_name() {
    let frames = play(include_str!("traces/live-own-needs.jsonl"));
    assert!(frames.iter().all(|f| f["editor_error"].is_null()));
    let parts: Vec<_> = frames.iter().filter(|f| f["people"].is_array()).collect();
    let [morning, vacated, fell, later] = parts[..] else {
        panic!("{} parts", parts.len());
    };
    // Who eats what is at a site, and who of those that live there could.
    let eat = |f: &Value, site: Option<&str>| {
        let board = &f["traffic"]["supply"];
        let eaters = board["eaters"].as_array().unwrap().iter();
        let theirs = eaters.filter(|e| {
            let at = e["at"]
                .as_u64()
                .map(|at| &board["needs"][at as usize]["site"]);
            e["schedule"].is_object() && at.and_then(Value::as_str) == site
        });
        Vec::from_iter(theirs.map(|e| e["person"].clone()))
    };
    let (house, home) = (Some("plot10"), Some("plot12"));
    let theirs = eat(morning, house);
    assert!(theirs.len() > 1 && eat(vacated, house).is_empty());
    assert_eq!(eat(vacated, None), theirs);
    let orders = later["traffic"]["supply"]["requests"].as_array().unwrap();
    assert!(orders.iter().any(|r| r["to"] == "plot10"));
    let brought = |f: &Value| {
        let all = f["traffic"]["supply"]["requests"]
            .as_array()
            .unwrap()
            .clone();
        let to = all.into_iter().filter(|r| r["to"] == "plot10");
        to.map(|r| r["delivered"].as_u64().unwrap()).sum::<u64>()
    };
    assert_eq!(brought(vacated), brought(later));

    assert_eq!(eat(fell, home).len() + 1, eat(morning, home).len());
    assert!(!eat(fell, home).contains(&json!("plot12.2")));

    let lacks = later["unmet"]["latest"].as_array().unwrap();
    let homeless = |l: &&Value| l["cause"] == "no_home";
    let short: Vec<_> = lacks.iter().filter(homeless).collect();
    assert!(!short.is_empty());
    for lack in short {
        assert!(theirs.contains(&lack["person"]) && lack["site"].is_null());
    }
}

/// The day after the first, with no script: the houses are fed from what is
/// made while they eat. Work stops for want of grain or of the miller, says
/// so, and goes on by itself once they are there.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_second_day_is_fed_and_work_waits_only_for_what_lacks() {
    let frames = play(include_str!("traces/live-two-days.jsonl"));
    let parts: Vec<_> = frames.iter().filter(|f| f["people"].is_array()).collect();
    let [evening, morning, dry, refused, hungry, idle, ordered, fed] = parts[..] else {
        panic!("{} parts", parts.len());
    };
    let supply = |f: &Value, what: &str| f["traffic"]["supply"][what].as_array().unwrap().clone();
    let made = |f: &Value| {
        let jobs = supply(f, "production").into_iter();
        Vec::from_iter(jobs.map(|p| p["finished"].as_u64().unwrap()))
    };
    let more = |a: &Value, b: &Value| made(a).iter().zip(made(b)).all(|(a, b)| *a < b);
    assert!(more(evening, morning) && more(idle, fed));
    assert_eq!(made(dry), made(idle));

    // An order that nothing would come of is refused with what lacks, and
    // taken once there is grain.
    let to_the_mill = |f: &Value| {
        let mut all = supply(f, "requests").into_iter();
        all.find(|r| r["to"] == "plot2" && r["good"] == "bread")
    };
    let why = refused["editor_error"].as_str().unwrap();
    assert!(
        why.contains("plot1") && to_the_mill(refused).is_none(),
        "{why}"
    );
    assert!(to_the_mill(ordered).is_some());
    assert_eq!(to_the_mill(fed).unwrap()["delivered"], 1);

    // The house that eats too fast goes short, first for grain and then for
    // the miller. Every other meal of both days is there.
    let last = |f: &Value| {
        f["unmet"]["latest"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone()
    };
    let (grain, miller) = (last(hungry), last(idle));
    assert_eq!(
        (&grain["cause"], &grain["cause_site"]),
        (&json!("nothing_coming"), &json!("plot1"))
    );
    assert_eq!(
        (&miller["cause"], &miller["cause_site"]),
        (&json!("no_worker"), &json!("plot2"))
    );
    for (then, now) in supply(morning, "needs").iter().zip(supply(fed, "needs")) {
        assert!(now["met"].as_u64() > then["met"].as_u64());
        assert!(now["missed"] == 0 || now["site"] == "plot4", "{now}");
    }
}

/// The roadmap's exit check of rules and saves, in the default valley: a load
/// brings back the rule of the save with the people and the cargo, here and
/// in another process, whatever was applied since. The later text stays in
/// the editor, and a broken one does not stop play.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_save_brings_back_its_rule_and_plays_on_to_the_same_stock() {
    let cache = seeded_cache("rule-save");
    let drive = |lines: &str| {
        let viewer = Viewer::with(None, 4, |engine| {
            engine.env("STRATEGY_DRIVE_CACHE", &cache.0);
        });
        show(viewer, lines)
    };
    let trace = include_str!("traces/live-rule-save.jsonl");
    let at = |what: &str| trace.lines().position(|line| line.contains(what)).unwrap();
    let (save, load) = (at(r#""control":"save""#), at(r#""control":"load""#));
    let frames = drive(trace);
    let rule = |f: &Value| f["script"]["running"].clone();
    // The tick, the people where they are, the crews and their loads, the
    // stock and what is asked for.
    let stands = |f: &Value| f["traffic"].clone();
    let tick = |f: &Value| f["traffic"]["tick"].as_u64();
    let shown = |f: &Value, what: &str| {
        let mut labels = f["labels"].as_array().unwrap().iter();
        labels.any(|l| l[0].as_str().unwrap().contains(what))
    };

    let saved = &frames[save];
    assert_eq!(rule(saved)["name"], "keep_stocked");
    let agents = saved["traffic"]["agents"].as_array().unwrap();
    assert!(agents.iter().any(|a| a["state"] == "walking"));
    let orders = &saved["script"]["orders"];
    assert_eq!(orders[0]["by"]["script"], "keep_stocked");
    let asked = orders[0]["order"]["request"].as_u64().unwrap() as usize;
    let request = &saved["traffic"]["supply"]["requests"][asked];
    assert!(request["delivered"].as_u64() < request["units"].as_u64());
    let later = &frames[load - 1];
    assert_eq!(rule(later)["name"], "edited");
    assert_ne!(stands(later), stands(saved));
    let loaded = &frames[load + 1];
    let alone_lines: Vec<_> = trace
        .lines()
        .take(save)
        .chain(trace.lines().last())
        .collect();
    let alone_trace = alone_lines.join("\n");
    let (back, alone) = std::thread::scope(|s| {
        let alone = s.spawn(|| {
            let alone_cache = seeded_cache("rule-save-alone");
            let viewer = Viewer::with(None, 4, |engine| {
                engine.env("STRATEGY_DRIVE_CACHE", &alone_cache.0);
            });
            show(viewer, &alone_trace)
        });
        let back = drive(
            r#"{"op":"control","control":"drawer","panel":"script"}
{"op":"control","control":"load","slot":"slot1"}
{"op":"settle"}
{"op":"capture"}
{"op":"control","control":"speed","rate":4}
{"op":"wait_for","until":{"state":"shortage"},"max_frames":3600}"#,
        );
        (back, alone.join().unwrap())
    });
    for f in [loaded, &back[2]] {
        assert_eq!((rule(f), stands(f)), (rule(saved), stands(saved)));
        assert_eq!(&f["script"]["orders"], orders);
        assert!(f["playing"] == false && f["script"]["unfit"].is_null());
        assert!(shown(f, "Running: Keep stocked"));
    }
    let kept = "One carrier at a time";
    assert!(shown(loaded, kept) && !shown(&back[3], kept));

    let broken = load
        + frames[load..]
            .iter()
            .position(|f| f["script"]["refused"].is_object())
            .unwrap();
    let after = &frames[broken + 1];
    assert_eq!(rule(after), rule(saved));
    assert!(after["playing"] == true && tick(after) > tick(&frames[broken]));

    let end = |f: &Value| {
        let supply = &f["traffic"]["supply"];
        (supply["stock"].clone(), supply["requests"].clone())
    };
    let never_saved = end(alone.last().unwrap());
    for f in [frames.last().unwrap(), back.last().unwrap()] {
        assert_eq!(end(f), never_saved);
        // The rule had more to say after the save.
        let given = f["script"]["orders"].as_array().unwrap();
        assert!(given.last().unwrap()["tick"].as_u64() > tick(saved));
    }

    // Without the checker it loads on the built-in rule. A save over the slot
    // keeps the text, and with the checker back the player can apply it.
    let mut viewer = Viewer::with(None, 4, |engine| {
        engine.env("STRATEGY_DRIVE_CACHE", &cache.0);
        engine.env("STRATEGY_DISPATCH_CHECK", cache.0.join("nowhere"));
    });
    viewer.send(json!({"op":"control","control":"load","slot":"slot1"}));
    let lost = viewer.send(json!({"op":"settle"}));
    viewer.send(json!({"op":"control","control":"save","slot":"slot1"}));
    drop(viewer);
    let again = drive(
        r#"{"op":"control","control":"drawer","panel":"script"}
{"op":"control","control":"load","slot":"slot1"}
{"op":"settle"}
{"op":"click","label":"Apply script"}
{"op":"settle"}"#,
    );
    for (f, refused) in [(&lost, true), (&again[2], false)] {
        assert_eq!(rule(f)["name"], "built_in");
        let left = &f["script"]["unfit"][0];
        assert_eq!(left["source"], rule(saved)["source"]);
        assert_eq!(left["reason"].is_string(), refused);
    }
    let script = &again[4]["script"];
    assert_eq!(script["running"]["name"], "keep_stocked");
    assert!(script["unfit"].is_null());
}

/// Marks in the default valley: three people get the levy mark on their
/// cards, a rule musters whoever carries it at dusk, and the player moves it
/// by day to one who has no work. Each is told once. A save, the Apply of
/// another rule and a load bring back the marks and the muster as they were
/// saved, and at dawn the levy stands down. With everybody marked the rule
/// calls them in waves, inside the steps of a tick.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_rule_musters_whoever_the_player_marked_and_a_load_keeps_the_marks() {
    let trace = include_str!("traces/live-marks.jsonl");
    let frames = play(trace);
    let lines: Vec<_> = trace.lines().collect();
    let at = |what: &str| lines.iter().position(|line| line.contains(what)).unwrap();
    let after = |from: usize, what: &str| {
        from + lines[from..].iter().position(|l| l.contains(what)).unwrap()
    };
    let levy = |f: &Value| -> Vec<String> {
        let people = f["marks"]["people"].as_object();
        let on = people
            .into_iter()
            .flatten()
            .filter(|(_, marks)| marks.as_array().unwrap().iter().any(|m| m == "levy"));
        on.map(|(id, _)| id.clone()).collect()
    };
    let called = |f: &Value| -> Vec<String> {
        let groups = f["groups"].as_array().into_iter().flatten();
        let people = groups.flat_map(|g| g["people"].as_array().unwrap());
        let mut ids: Vec<_> = people
            .map(|p| p["resident"].as_str().unwrap().to_owned())
            .collect();
        ids.sort();
        ids
    };
    for f in &frames {
        assert!(f["editor_error"].is_null(), "{}", f["editor_error"]);
        assert!(f["script"]["failed"].is_null(), "{}", f["script"]["failed"]);
    }
    assert!(levy(&frames[0]).is_empty());
    let marked = &frames[at(r#""id":null"#) - 1];
    assert_eq!(levy(marked), ["plot4.1", "plot4.3", "plot5.2"]);
    let moved = ["plot4.1", "plot4.3", "plot6.1"];
    let save = at(r#""control":"save""#);
    let saved = &frames[save - 1];
    assert_eq!(
        (levy(saved), called(saved)),
        (
            moved.map(String::from).to_vec(),
            moved.map(String::from).to_vec()
        )
    );
    let cleared = &frames[after(save, r#""op":"inspect""#)];
    assert!(levy(cleared).is_empty() && cleared["script"]["running"]["name"] == "keep_stocked");
    let load = at(r#""control":"load""#);
    let loaded = &frames[after(load, r#""op":"inspect""#)];
    assert_eq!((levy(loaded), called(loaded)), (levy(saved), called(saved)));
    assert_eq!(loaded["script"]["running"]["name"], "marked_levy");
    let everyone = at(r#""people":["plot12.1""#);
    let dawn = &frames[everyone - 1];
    assert!(called(dawn).is_empty() && levy(dawn) == levy(saved));
    // Told again, they would be of a new group.
    let groups = frames[..everyone].iter();
    let groups = groups.flat_map(|f| f["groups"].as_array().into_iter().flatten());
    let numbers: std::collections::BTreeSet<_> = groups.map(|g| g["group"].as_u64()).collect();
    assert_eq!(numbers.len(), 1, "{numbers:?}");
    let night = frames.last().unwrap();
    assert_eq!(night["script"]["running"]["name"], "marked_levy");
    assert!(called(night).len() > 8, "{:?}", called(night));
}

/// A wall with a breach and a shut gate, and a house half built, stand after
/// a load in another process as they stood at the save. Undo takes back the
/// same edits there, and the delivery ends as the one that was never saved.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_town_stands_in_another_process_as_it_was_saved() {
    let cache = seeded_cache("town-save");
    let drive = |lines: &[&str]| {
        let viewer = Viewer::with(None, 4, |engine| {
            engine.env("STRATEGY_DRIVE_CACHE", &cache.0);
        });
        show(viewer, &lines.join("\n"))
    };
    let trace: Vec<_> = include_str!("traces/live-town-save.jsonl")
        .lines()
        .collect();
    let save = trace.iter().position(|line| line.contains(r#""save""#));
    let (before, after) = trace.split_at(save.unwrap());
    let (here, anew, never) = std::thread::scope(|s| {
        let never = s.spawn(|| {
            let never_cache = seeded_cache("town-save-never");
            let viewer = Viewer::with(None, 4, |engine| {
                engine.env("STRATEGY_DRIVE_CACHE", &never_cache.0);
            });
            show(viewer, &[before, &after[1..]].concat().join("\n"))
        });
        let here = drive(&trace);
        let load = r#"{"op":"control","control":"load","slot":"slot1"}"#;
        let anew = drive(&[&[trace[0], load], &after[1..]].concat());
        (here, anew, never.join().unwrap())
    });

    let here = &here[before.len() + 1..];
    let town = |f: &Value| {
        let roads = &f["roads"];
        let of = ["lines", "gates", "reaches", "undo_depth", "undone"];
        // What is drawn of it: a breach is in no list.
        (
            of.map(|key| roads[key].clone()),
            f["stats"]["triangles"].clone(),
        )
    };
    for (n, f) in here.iter().enumerate() {
        for (run, other) in [("anew", &anew[2 + n]), ("never", &never[before.len() + n])] {
            assert!(f["editor_error"].is_null(), "{}", f["editor_error"]);
            assert_eq!(town(f), town(other), "{run}: {}", after[1 + n]);
            assert!(f["traffic"] == other["traffic"], "{run}: {}", after[1 + n]);
        }
    }
    let stills: Vec<_> = here
        .iter()
        .filter(|f| f["png_base64"].is_string())
        .collect();
    let [saved, open, whole, end] = stills[..] else {
        panic!("{} stills", stills.len());
    };
    let shut = |f: &Value| f["roads"]["gates"]["wall1-gate1"].as_bool();
    assert_eq!([saved, open].map(shut), [Some(true), Some(false)]);
    assert_eq!(whole["roads"]["undone"], "wall1-b4");
    assert_ne!(town(whole).1, town(open).1, "the breach is seen");
    let house = |f: &Value| f["traffic"]["supply"]["works"][0]["phase"].clone();
    assert_eq!([saved, end].map(house), ["runs", "stands"]);
}

#[cfg(feature = "viewer")]
const RIVER: &str = include_str!("../scenes/river.jsonl");

/// Write a revision of a valley, and have the engine describe it.
#[cfg(feature = "viewer")]
fn describe(root: &Path, name: &str, plan: &str, script: Option<&str>) -> Value {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plan.jsonl"), plan).unwrap();
    if let Some(script) = script {
        fs::write(dir.join("rules.luau"), script).unwrap();
    }
    let mut engine = Command::new(ENGINE)
        .env_remove("STRATEGY_DISPATCH_CHECK")
        .env("STRATEGY_DISPATCH_CACHE", dispatch_cache())
        .arg("--scenario")
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let ask = json!({"op":"describe_scenario","revision":name});
    writeln!(engine.stdin.take().unwrap(), "{ask}").unwrap();
    let reply = engine.wait_with_output().unwrap().stdout;
    serde_json::from_slice(&reply).unwrap()
}

/// The game that the player picks brings its raiders, its stock, its hour and
/// its rule. Another start is a plan and a script, and one whose opening is
/// refused leaves the valley as it is.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_new_game_opens_on_what_its_start_brings() {
    let cache = seeded_cache("starts");
    let root = cache.0.join("strategy-engine/revisions");
    let one_carrier = include_str!("../assets/scripts/one-carrier.luau");
    for (name, site) in [("evening", "plot3"), ("nowhere", "plot99")] {
        let opening = [
            json!({"op":"set_time","minute":1200}),
            json!({"op":"put_person","kind":"villager","at":[120,-20]}),
            json!({"op":"restock","stock":{"site":site,"good":"fuel","units":3}}),
            json!({"op":"gate_closure","id":"watch-gate1","action":"close"}),
        ];
        let plan = format!("{RIVER}\n{}\n", opening.map(|o| o.to_string()).join("\n"));
        let manifest = &describe(&root, name, &plan, Some(one_carrier))["manifest"];
        fs::write(root.join(name).join("manifest.json"), manifest.to_string()).unwrap();
    }
    // The siege as its trace begins it, up to the first look.
    let trace = include_str!("traces/live-siege.jsonl");
    let look = trace.lines().position(|line| line.contains("inspect"));
    let lines: Vec<_> = trace.lines().take(look.unwrap() + 1).collect();
    let mut viewer = Viewer::with(None, 4, |engine| {
        engine.env("STRATEGY_DRIVE_CACHE", &cache.0);
    });
    let frames = send_lines(&mut viewer, &lines);
    for (line, f) in lines.iter().zip(&frames) {
        assert!(f["editor_error"].is_null(), "{line}: {}", f["editor_error"]);
    }
    let put = |f: &Value| {
        let mut people = f["people"].as_array().unwrap().clone();
        people.retain(|p| p["id"].as_str().unwrap().contains('#'));
        people
    };
    let units = |f: &Value, good: &str| {
        let stock = f["traffic"]["supply"]["stock"].as_array().unwrap();
        let here = |s: &&Value| s["site"] == "plot3" && s["good"] == good;
        stock.iter().find(here).unwrap()["units"].as_u64().unwrap()
    };
    let minute = |f: &Value| f["minute"].as_u64().unwrap();
    let began = |f: &Value| f["script"]["began"]["revision"].clone();

    let morning = frames.last().unwrap();
    assert_eq!(began(morning), "A siege on the river");
    assert_eq!(morning["script"]["running"]["name"], "river_siege");
    // The rule still hears the minute at which households begin to eat.
    assert!((350..360).contains(&minute(morning)));
    assert!(units(morning, "fuel") > units(&frames[0], "fuel"));
    let raiders = put(morning);
    assert!(!raiders.is_empty());
    for one in &raiders {
        assert_eq!(one["kind"], "stranger");
        let at = |i: usize| one["at"]["ground"][i].as_f64().unwrap();
        assert!((at(0) - 108.).hypot(at(1) - 2.) < 7., "{one}");
    }

    let mut begin = |name: &str| {
        viewer.send(json!({"op":"control","control":"new_game","revision":name}));
        let told = viewer.send(json!({"op":"settle"}))["editor_error"].clone();
        (told, viewer.send(json!({"op":"inspect"})))
    };
    let (told, evening) = begin("evening");
    assert!(told.is_null(), "{told}");
    assert_eq!(evening["script"]["running"]["name"], "one_carrier");
    assert!((1200..1205).contains(&minute(&evening)));
    assert_eq!(units(&evening, "fuel"), units(&frames[0], "fuel") + 3);
    let [guest] = &put(&evening)[..] else {
        panic!("{:?}", put(&evening));
    };
    assert_eq!(
        (&guest["kind"], &guest["home"]),
        (&json!("villager"), &Value::Null)
    );
    let (told, still) = begin("nowhere");
    assert!(told.as_str().unwrap().contains("plot99"), "{told}");
    assert_eq!((began(&still), put(&still).len()), (json!("evening"), 1));
    // The gate that the opening shut is no edit that the player can undo.
    viewer.send(json!({"op":"key","key":"Ctrl+Z"}));
    let undone = viewer.send(json!({"op":"settle"}));
    for f in [&evening, &undone] {
        assert_eq!(f["roads"]["gates"]["watch-gate1"], true);
    }
}

/// Six who are at home in three houses are chosen with the mouse alone, two
/// of them by name, and hold where they were sent by the watch gate. A box
/// over the roofs takes nobody indoors and says so, and a Shift-click on the
/// ground keeps the choice. A Shift-click on the mill takes all its pin
/// counts, the miller too.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "people at home chosen with the mouse in the default valley require a wgpu adapter"]
fn six_at_home_in_three_houses_are_chosen_with_the_mouse_and_hold_by_the_gate() {
    let trace = include_str!("traces/live-pick.jsonl");
    let frames = play(trace);
    let nobody = |f: &Value| (f["refusal"].as_str()).is_some_and(|r| r.starts_with("Nobody out"));
    let chosen = |f: &Value| f["chosen"].as_array().cloned().unwrap_or_default();
    for (line, f) in trace.lines().zip(&frames) {
        assert!(f["editor_error"].is_null() || nobody(f), "{line}: {f}");
        if line.contains("\"at\":[128,-13]") {
            assert_eq!(chosen(f).len(), 2, "{line}");
        }
    }
    let shots: Vec<_> = frames
        .iter()
        .filter(|f| f["png_base64"].is_string())
        .collect();
    let [before, boxed, picked, _] = shots[..] else {
        panic!("{} captures", shots.len());
    };
    assert!(chosen(before).is_empty() && chosen(boxed).is_empty() && nobody(boxed));
    let labels = picked["labels"].as_array().unwrap();
    assert!((labels.iter()).any(|l| l[0].as_str().unwrap().contains("send 6 people here")));
    let looks: Vec<_> = (trace.lines().zip(&frames))
        .filter_map(|(line, f)| line.contains("inspect").then_some(f))
        .collect();
    let of = |f: &Value, id: &Value| {
        let people = f["people"].as_array().unwrap();
        people.iter().find(|p| p["id"] == *id).unwrap().clone()
    };
    let homes = std::collections::BTreeSet::from_iter(chosen(looks[0]).iter().map(|id| {
        let p = of(looks[0], id);
        assert!(p["work"].is_null() && p["at"]["site"] == p["home"], "{p}");
        p["home"].to_string()
    }));
    assert_eq!((chosen(looks[0]).len(), homes.len()), (6, 3));
    let held = looks[1]["groups"][0]["people"].as_array().unwrap();
    assert_eq!(held.len(), 6);
    for p in held {
        let at = &of(looks[1], &p["resident"])["at"]["ground"];
        let off = (at[0].as_f64().unwrap() - 136.).hypot(at[1].as_f64().unwrap() + 20.);
        assert!(p["holds"] == true && off < 8., "{p} at {at}");
    }
    let mill = (looks[2]["people"].as_array().unwrap().iter())
        .filter(|p| p["at"]["site"] == "plot2")
        .collect::<Vec<_>>();
    assert!(mill.iter().any(|p| p["makes"] == "flour"));
    let all = chosen(looks[2]);
    assert!(all.len() == 6 + mill.len() && mill.iter().all(|p| all.contains(&p["id"])));
}

/// Two nights of the game that the player picks, with nothing done until dusk
/// but to look on. The mill has a batch under way then. With the miller called
/// to the gate it stops, and House 1 goes short in the morning. With the others
/// alone it goes short later and less, and one fewer stands there. Once they
/// stand there the player shuts the gate, and the raiders break a panel. With
/// that all who were called are sent into the street, once, and meet them: with
/// the miller fewer of the village fall, and the raiders break fewer houses
/// before they are met. Whoever is on their feet at dawn goes
/// back, also one who chased the raiders, and nobody falls after it. A load
/// plays the same night.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn who_is_called_at_dusk_costs_a_house_its_bread_or_the_gate_a_defender() {
    let traces = [
        include_str!("traces/live-siege.jsonl"),
        include_str!("traces/live-siege-batch.jsonl"),
    ];
    let called = traces.map(|trace| {
        for by_hand in ["put_person", "restock", "set_time", "hold", "apply_script"] {
            assert!(!trace.contains(&format!("\"{by_hand}\"")), "{by_hand}");
        }
        let line = trace.lines().find(|l| l.contains("\"group\"")).unwrap();
        let order: Value = serde_json::from_str(line).unwrap();
        order["people"].as_array().unwrap().clone()
    });
    let miller = json!("plot5.1");
    let others: Vec<_> = called[0].iter().filter(|id| **id != miller).collect();
    assert!(others.len() < called[0].len() && others == Vec::from_iter(&called[1]));

    let [with, without] = std::thread::scope(|s| {
        let runs = traces.map(|trace| {
            s.spawn(move || match trace.contains("\"load\"") {
                true => play_branched(trace),
                false => play(trace),
            })
        });
        runs.map(|run| run.join().unwrap())
    });
    let looks = |frames: &[Value], trace: &str| -> Vec<Value> {
        for (line, f) in trace.lines().zip(frames) {
            let script = &f["script"];
            let wrong = [
                &f["editor_error"],
                &script["order_refused"],
                &script["failed"],
            ];
            assert!(wrong.iter().all(|w| w.is_null()), "{line}: {wrong:?}");
        }
        let looks = frames.iter().filter(|f| f["people"].is_array());
        looks.cloned().collect()
    };
    let (with, without) = (looks(&with, traces[0]), looks(&without, traces[1]));
    let of = |f: &Value, list: &str, site: &str| {
        let all = f["traffic"]["supply"][list].as_array().unwrap().iter();
        all.clone().find(|one| one["site"] == site).unwrap().clone()
    };
    let missed = |f: &Value| of(f, "needs", "plot4")["missed"].as_u64().unwrap();
    let agent = |f: &Value, id: &Value| {
        let agents = f["traffic"]["agents"].as_array().unwrap();
        agents.iter().find(|a| &a["person"] == id).unwrap().clone()
    };
    let gate_post = json!({"ground": [134.0, -31.0]});
    for (looks, called) in [&with, &without].into_iter().zip(&called) {
        let [_, dusk, fight, late, morning, dawn, end] = &looks[..7] else {
            panic!("{} looks", looks.len());
        };
        assert!(of(dusk, "production", "plot2")["due"].is_u64());
        let short = dusk["traffic"]["supply"]["needs"].as_array().unwrap();
        assert!(short.iter().all(|need| need["missed"] == 0), "{short:?}");
        // They were sent from the gate to the street by one order, and by no
        // other that night: each order makes another group.
        let group = |f: &Value, id: &Value| agent(f, id)["called"]["group"].as_u64();
        let sent = group(fight, &called[0]);
        assert!(sent.is_some() && called.iter().all(|id| group(fight, id) == sent));
        let mut posts = called
            .iter()
            .map(|id| agent(fight, id)["strike"]["post"].clone());
        assert!(posts.any(|post| post["ground"].is_array() && post != gate_post));
        let lost = &dawn["losses"];
        // Dawn is half a day after dusk.
        let six = dusk["traffic"]["tick"].as_u64().unwrap() + 43_200;
        let fell = |id: &Value| {
            let all = lost["fallen"].as_array().unwrap().iter();
            all.clone().any(|one| &one["person"] == id)
        };
        for id in called.iter().filter(|id| !fell(id)) {
            assert_eq!(group(late, id), sent, "{id} was sent again");
            assert!(agent(end, id)["called"].is_null(), "{id} still holds");
        }
        // By 06:15 none of them strikes any more, so none follows the raiders
        // home, and none falls after 06:10.
        for one in lost["fallen"].as_array().unwrap() {
            assert!(one["at"]["tick"].as_u64().unwrap() <= six + 600, "{one}");
        }
        for id in called.iter().filter(|id| !fell(id)) {
            let strike = &agent(morning, id)["strike"];
            assert!(strike.is_null(), "{id} strikes by day: {strike}");
        }
    }
    // Who stood at the gate: they hold there with a strike, or lie fallen.
    let gate = |looks: &[Value]| {
        let agents = looks[2]["traffic"]["agents"].as_array().unwrap().iter();
        let holds = |a: &&Value| a["strike"].is_object() && called[0].contains(&a["person"]);
        let people = looks[2]["people"].as_array().unwrap().iter();
        let lies = |p: &&Value| p["condition"]["left"] == 0 && called[0].contains(&p["id"]);
        agents.filter(holds).count() + people.filter(lies).count()
    };
    assert!(gate(&with) > gate(&without));
    for morning in [5, 6] {
        assert!(missed(&with[morning]) > missed(&without[morning]));
    }
    // What the night cost, as it is read in the morning.
    let fell = |looks: &[Value], kind: &str| {
        let fallen = looks[5]["losses"]["fallen"].as_array().unwrap().iter();
        fallen.filter(|one| one["kind"] == kind).count()
    };
    assert!(fell(&with, "villager") < fell(&without, "villager"));
    assert!(fell(&with, "stranger") > 0 && fell(&without, "stranger") > 0);
    // The same panel first, up by then, and with the miller fewer houses after it.
    let broken = |looks: &[Value]| looks[5]["losses"]["broken"].as_array().unwrap().clone();
    let (more, fewer) = (broken(&without), broken(&with));
    assert!(fewer[0]["now"] == "up" && fewer[0]["site"] == more[0]["site"]);
    assert!(fewer.len() < more.len(), "{fewer:?} {more:?}");
    let again = with.last().unwrap();
    for part in ["traffic", "people", "minute"] {
        assert!(again[part] == with[2][part], "{part} after the load");
    }
}

/// The player sends the bread maker to the gate and shuts it at dusk. The raiders
/// break a panel of the palisade, fell a carrier who was still out and, meeting
/// nobody else, break the houses they see. At dawn the player reads who fell,
/// what broke and that the repair of each is ordered or done, and which work
/// stands still, from the drawer and by the command. It is the same in a game
/// that was saved and loaded that night, and a script opens it by the same
/// command. That morning the panel stands again.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn the_player_reads_at_dawn_what_the_night_cost() {
    let trace = include_str!("traces/live-dawn.jsonl");
    let frames = play(trace);
    for (line, f) in trace.lines().zip(&frames) {
        let wrong = [&f["editor_error"], &f["script"]["failed"]];
        assert!(wrong.iter().all(|w| w.is_null()), "{line}: {wrong:?}");
    }
    let read = |f: &Value| f["people"].is_array().then(|| f["losses"].clone());
    let read: Vec<_> = frames.iter().filter_map(read).collect();
    let [night, dawn, loaded, again, opened, mended] = &read[..] else {
        panic!("{} answers", read.len());
    };
    let list = |of: &Value, what: &str| of[what].as_array().unwrap().clone();
    let fallen = list(night, "fallen");
    let carrier = fallen.iter().find(|one| one["person"] == "plot4.4");
    let carrier = carrier.unwrap();
    assert_eq!([&carrier["work"], &carrier["home"]], ["plot3", "plot4"]);
    let stops = |s: &Value| s["site"] == carrier["work"];
    assert!(list(dawn, "still").iter().any(stops), "{dawn}");
    // The panel first, then the houses.
    let broke = |of: &Value| ["site", "now", "order"].map(|k| list(of, "broken")[0][k].clone());
    let [site, now, order] = broke(night);
    assert!(site == "watch2-b3" && now == "down" && order.is_null());
    assert!(list(night, "broken").len() > 1);
    let ordered = |b: &Value| b["order"].is_string() || b["now"] == "up";
    assert!(list(dawn, "broken").iter().all(ordered), "{dawn}");
    assert_eq!(broke(mended)[1], "up");
    let later = list(dawn, "fallen");
    assert!(fallen.iter().all(|one| later.contains(one)));
    assert!(list(dawn, "still").iter().any(|s| s["why"] == "lacks"));
    assert_eq!((loaded, again), (night, dawn));
    for part in ["fallen", "broken"] {
        assert_eq!(opened[part], dawn[part], "{part} as the script opened it");
    }
    let line = |what: &str| trace.lines().position(|line| line.contains(what)).unwrap();
    let clicked = &frames[line("\"12 h\"")]["losses"];
    assert!(clicked["since"].as_f64().unwrap() > 720., "{clicked}");
    assert_eq!(clicked["fallen"], dawn["fallen"]);
}

/// A new game starts on the rule of its revision. One that has changed since
/// it was published leaves the valley as it is, a save brings back its own,
/// and one without a script starts on the built-in rule.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "live play in the viewer requires a wgpu adapter"]
fn a_new_game_starts_on_the_rule_of_its_revision() {
    let cache = seeded_cache("revisions");
    let root = cache.0.join("strategy-engine/revisions");
    let describe = |name: &str, script: Option<&str>| describe(&root, name, RIVER, script);
    let one_carrier = include_str!("../assets/scripts/one-carrier.luau");
    for (name, script) in [
        ("one-carrier", Some(one_carrier)),
        ("changed", Some(one_carrier)),
        ("own-script", Some(&load("return 1"))),
        ("no-script", None),
    ] {
        let manifest = &describe(name, script)["manifest"];
        assert_eq!(manifest["script"].is_object(), script.is_some());
        fs::write(root.join(name).join("manifest.json"), manifest.to_string()).unwrap();
    }
    fs::write(root.join("changed/rules.luau"), load("return 1")).unwrap();
    // The strict checker has its say before anything is published.
    let refused = describe("broken", Some(&load("return job.last_eligible")));
    assert!(refused["error"].is_string(), "{refused}");

    let viewer = Viewer::with(None, 4, |engine| {
        engine.env("STRATEGY_DRIVE_CACHE", &cache.0);
    });
    let trace = include_str!("traces/live-revision.jsonl");
    let frames = show(viewer, trace);
    let after = |what: &str| {
        let line = trace.lines().position(|line| line.contains(what)).unwrap();
        line + 1
    };
    let rule = |f: &Value| {
        let script = &f["script"];
        let text = |v: &Value| v.as_str().unwrap().to_owned();
        let began = &script["began"];
        (
            text(began.get("revision").unwrap_or(&began["save"])),
            text(&script["running"]["name"]),
            script["as_began"] == true,
        )
    };
    let on = |revision: &str, rule: &str, own| (revision.to_owned(), rule.to_owned(), own);
    assert_eq!(rule(&frames[0]), on("Riverside Valley", "built_in", true));
    let scripted = after(r#""revision":"one-carrier""#);
    let refused = after(r#""revision":"changed""#);
    let loaded = after(r#""control":"load""#);
    let own = on("one-carrier", "one_carrier", true);
    for f in &frames[scripted..loaded - 1] {
        assert_eq!(rule(f), own);
        assert!(f["script"]["running"]["tick"].is_null());
        let lanes = f["traffic"]["lanes"].as_array().unwrap();
        assert!(lanes.iter().all(|lane| lane["active"].as_u64() <= Some(1)));
    }
    assert!(frames[refused]["editor_error"].is_string());
    let tick = |f: &Value| f["traffic"]["tick"].as_u64().unwrap();
    assert!(tick(&frames[refused + 1]) > tick(&frames[refused - 2]));
    assert_eq!(rule(&frames[loaded]), on("Slot 1", "built_in", true));
    // The heading names the save too, not the game played before it.
    let headed = frames[after(r#""key":"F4""#)]["labels"].as_array().unwrap();
    assert!(headed.iter().any(|l| l[0] == "Slot 1"));
    let started = after(r#""label":"Start no-script""#);
    assert_eq!(rule(&frames[started]), on("no-script", "built_in", true));
    // A script of its own goes by the name of its revision and can be read.
    let last = frames.last().unwrap();
    assert!(last["editor_error"].is_null());
    assert_eq!(rule(last), on("own-script", "edited", true));
    let labels = last["labels"].as_array().unwrap();
    let shown = |what: &str| labels.iter().any(|l| l[0].as_str().unwrap().contains(what));
    assert!(shown("own-script") && shown("return 1") && !shown("Edited"));
    // Its save has the text it was played by, whatever became of the revision.
    let own = last["script"]["running"].clone();
    fs::write(root.join("own-script/rules.luau"), "changed since").unwrap();
    let mut viewer = Viewer::with(None, 4, |engine| {
        engine.env("STRATEGY_DRIVE_CACHE", &cache.0);
    });
    viewer.send(json!({"op":"control","control":"load","slot":"slot2"}));
    let back = viewer.send(json!({"op":"settle"}));
    assert_eq!(back["script"]["running"], own);
    assert!(own["source"].as_str().unwrap().contains("return 1"));
}

/// Shared disk cache for `dispatch-check` outcomes across subprocesses in this
/// test binary (independent of `valley_cache()` so initializing the base valley
/// never recurses).
fn dispatch_cache() -> &'static Path {
    static DIR: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    &DIR.get_or_init(|| TempDir::new("luau-dispatch-cache")).0
}

/// One baked default valley shared by every drive test in this binary, copied
/// (via hard link) into isolated per-test directories so saves and revisions
/// never collide across parallel tests.
#[cfg(feature = "viewer")]
fn valley_cache() -> &'static Path {
    static BASE: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    &BASE
        .get_or_init(|| {
            let dir = TempDir::new("luau-valley-base");
            let mut viewer = Viewer::with(None, 4, |engine| {
                engine.env("STRATEGY_DRIVE_CACHE", &dir.0);
            });
            viewer.send(json!({"op":"gpu_status"}));
            drop(viewer);
            dir
        })
        .0
}

#[cfg(feature = "viewer")]
fn seeded_cache(prefix: &str) -> TempDir {
    let base = valley_cache().join("strategy-engine");
    let dir = TempDir::new(prefix);
    let dst_root = dir.0.join("strategy-engine");
    for entry in fs::read_dir(&base).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("river-") || !entry.file_type().unwrap().is_dir() {
            continue;
        }
        let dst = dst_root.join(&name);
        fs::create_dir_all(&dst).unwrap();
        for file in ["regions.sqlite", "seal"] {
            let from = entry.path().join(file);
            let to = dst.join(file);
            if fs::hard_link(&from, &to).is_err() {
                fs::copy(&from, &to).unwrap();
            }
        }
    }
    dir
}

#[cfg(feature = "viewer")]
fn seeded_cache_with_slot(prefix: &str, from_cache: &Path, slot: &str) -> TempDir {
    let dir = seeded_cache(prefix);
    let file = format!("{slot}.sqlite");
    let src = from_cache.join("strategy-engine/saves").join(&file);
    let dst_dir = dir.0.join("strategy-engine/saves");
    fs::create_dir_all(&dst_dir).unwrap();
    fs::copy(&src, dst_dir.join(&file)).unwrap();
    dir
}

/// The built viewer, offscreen.
#[cfg(feature = "viewer")]
struct Viewer {
    child: std::process::Child,
    replies: std::io::Lines<BufReader<std::process::ChildStdout>>,
    _cache: Option<TempDir>,
}

#[cfg(feature = "viewer")]
impl Viewer {
    fn open(file: Option<&Path>, hz: u32) -> Self {
        if file.is_none() {
            let cache = seeded_cache("luau-drive");
            let mut viewer = Self::with(None, hz, |engine| {
                engine.env("STRATEGY_DRIVE_CACHE", &cache.0);
            });
            viewer._cache = Some(cache);
            viewer
        } else {
            Self::with(file, hz, |_| ())
        }
    }

    fn with(file: Option<&Path>, hz: u32, set: impl FnOnce(&mut Command)) -> Self {
        let mut engine = Command::new(ENGINE);
        engine
            .env_remove("STRATEGY_DISPATCH_CHECK")
            .env("STRATEGY_DISPATCH_CACHE", dispatch_cache());
        set(&mut engine);
        let mut child = engine
            .env("STRATEGY_DRIVE_HZ", hz.to_string())
            .arg("--drive")
            .args(file)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let replies = BufReader::new(child.stdout.take().unwrap()).lines();
        Self {
            child,
            replies,
            _cache: None,
        }
    }

    fn send(&mut self, action: Value) -> Value {
        writeln!(self.child.stdin.as_mut().unwrap(), "{action}").unwrap();
        let reply = self.replies.next().expect("a reply").unwrap();
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_ne!(reply["result"], "error", "{action}: {reply}");
        reply
    }
}

#[cfg(feature = "viewer")]
impl Drop for Viewer {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

fn draft(path: &Path) -> Command {
    let mut cmd = Command::new(ENGINE);
    cmd.env_remove("STRATEGY_DISPATCH_CHECK")
        .env("STRATEGY_DISPATCH_CACHE", dispatch_cache())
        .arg("--apply-dispatch")
        .arg(path);
    cmd
}

#[test]
fn scripted_working_street_matches_every_native_byte() {
    std::thread::scope(|s| {
        for workers in ["1", "4"] {
            s.spawn(move || {
                let out = draft(Path::new("tests/dispatch/working-street.luau"))
                    .env("STRATEGY_WORKERS", workers)
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr)
                );
                assert_eq!(out.stdout.len(), NATIVE.len());
                assert_eq!(
                    out.stdout.iter().zip(NATIVE).position(|(a, b)| a != b),
                    None,
                    "workers {workers}"
                );
            });
        }
    });
}

#[test]
fn apply_replaces_only_a_checked_rule_between_ticks() {
    let dir = TempDir::new("apply-dispatch");
    let path = dir.0.join("street.luau");
    fs::write(&path, REFERENCE).unwrap();
    fs::write(
        path.with_extension("jsonl"),
        STREET.lines().take(5).collect::<Vec<_>>().join("\n"),
    )
    .unwrap();
    let mut child = draft(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut replies = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut receive = || serde_json::from_str::<Value>(&replies.next().unwrap().unwrap()).unwrap();
    for _ in 0..4 {
        receive();
    }
    let live = receive();
    assert_eq!(live["tick"], 360);
    assert_eq!(live["lanes"][0]["manifest"]["carried"], 2);
    let mut send = |cmd: Value| {
        writeln!(child.stdin.as_mut().unwrap(), "{cmd}").unwrap();
        receive()
    };
    let fingerprint = json!({"op":"fingerprint"});
    let apply = json!({"op":"apply_dispatch"});
    let before = send(fingerprint.clone());
    assert_eq!(before["tick"], 360);
    for body in [
        load("return 1").replace("--!strict", "--!nocheck"),
        load("return job.last_eligible"),
        load("return os.clock()"),
        load("return job.fre"),
        "--!strict\nreturn { version = 2, arrival = function(event) end }\n".into(),
    ] {
        fs::write(&path, &body).unwrap();
        assert_eq!(send(apply.clone())["result"], "error", "{body}");
        assert_eq!(send(fingerprint.clone()), before);
    }
    fs::write(
        &path,
        load("if job.request == 0 and job.delivered ~= 2 then return 99 end return 1"),
    )
    .unwrap();
    assert_eq!(send(fingerprint.clone()), before);
    assert_eq!(send(apply), json!({"result":"applied"}));
    assert_eq!(send(json!({"op":"step","ticks":0})), live);
    let after = send(fingerprint);
    assert_ne!(
        after["sections"]["initializer"],
        before["sections"]["initializer"]
    );
    // A valid edit without Apply must not affect the real decision at 2,228.
    // Re-reading this rule would refuse the tick instead of sending one load.
    fs::write(&path, load("return 99")).unwrap();
    let next = send(json!({"op":"step","ticks":1868}));
    assert_eq!(next["tick"], 2228, "{next}");
    assert_eq!(next["supply"]["requests"][0]["delivered"], 2);
    assert_eq!(next["lanes"][0]["active"], 1);
    assert_eq!(next["supply"]["requests"][0]["unclaimed"], 1);
    fs::remove_file(&path).unwrap();
    assert_eq!(send(json!({"op":"step","ticks":1}))["tick"], 2229);
    assert_eq!(child.wait().unwrap().code(), Some(1)); // rejected edits
}

#[test]
fn typed_row_names_the_candidate_not_the_original_plan() {
    // Crew 0 first reserves two of five. Crew 1 skips the first request,
    // then sees the remainder at the same bin, not its starting stock.
    let dir = TempDir::new("dispatch-row");
    let script = dir.0.join("street.luau");
    fs::write(
        &script,
        load(
            "if job.crew == 0 then return 2 end
            if not job.last_eligible and job.request == 0 then return 0 end
            if job.crew == 1 and job.capacity == 4 and job.request == 1
                and job.from == \"store\" and job.to == \"bakery\" and job.good == \"grain\"
                and job.free == 3 and job.unclaimed == 6 and job.delivered == 0
                and job.last_eligible then return 3 end
            return 99",
        ),
    )
    .unwrap();
    let map = STREET.lines().next().unwrap();
    let supply = json!({"op":"supply","plan":{
        "crews":[{"home":"store","count":2},{"home":"store","count":4}],
        "stock":[{"site":"store","good":"grain","units":5}],
        "requests":[{"from":"store","to":"mill","good":"grain","units":7},
                    {"from":"store","to":"bakery","good":"grain","units":6}]
    }});
    fs::write(script.with_extension("jsonl"), format!("{map}\n{supply}\n")).unwrap();
    let out = draft(&script).output().unwrap();
    let replies = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success(),
        "{replies} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let live: Value = serde_json::from_str(replies.lines().last().unwrap()).unwrap();
    assert_eq!(live["lanes"][1]["active"], 3);
    assert_eq!(live["supply"]["requests"][1]["unclaimed"], 3);
}

#[test]
fn selecting_a_draft_never_runs_the_compiled_rule_on_failure() {
    let path = Path::new("tests/dispatch/working-street.luau");
    // Named, as the real checker stands beside the tested engine.
    let dir = TempDir::new("missing-checker");
    let missing = dir.0.join("dispatch-check");
    let refuses = |cmd: &mut Command| {
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty() && !out.stderr.is_empty());
    };
    refuses(draft(path).env("STRATEGY_DISPATCH_CHECK", &missing));
    refuses(draft(path).env("STRATEGY_DISPATCH_CHECK", "./dispatch-check"));
    #[cfg(feature = "viewer")]
    refuses(
        (Command::new(ENGINE).arg("--drive").arg(path)).env("STRATEGY_DISPATCH_CHECK", &missing),
    );

    let dir = TempDir::new("refused-dispatch");
    let script = dir.0.join("bad.luau");
    fs::write(&script, load("return 99")).unwrap();
    fs::write(
        script.with_extension("jsonl"),
        STREET.lines().take(4).collect::<Vec<_>>().join("\n"),
    )
    .unwrap();
    let out = draft(&script).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let replies = String::from_utf8(out.stdout).unwrap();
    assert_eq!(replies.lines().count(), 4);
    let last: Value = serde_json::from_str(replies.lines().last().unwrap()).unwrap();
    assert_eq!(last["result"], "error");
}

#[test]
fn only_the_expected_healthy_checker_passes() {
    const HELPER: &str = env!("CARGO_BIN_EXE_dispatch-check");
    const LIMIT: Duration = Duration::from_secs(10);
    const API: &str = "export type Rules = { version: number }";
    let probe = |cmd: &mut Command, limit| {
        let good = format!("{API}\0--!strict\nlocal x: Rules = {{ version = 2 }}\nreturn x");
        client::check(cmd, &good, limit)
    };
    // On a loaded Mac the first launch spent over 10 s in dyld before
    // main. Require a valid cold reply too, then test the normal deadline.
    let cold = Duration::from_secs(60);
    assert_eq!(probe(&mut Command::new(HELPER), cold), Ok(()));
    assert_eq!(probe(&mut Command::new(HELPER), LIMIT), Ok(()));
    let wrong = format!("{API}\0--!strict\nlocal x: Rules = false");
    let refused = client::check(&mut Command::new(HELPER), &wrong, LIMIT).unwrap_err();
    assert!(refused.starts_with("line 2: "), "{refused}");
    assert!(probe(&mut Command::new(HELPER), Duration::ZERO).is_err());
    assert!(probe(&mut Command::new(format!("{HELPER}/missing")), LIMIT).is_err());
    // The test harness is a portable wrong executable: either a successful
    // but unrelated listing, or a failed process with no valid reply.
    let exe = std::env::current_exe().unwrap();
    for wrong in ["--list", "--invalid-option"] {
        assert!(probe(Command::new(&exe).arg(wrong), LIMIT).is_err());
    }
}

#[test]
fn reported_luau_version_requires_the_compared_checker_sources() {
    // Luck doesn't expose the Luau tag. Repeat the source comparison in
    // docs/testing.md before accepting a new release or version string.
    let package = include_str!("../Cargo.lock")
        .split("[[package]]")
        .find(|p| p.contains("name = \"luck_type_checker\""))
        .unwrap();
    assert!(package.contains("version = \"0.7.0\""));
    assert!(package.contains(
        "checksum = \"090c1d94177c8c2f1bfa7fff078f43dd64145317708d76263a7c5ca5fb892caa\""
    ));
}
