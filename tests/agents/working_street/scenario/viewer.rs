use super::*;

fn slot_command(root: &TempDir, host: &str) -> Command {
    let mut command = Command::new(crate::ENGINE);
    command.arg(host);
    if host == "--drive" {
        command.arg("--compact");
    }
    command.arg("--slot").arg(&root.0).args(["street", "grain"]);
    command
}

#[test]
fn slot_viewer_hosts_refuse_bad_generations_before_opening_a_display() {
    let root = fixture(STREET, false);
    let mut live = Agent::new(&root);
    live.ok(orders());
    live.ok(checkpoint(0));
    drop(live);
    let path = root.0.join("street/saves/grain.sqlite");
    Connection::open(&path)
        .unwrap()
        .execute("UPDATE generation SET seal='stale'", [])
        .unwrap();
    let before = fs::read(&path).unwrap();
    for host in ["--drive", "--viewer"] {
        for operands in [
            ["-dir", "street", "grain"],
            ["d", "-revision", "grain"],
            ["d", "street", "--screenshot"],
        ] {
            let out = Command::new(crate::ENGINE)
                .args([host, "--slot"])
                .args(operands)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2), "{host} {operands:?}");
            assert!(out.stdout.is_empty());
            assert!(out.stderr.starts_with(b"usage:"));
        }
        for dir in [root.0.join("missing"), path.clone()] {
            let out = Command::new(crate::ENGINE)
                .args([host, "--slot"])
                .arg(&dir)
                .args(["street", "grain"])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(1));
            assert!(out.stdout.is_empty());
            assert_eq!(
                String::from_utf8(out.stderr).unwrap(),
                format!("expected scenario directory: {}\n", dir.display())
            );
        }
        let out = slot_command(&root, host).output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(
            error.contains("cannot open slot: slot generation mismatch"),
            "{error}"
        );
        assert!(fs::read(&path).unwrap() == before);
    }
}

fn saved(agent: &mut Agent) -> Value {
    let mut reply = agent.ok(open("grain"));
    assert_eq!(reply["paused"], true);
    let fields = reply.as_object_mut().unwrap();
    fields.remove("paused");
    fields.remove("result");
    reply["scenario_revision"] = json!("street");
    reply
}

// Compare the entire trial against an uninterrupted, non-recording session,
// also checking that the independent agent gets the same bytes from disk.
fn stop(
    driver: &mut Agent,
    agent: &mut Agent,
    live: &mut Session,
    ticks: u32,
    origin: &Value,
) -> Value {
    let mut state = agent.same(live, json!({"op":"step","ticks":ticks}));
    state.as_object_mut().unwrap().remove("result");
    let full = driver.ok(json!({"op":"inspect"}));
    assert_eq!(full["saved"], *origin);
    assert_eq!(full["traffic"], state);
    let mut fp = agent.same(live, json!({"op":"fingerprint"}));
    fp.as_object_mut().unwrap().remove("result");
    let frame = driver.ok(json!({"op":"replay_state"}));
    assert_eq!(frame["playing"], false);
    assert_eq!(frame["saved"], *origin);
    assert_eq!(frame["census"]["tick"], state["tick"]);
    assert_eq!(frame["replay_state"]["fingerprint"], fp);
    assert_eq!(frame["replay_state"]["stock"], state["supply"]["stock"]);
    frame
}

fn scene_pixels(driver: &mut Agent) -> Vec<u8> {
    // Drop the sidebar and the bottom status/error banner.
    crate::decode_png(&driver.ok(json!({"op":"capture"})), [1160, 740])
        .as_chunks::<{ 1160 * 4 }>()
        .0
        .iter()
        .take(660)
        .flat_map(|row| row[244 * 4..].iter().copied())
        .collect()
}

fn camera_stop(driver: &mut Agent, agent: &mut Agent, frame: &Value, target: [f32; 2]) {
    assert_eq!(frame["camera"]["target"], json!(target));
    assert_eq!(frame["camera"]["span"], 44.);
    assert_eq!(frame["camera"]["yaw"], 338.);
    let shot = agent.ok(json!({"op":"capture","camera":frame["camera"]}));
    let plain = crate::decode_png(&shot, [916, 740]);
    let shown = scene_pixels(driver);
    let differing = shown
        .iter()
        .zip(&plain)
        .filter(|(a, b)| a.abs_diff(**b) > 1)
        .count();
    assert_eq!(differing, 0, "viewport vs resident capture at {target:?}");
}

#[test]
#[ignore = "requires a wgpu adapter"]
fn compact_viewer_frames_resume_slot_on_the_working_street() {
    let run = |hz: u32| {
        let root = fixture(STREET, false);
        let mut live = scene(STREET);
        let mut writer = Agent::new(&root);
        writer.same(&mut live, orders());
        writer.same(&mut live, json!({"op":"step","ticks":1067}));
        writer.ok(save("grain", 0));
        drop(writer);
        let dir = root.0.join("street");
        let snapshot = || {
            ["plan.jsonl", "manifest.json", "saves/grain.sqlite"]
                .map(|file| fs::read(dir.join(file)).unwrap())
        };
        let before = snapshot();
        let mut view =
            Agent::spawn(slot_command(&root, "--drive").env("STRATEGY_DRIVE_HZ", hz.to_string()));
        let initial = view.ok(json!({"op":"replay_state"}));
        let visible = |frame: &Value, label| {
            frame["labels"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry[0] == label)
        };
        assert!(visible(&initial, "street / grain · rev 1"));
        assert!(visible(&initial, "Saved tick 1067 · 2 checked"));
        assert_eq!(initial["census"]["tick"], 1067);
        assert_eq!(initial["playing"], false);
        assert_eq!(initial["census"]["cargo"]["carried"], 1);
        assert_eq!(initial["census"]["cargo"]["delivered"], 1);
        assert_eq!(initial["replay_state"]["walkers"], 1);
        // The viewer must release the writer before its first frame.
        let mut agent = Agent::new(&root);
        let origin = saved(&mut agent);
        assert_eq!(origin["revision"], 1);
        assert!(origin.get("checkpoint").is_none());
        let home = stop(&mut view, &mut agent, &mut live, 0, &origin);
        assert_eq!(initial["saved"], origin);
        assert_eq!(origin["fingerprint"], home["replay_state"]["fingerprint"]);
        camera_stop(&mut view, &mut agent, &home, [0., 0.]);

        let second = json!({"op":"advance","frames":hz});
        let reload = json!({"op":"click","label":"Reload slot"});
        let play = json!({"op":"key","key":"P"});
        let single = json!({"op":"key","key":"N"});
        let click = |p| json!({"op":"drag","from":p,"to":p});
        assert_eq!(view.ok(click([911, 130]))["selected"], "mill");
        view.ok(json!({"op":"scroll","at":[100,500],"delta":-555}));
        view.ok(second.clone());
        view.ok(json!({"op":"click","label":"Focus"}));
        view.ok(second.clone());
        view.ok(json!({"op":"scroll","at":[100,500],"delta":1000}));
        view.ok(second.clone());
        let focused = stop(&mut view, &mut agent, &mut live, 0, &origin);

        // Busy reload while focused, then compare the very next turn.
        let pixels = scene_pixels(&mut view);
        let denied = view.ok(reload.clone());
        assert_eq!(
            denied["editor_error"],
            "cannot open slot: slot busy: another writer"
        );
        assert_eq!(denied["selected"], "mill");
        assert_eq!(denied["camera"], focused["camera"]);
        assert!(scene_pixels(&mut view) == pixels);
        stop(&mut view, &mut agent, &mut live, 0, &origin);
        assert!(snapshot() == before);
        view.ok(single.clone());
        stop(&mut view, &mut agent, &mut live, 1, &origin);
        assert_eq!(view.ok(play.clone())["playing"], true);
        view.ok(json!({"op":"advance","frames":52*hz/60}));
        view.ok(play.clone());
        // Deselect so the viewport contains no selection outline.
        view.ok(click([1000, 50]));
        let turn = stop(&mut view, &mut agent, &mut live, 52, &origin);
        assert_eq!(turn["census"]["tick"], 1120);
        assert_eq!(turn["census"]["returning"], 2);
        camera_stop(&mut view, &mut agent, &turn, [13.25, -7.375]);
        assert!(snapshot() == before);

        // Replace the replay with a compact checkpoint, including a new
        // order at the same tick. The local branch diverges before reload.
        for _ in 0..256 {
            agent.same(&mut live, convoy("hold"));
        }
        agent.same(&mut live, convoy("release"));
        agent.same(&mut live, json!({"op":"reorder","request":0,"units":1}));
        agent.ok(checkpoint(1));
        drop(agent);
        let updated = snapshot();
        view.ok(json!({"op":"click","label":"Restock +1"}));
        view.ok(single.clone());
        let local = view.ok(json!({"op":"inspect"}));
        assert_eq!(local["traffic"]["tick"], 1121);
        assert_eq!(local["traffic"]["supply"]["stock"][0]["units"], 3);
        let path = dir.join("saves/grain.sqlite");
        Connection::open(&path)
            .unwrap()
            .execute("UPDATE generation SET seal='stale'", [])
            .unwrap();
        let damaged = snapshot();
        let refused = view.ok(reload.clone());
        assert_eq!(
            refused["editor_error"],
            "cannot open slot: slot generation mismatch"
        );
        let retained = view.ok(json!({"op":"inspect"}));
        for field in ["world", "traffic", "saved", "camera", "playing"] {
            assert_eq!(retained[field], local[field], "{field}");
        }
        assert!(snapshot() == damaged);
        fs::write(&path, &updated[2]).unwrap();

        // The plan must be reverified too. Bound the text sent to egui
        // even when an unknown field name would span the entire panel.
        let manifest = dir.join("manifest.json");
        fs::write(&manifest, json!({"界".repeat(200):0}).to_string()).unwrap();
        let error = view.ok(reload.clone());
        let shown = error["editor_error"].as_str().unwrap();
        assert!(shown.starts_with("invalid manifest: unknown field"));
        assert!(shown.ends_with('…') && shown.len() <= 160 + '…'.len_utf8());
        assert_eq!(
            view.ok(json!({"op":"inspect"}))["traffic"],
            local["traffic"]
        );
        fs::write(&manifest, &updated[1]).unwrap();
        let loaded = view.ok(reload.clone());
        assert!(visible(&loaded, "street / grain · rev 2"));
        assert_eq!(loaded["editor_error"], Value::Null);
        assert_eq!(loaded["camera"], home["camera"]);
        assert_eq!(loaded["playing"], false);
        assert_eq!(loaded["census"]["tick"], 1120);
        view.ok(second);
        let mut agent = Agent::new(&root);
        let direct = saved(&mut agent);
        assert_eq!(direct["revision"], 2);
        assert_eq!(
            direct["target"],
            json!({"epoch":1,"tick":1120,"last_applied_seq":258})
        );
        assert_eq!(direct["checkpoint"], direct["target"]);
        stop(&mut view, &mut agent, &mut live, 0, &direct);
        view.ok(play.clone());
        // Reload is disabled while playing: the click is refused, not lost.
        view.refusal(reload, "disabled");
        let playing = view.ok(json!({"op":"observe"}));
        assert_eq!(playing["playing"], true);
        assert!(playing["editor_error"].is_null());
        view.ok(json!({"op":"advance","frames":hz/2}));
        view.ok(play);
        stop(&mut view, &mut agent, &mut live, 30, &direct);
        drop(view);
        assert!(snapshot() == updated);
    };
    std::thread::scope(|s| {
        let fast = s.spawn(|| run(120));
        run(30);
        fast.join().unwrap();
    });
}
