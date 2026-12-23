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
    assert_eq!(plain, run(fixture("scenes/emission.json"), &input, true));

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
