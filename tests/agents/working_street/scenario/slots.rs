use super::super::{check_balance, check_store_crew, delivery};
use super::json as parse;
use super::{STREET, TempDir, orders, replies, scene};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdout, Command, Stdio},
};
use strategy_engine::{Session, regions};

#[path = "recovery.rs"]
mod recovery;
#[cfg(feature = "viewer")]
#[path = "viewer.rs"]
mod viewer;

fn fixture(source: &str, bake: bool) -> TempDir {
    let root = TempDir::new("scenario");
    let dir = root.0.join("street");
    fs::create_dir(&dir).unwrap();
    let plan = json!({"op":"map","plan":scene(source).world});
    fs::write(dir.join("plan.jsonl"), format!("{plan}\n")).unwrap();
    if bake {
        regions::bake_with_navigation(
            serde_json::from_value(parse(source)["recipe"].take()).unwrap(),
            &dir.join("regions.sqlite"),
        )
        .unwrap();
    }
    let describe = json!({"op":"describe_scenario","revision":"street","bake":bake});
    let reply = replies(Some(&root.0), &format!("{describe}\n"), true);
    fs::write(
        dir.join("manifest.json"),
        parse(&reply[0])["manifest"].to_string(),
    )
    .unwrap();
    root
}

fn save(name: &str, expected: u64) -> Value {
    json!({"op":"save_slot","slot":name,"expected_revision":expected})
}

fn open(name: &str) -> Value {
    json!({"op":"open_slot","slot":name})
}

fn convoy(action: &str) -> Value {
    json!({"op":"convoy","lane":0,"action":action})
}

fn walkers() -> Value {
    json!({"op":"traffic","flows":[{"from":"store","to":"mill","count":8,"interval_ticks":24}]})
}

fn checkpoint(revision: u64) -> Value {
    let mut cmd = save("grain", revision);
    cmd["checkpoint"] = json!(true);
    cmd
}

fn calm() -> Value {
    json!({"seed":0,"wind_cm_s":[0,0],"rain_permille":0})
}

fn rain() -> Value {
    json!({"op":"set_weather","weather":{"seed":7,"wind_cm_s":[-800,800],"rain_permille":1000}})
}

fn weather_map(plan: &str) -> String {
    let mut map = parse(plan);
    map["plan"]["environment"] = json!({"weather":calm()});
    map.to_string()
}

struct Agent(Child, BufReader<ChildStdout>, bool);

impl Agent {
    fn spawn(command: &mut Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Self(child, out, false)
    }

    fn new(root: &TempDir) -> Self {
        let mut agent = Self::spawn(Command::new(crate::ENGINE).arg("--scenario").arg(&root.0));
        assert_eq!(
            agent.ok(json!({"op":"open_scenario","revision":"street","record":true}))["record"],
            true
        );
        agent
    }

    fn send(&mut self, cmd: &Value) -> String {
        writeln!(self.0.stdin.as_mut().unwrap(), "{cmd}").unwrap();
        let mut line = String::new();
        assert_ne!(self.1.read_line(&mut line).unwrap(), 0);
        line
    }

    fn ok(&mut self, cmd: Value) -> Value {
        let reply = parse(&self.send(&cmd));
        assert_ne!(reply["result"], "error", "{reply}");
        reply
    }

    fn same(&mut self, control: &mut Session, cmd: Value) -> Value {
        let reply = self.send(&cmd);
        let expected = control
            .execute(serde_json::from_value(cmd.clone()).unwrap())
            .unwrap();
        assert_eq!(
            reply,
            format!("{}\n", serde_json::to_string(&expected).unwrap()),
            "{cmd}"
        );
        parse(&reply)
    }

    fn refusal(&mut self, cmd: Value, reason: &str) -> String {
        let line = self.send(&cmd);
        let reply = parse(&line);
        assert!(
            reply["error"].as_str().is_some_and(|s| s.contains(reason)),
            "{reason}: {reply}"
        );
        self.2 = true;
        line
    }

    fn reject(&mut self, control: &mut Session, cmd: Value, reason: &str) -> String {
        let line = self.refusal(cmd, reason);
        for query in [
            json!({"op":"inspect"}),
            json!({"op":"step","ticks":0}),
            json!({"op":"fingerprint"}),
            json!({"op":"reorder","request":0,"units":1}),
            json!({"op":"step","ticks":1}),
        ] {
            self.same(control, query);
        }
        line
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let status = self.0.wait().unwrap();
        if !std::thread::panicking() {
            assert_eq!(status.code(), Some(i32::from(self.2)));
        }
    }
}

#[test]
fn slot_reopens_in_fresh_processes_between_orders_and_after_fuel() {
    let root = fixture(STREET, false);
    let mut live = Agent::new(&root);
    let mut control = scene(STREET);
    let mut fuel = 0;
    let mut revision = 0;
    for (tick, cmd) in delivery() {
        fuel += u32::from(cmd["op"] == "restock");
        let state = live.same(&mut control, cmd);
        assert_eq!(state["tick"], tick);
        check_balance(&mut control, &state, tick, fuel);
        check_store_crew(&mut control, tick);
        if tick == 360 {
            live.same(&mut control, convoy("hold"));
        }
        let fp = live.same(&mut control, json!({"op":"fingerprint"}));
        if tick == 360 || (tick == 9840 && fuel == 1) {
            live.ok(save("grain", revision));
            revision += 1;
            drop(live);
            live = Agent::new(&root);
            let restored = live.ok(open("grain"));
            assert_eq!(restored["paused"], true);
            assert_eq!(restored["revision"], revision);
            assert_eq!(restored["fingerprint"]["sections"], fp["sections"]);
            live.same(&mut control, json!({"op":"fingerprint"}));
        }
        if tick == 360 {
            live.same(&mut control, convoy("release"));
            live.same(&mut control, json!({"op":"set_time","minute":600}));
        }
    }
    assert_eq!(revision, 2);
    assert_eq!(live.ok(json!({"op":"census"}))["tick"], 11889);
}

#[test]
fn compact_checkpoint_folds_orders_and_matches_an_unrecorded_process() {
    let root = fixture(STREET, false);
    let mut control = Agent::new(&root);
    control.ok(json!({"op":"open_scenario","revision":"street","record":false}));
    let mut live = Agent::new(&root);
    let mut same = |live: &mut Agent, cmd: Value| {
        let line = live.send(&cmd);
        assert_eq!(line, control.send(&cmd), "{cmd}");
        let state = parse(&line);
        assert_ne!(state["result"], "error", "{state}");
        state
    };
    same(&mut live, orders());
    let grain = json!({"op":"restock","stock":{"site":"store","good":"grain","units":2}});
    let reorder = json!({"op":"reorder","request":0,"units":2});
    same(&mut live, grain.clone());
    same(&mut live, reorder.clone());
    for _ in 0..253 {
        same(&mut live, convoy("hold"));
    }
    same(&mut live, convoy("release"));
    same(&mut live, json!({"op":"reorder","request":1,"units":3}));
    same(&mut live, grain);
    same(&mut live, reorder);
    live.refusal(
        save("last_full", 0),
        "full journal unavailable; save with checkpoint:true",
    );
    assert_eq!(
        same(&mut live, json!({"op":"step","ticks":1067}))["tick"],
        1067
    );
    let target = json!({"epoch":1,"tick":1067,"last_applied_seq":259});
    assert_eq!(live.ok(checkpoint(0))["target"], target);
    drop(live);

    let mut fork = Agent::new(&root);
    assert_eq!(fork.ok(open("grain"))["checkpoint"], target);
    for delta in [0, 52, 1, 2840] {
        same(&mut fork, json!({"op":"step","ticks":delta}));
        same(&mut fork, json!({"op":"fingerprint"}));
    }
}

#[test]
fn supply_checkpoint_forks_match_uninterrupted_delivery() {
    let root = fixture(STREET, false);
    let mut source = Agent::new(&root);
    let mut stops = Vec::new();
    let mut replies = Vec::new();
    let fingerprint = json!({"op":"fingerprint"});
    let zero = json!({"op":"step","ticks":0});
    for (i, (_, cmd)) in delivery().into_iter().enumerate() {
        let state = source.send(&cmd);
        replies.push((cmd, state, source.send(&fingerprint)));
        let name = format!("cut{i}");
        let mut save = checkpoint(0);
        save["slot"] = json!(name);
        stops.push((i, name, source.ok(save)));
    }
    drop(source);
    for (i, name, saved) in stops {
        let mut fork = Agent::new(&root);
        let restored = fork.ok(open(&name));
        assert_eq!(restored["checkpoint"], saved["target"]);
        assert_eq!(
            restored["fingerprint"]["sections"],
            parse(&replies[i].2)["sections"]
        );
        for (j, (cmd, state, fp)) in replies[i..].iter().enumerate() {
            assert_eq!(fork.send(if j == 0 { &zero } else { cmd }), *state);
            assert_eq!(fork.send(&fingerprint), *fp);
        }
    }
}

#[test]
fn checkpoint_forks_resume_a_held_supply_detour_and_a_diverted_return() {
    let mut lines = include_str!("../../../../scenes/diversion.jsonl").lines();
    let layout = lines.next().unwrap();
    let mut shuttle = parse(lines.next().unwrap());
    shuttle["flows"][0]["trips"] = json!(2);
    let supply = json!({"op":"supply","plan":{
        "crews":[{"home":"bakery","count":2}],
        "stock":[{"site":"bakery","good":"grain","units":4}],
        "requests":[{"from":"bakery","to":"mill","good":"grain","units":4}]
    }});
    let step = |ticks| json!({"op":"step","ticks":ticks});
    let fp = json!({"op":"fingerprint"});
    for (start, before, returning) in [(supply, 160, false), (shuttle, 980, true)] {
        let root = fixture(layout, false);
        let mut live = scene(layout);
        let mut writer = Agent::new(&root);
        for cmd in [
            start,
            step(before),
            convoy("hold"),
            json!({"op":"convoy","lane":0,"action":{"avoid":"bridge"}}),
            step(120),
        ] {
            writer.same(&mut live, cmd);
        }
        if returning {
            writer.same(&mut live, convoy("release"));
            writer.same(&mut live, step(360));
        }
        writer.ok(checkpoint(0));
        drop(writer);

        let mut fork = Agent::new(&root);
        fork.ok(open("grain"));
        fork.same(&mut live, step(0));
        fork.same(&mut live, fp.clone());
        if !returning {
            fork.same(&mut live, convoy("release"));
            fork.same(&mut live, step(360));
        }
        fork.same(&mut live, step(900));
        let finish = fork.same(&mut live, step(3200));
        fork.same(&mut live, fp.clone());
        if returning {
            assert_eq!(finish["lanes"][0]["manifest"]["delivered"], 8);
        } else {
            assert_eq!(finish["supply"]["requests"][0]["delivered"], 4);
        }
    }
}

#[test]
fn slot_checkpoint_restarts_a_queue_then_switches_back_to_order_replay() {
    let root = fixture(STREET, false);
    let mut control = scene(STREET);
    let mut live = Agent::new(&root);
    live.same(&mut control, walkers());
    live.same(&mut control, json!({"op":"step","ticks":120}));
    let fp = live.same(&mut control, json!({"op":"fingerprint"}));
    let saved = live.ok(checkpoint(0));
    drop(live);

    let mut live = Agent::new(&root);
    let loaded = live.ok(open("grain"));
    assert_eq!(loaded["checkpoint"], saved["target"]);
    assert_eq!(loaded["fingerprint"]["sections"], fp["sections"]);
    live.same(&mut control, json!({"op":"step","ticks":0}));
    live.same(&mut control, walkers());
    live.same(&mut control, json!({"op":"step","ticks":1}));
    live.ok(save("grain", 1));
    drop(live);

    let mut live = Agent::new(&root);
    assert!(live.ok(open("grain")).get("checkpoint").is_none());
    live.same(&mut control, json!({"op":"step","ticks":1}));
}
