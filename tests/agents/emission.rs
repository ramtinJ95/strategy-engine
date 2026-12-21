use super::*;

fn fixture(path: &str) -> Child {
    Command::new(ENGINE)
        .args(["--emission-fixture", path])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

fn trial() -> String {
    format!(
        r#"{}{{"op":"set_time","minute":1320}}
{{"op":"route","from":"bakery","to":"mill"}}
{{"op":"forecast","route":{{"between":{{"from":"bakery","to":"mill"}}}},"speed":2,"width":0.6,"height":1.8}}
{{"op":"fingerprint"}}
{{"op":"step","ticks":600}}
{{"op":"fingerprint"}}
{{"op":"inspect"}}"#,
        include_str!("../../scenes/town.jsonl")
    )
}

#[test]
fn emission_fixture_does_not_change_the_plan_route_forecast_or_trial() {
    let input = trial();
    let plain = run(engine(), &input, true);
    assert_eq!(plain[plain.len() - 2]["tick"], 600);
    for path in [
        "scenes/emission.json",
        "scenes/dusk-lit.json",
        "scenes/dusk-unlit.json",
    ] {
        assert_eq!(plain, run(fixture(path), &input, true));
    }

    for (path, reason) in [
        ("scenes", "expected regular file"),
        ("scenes/support.json", "up to 256 bytes"),
        ("scenes/workshop.json", "unknown field `sites`"),
    ] {
        let out = Command::new(ENGINE)
            .args(["--emission-fixture", path])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(error.contains(reason), "{path}: {error}");
    }
}

const DUSK_MINUTES: [u16; 9] = [840, 930, 1020, 1050, 1079, 1080, 1140, 1170, 1320];

fn dusk_replay(mut input: String, size: [u32; 2]) -> String {
    let capture = json!({"op":"capture","camera":{"target":[-58,-50],"target_y":1,
        "span":36,"yaw":-19,"tilt":45,"size":size}});
    for minute in DUSK_MINUTES {
        input.push_str(&format!(
            "\n{{\"op\":\"set_time\",\"minute\":{minute}}}\n{capture}\n{{\"op\":\"fingerprint\"}}"
        ));
    }
    input
}

#[test]
#[ignore = "resident dusk and lamp comparisons; requires a wgpu adapter"]
fn captures_show_warm_dusk_and_lamps_independently() {
    let input = dusk_replay(trial(), [480, 300]);
    let replay = |child| {
        let mut replies = run(child, &input, true);
        let images: Vec<_> = replies
            .iter_mut()
            .filter(|r| r["result"] == "capture")
            .map(|r| r["png_base64"].take())
            .collect();
        assert_eq!(images.len(), DUSK_MINUTES.len());
        (replies, images)
    };
    let (_, plain) = replay(engine());
    let (control, legacy) = replay(fixture("scenes/emission.json"));
    let (lit, warm) = replay(fixture("scenes/dusk-lit.json"));
    let (unlit, off) = replay(fixture("scenes/dusk-unlit.json"));
    // All non-pixel replies, including draw/upload counts and fingerprints.
    assert!(control == lit && lit == unlit);
    for (i, minute) in DUSK_MINUTES.into_iter().enumerate() {
        let changed = (841..1080).contains(&minute);
        assert_eq!(warm[i] != legacy[i], changed, "lit ramp at {minute}");
        assert_eq!(off[i] != plain[i], changed, "unlit ramp at {minute}");
        assert_eq!(warm[i] != off[i], minute >= 1080, "lamps at {minute}");
    }
}

#[test]
#[ignore = "full-size Town dusk replay; requires a wgpu adapter"]
fn captures_show_matching_dusk_work_at_tick_900() {
    let town = include_str!("../../scenes/town.jsonl");
    let start = format!(r#"{town}{{"op":"step","ticks":900}}"#);
    let first = start.lines().count();
    let input = dusk_replay(start, [1440, 900]);
    let ledger = |path| {
        let replies = run(fixture(path), &input, true);
        let (frames, rest) = replies[first..].as_chunks::<3>();
        assert!(rest.is_empty());
        assert_eq!(frames.len(), DUSK_MINUTES.len());
        let mut frames = frames.iter();
        DUSK_MINUTES.map(|minute| {
            let [_, capture, fingerprint] = frames.next().unwrap();
            let stats = &capture["stats"];
            assert!(stats["draw_calls"].as_u64().unwrap() > 0);
            assert!(stats["dynamic_upload_bytes"].as_u64().unwrap() > 0);
            assert_eq!(
                stats["last_upload"]["site_bytes"].as_u64().unwrap() > 0,
                minute == 840
            );
            assert_eq!(fingerprint["tick"], 900);
            assert!(fingerprint["combined"].is_string());
            (stats.clone(), fingerprint.clone())
        })
    };
    let control = ledger("scenes/emission.json");
    for path in ["scenes/dusk-lit.json", "scenes/dusk-unlit.json"] {
        let actual = ledger(path);
        for (i, minute) in DUSK_MINUTES.into_iter().enumerate() {
            assert_eq!(actual[i], control[i], "{path} at {minute}");
        }
    }
}

#[test]
#[ignore = "resident emission capture ledger; requires a wgpu adapter"]
fn captures_show_emission_reuses_tagged_pages_and_keeps_walker_uploads() {
    let capture = r#"{"op":"capture","camera":{"target":[-58,-50],"target_y":1,"span":36,"yaw":-19,"tilt":45,"size":[480,300]}}"#;
    let input = format!(
        "{}\n{capture}\n{capture}\n{{\"op\":\"set_time\",\"minute\":720}}\n{capture}\n{{\"op\":\"fingerprint\"}}",
        trial()
    );
    let plain = run(engine(), &input, true);
    let lamps = run(fixture("scenes/emission.json"), &input, true);
    let n = plain.len() - 5;
    assert_eq!(plain[n]["stats"], lamps[n]["stats"]);
    assert!(
        lamps[n]["stats"]["last_upload"]["site_bytes"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(plain[n]["png_base64"] != lamps[n]["png_base64"]);
    assert!(lamps[n]["png_base64"] == lamps[n + 1]["png_base64"]);
    assert!(plain[n + 3]["png_base64"] == lamps[n + 3]["png_base64"]);
    for i in [n + 1, n + 3] {
        assert_eq!(
            lamps[i]["stats"]["last_upload"],
            json!({
                "terrain_bytes":0, "ribbon_bytes":0, "site_bytes":0,
                "site_pages":0, "rerouted":false
            })
        );
        assert_eq!(
            plain[i]["stats"]["dynamic_upload_bytes"],
            lamps[i]["stats"]["dynamic_upload_bytes"]
        );
    }
    assert_eq!(plain[n + 4], lamps[n + 4]);
}
