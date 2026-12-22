use glam::DVec2;
use serde_json::{Value, json};
use std::path::PathBuf;
use strategy_engine::{
    Command, Landscape, Recipe, Session,
    regions::{self, Stream},
};

struct Package(PathBuf);

impl Package {
    fn new(recipe: Recipe) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "engine-{}-{}.sqlite",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let count = regions::bake(recipe, &path).unwrap();
        assert_eq!(count, usize::from(recipe.side / 48).pow(2));
        Self(path)
    }

    fn open(&self) -> Stream {
        Stream::open(&self.0, false).unwrap()
    }
}

impl Drop for Package {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).unwrap();
    }
}

fn range() -> Recipe {
    let Command::Generate { recipe } =
        serde_json::from_str(include_str!("../scenes/range.jsonl")).unwrap()
    else {
        unreachable!()
    };
    recipe
}

fn send(stream: &mut Stream, action: Value) -> Value {
    serde_json::to_value(
        stream
            .execute(serde_json::from_value(action).unwrap())
            .unwrap(),
    )
    .unwrap()
}

fn reject(stream: &mut Stream, action: Value) -> String {
    stream
        .execute(serde_json::from_value(action).unwrap())
        .unwrap_err()
}

fn focus(stream: &mut Stream, at: [f64; 2]) -> Value {
    send(stream, json!({"op":"focus","at":at}));
    send(stream, json!({"op":"settle"}))
}

fn river() -> Recipe {
    let Command::Generate { recipe } =
        serde_json::from_str(include_str!("../scenes/river.jsonl")).unwrap()
    else {
        unreachable!()
    };
    recipe
}

#[test]
fn both_releases_match_resident_on_a_seam_and_at_a_wet_four_way_corner() {
    let [low, high] = [1450, 2600].map(|release| {
        let mut recipe = river();
        recipe.hydrology.as_mut().unwrap().spillway.release_lps = release;
        let pkg = Package::new(recipe);
        let mut source = Session::default();
        source.execute(Command::Generate { recipe }).unwrap();
        let mut stream = pkg.open();
        assert!(reject(&mut stream, json!({"op":"water","at":[96,-76]})).contains("not resident"));
        let mut replies = Vec::new();
        for line in include_str!("traces/river-regions.jsonl").lines() {
            let request: Value = serde_json::from_str(line).unwrap();
            let mut reply = send(&mut stream, request.clone());
            if request["op"] != "water" {
                continue;
            }
            let p: [f64; 2] = serde_json::from_value(request["at"].clone()).unwrap();
            let owner = p.map(|x| (x / 48.).floor() as i32 + 4);
            assert_eq!(
                reply.as_object_mut().unwrap().remove("owner"),
                Some(json!(owner))
            );
            let resident = source.execute(Command::Water { at: p }).unwrap();
            assert_eq!(reply, serde_json::to_value(resident).unwrap());
            let surface = send(&mut stream, json!({"op":"surface","at":p}));
            assert_eq!(surface["elevation"], reply["bed_elevation"]);
            replies.push(reply);
        }
        replies
    });
    assert_eq!(&low[..2], &high[..2]);
    assert!(high[4]["wetness"].as_f64().unwrap() > low[4]["wetness"].as_f64().unwrap());
    assert_eq!(low.len(), 14);
    for (a, b) in low[5..].iter().zip(&high[5..]) {
        assert!(a["depth"].as_f64().unwrap() > 0.);
        let delta = b["discharge_lps"].as_f64().unwrap() - a["discharge_lps"].as_f64().unwrap();
        assert!((delta - 1150.).abs() < 0.001);
    }
    // In the channel at x = 96 ± 0.25 m, 0.65 + 0.18 sqrt(Q in m³/s)
    // gives ~0.867 and ~0.940. Leave room for local runoff.
    for (samples, range) in [(&low, 0.86..0.88), (&high, 0.93..0.95)] {
        for (sample, x) in samples[5..8].iter().zip([95.75, 96., 96.25]) {
            assert_eq!(sample["at"], json!([x, -76.]));
            assert!(
                range.contains(&sample["wetness"].as_f64().unwrap()),
                "{sample}"
            );
        }
    }

    // Unlike either fresh bake, edit the existing low-release world,
    // then move an oak from the seam into the western region.
    let mut edited = Session::default();
    let recipe = river();
    edited.execute(Command::Generate { recipe }).unwrap();
    // Keep every site from before either edit. Only tree125's centre
    // should change, and only after the second edit.
    let mut expected = serde_json::to_value(&edited.world).unwrap();
    assert!(expected["roads"]["pass"].is_array());
    assert_eq!(expected["sites"]["tree125"]["center"], json!([96., -97.25]));
    let mut plan = recipe.hydrology.unwrap();
    plan.spillway.release_lps = 2600;
    edited.execute(Command::Hydrology { plan }).unwrap();
    expected["hydrology"]["spillway"]["release_lps"] = json!(2600);
    check_edited_river(&mut edited, &expected, &high);

    expected["sites"]["tree125"]["center"] = json!([94., -97.25]);
    edited
        .execute(Command::Site {
            id: "tree125".into(),
            site: serde_json::from_value(expected["sites"]["tree125"].clone()).unwrap(),
        })
        .unwrap();
    check_edited_river(&mut edited, &expected, &high);
}

fn check_edited_river(session: &mut Session, expected: &Value, baked: &[Value]) {
    let active = serde_json::to_value(&session.world).unwrap();
    assert_eq!(active["roads"], expected["roads"]);
    assert_eq!(active["sites"], expected["sites"]);
    assert_eq!(active["hydrology"], expected["hydrology"]);
    assert_eq!(active["relief"], expected["relief"]);
    for sample in baked {
        let at = serde_json::from_value(sample["at"].clone()).unwrap();
        let reply = session.execute(Command::Water { at }).unwrap();
        assert_eq!(serde_json::to_value(reply).unwrap(), *sample, "{at:?}");
    }
}

#[test]
fn final_throat_matches_the_baked_channel_across_the_reopened_seam() {
    let mut recipe = river();
    recipe.side = 192;
    recipe.seed = 102;
    recipe.hydrology.as_mut().unwrap().spillway.at = [-72, 20];
    let pkg = Package::new(recipe);
    let mut resident = Session::default();
    resident.execute(Command::Generate { recipe }).unwrap();
    // Approach the z=48 seam from each owner, closing between visits.
    for z in [47., 49.] {
        let mut stream = pkg.open();
        focus(&mut stream, [-88., z]);
        // Include the failed reference transect, not just the downstream seam.
        for (at, row) in [
            ([-75., 23.], 2),
            ([-88., 47.75], 2),
            ([-88., 48.], 3),
            ([-88., 48.25], 3),
        ] {
            let mut wet = send(&mut stream, json!({"op":"water","at":at}));
            assert_eq!(
                wet.as_object_mut().unwrap().remove("owner"),
                Some(json!([0, row]))
            );
            assert!(wet["depth"].as_f64().unwrap() > 0.);
            assert!(wet["discharge_lps"].as_f64().unwrap() > 1450.);
            let source = resident.execute(Command::Water { at }).unwrap();
            assert_eq!(wet, serde_json::to_value(source).unwrap());
        }
    }
}

#[test]
fn legacy_packages_stay_dry_and_keep_their_saves_without_migration() {
    let pkg = Package::new(Recipe {
        homes: 4,
        ..range()
    });
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    assert_eq!(
        db.query_one("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
            .unwrap(),
        2
    );
    db.execute_batch(
        "ALTER TABLE terrain DROP COLUMN water;
                      ALTER TABLE routes DROP COLUMN floor;
                      PRAGMA user_version=1;",
    )
    .unwrap();
    drop(db);
    let mut stream = pkg.open();
    send(
        &mut stream,
        json!({"op":"save","changes":[{"kind":"door","id":"plot1","angle":0}]}),
    );
    drop(stream);
    let mut stream = pkg.open();
    focus(&mut stream, [5., -6.]);
    assert_eq!(
        send(&mut stream, json!({"op":"inspect"}))["sites"]["plot1"]["door_angle"],
        0.
    );
    let water = send(&mut stream, json!({"op":"water","at":[48,-40]}));
    assert!(water["surface_elevation"].is_null());
    assert_eq!(water["depth"], 0.);
    assert_eq!(
        water["bed_elevation"],
        send(&mut stream, json!({"op":"surface","at":[48,-40]}))["elevation"]
    );
    drop(stream);
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    assert_eq!(
        db.query_one("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
            .unwrap(),
        1
    );
    db.execute(
        "UPDATE source SET recipe=?",
        [serde_json::to_string(&river()).unwrap()],
    )
    .unwrap();
    drop(db);
    assert!(Stream::open(&pkg.0, false).is_err());
}

#[test]
fn missing_or_malformed_water_never_publishes_as_dry_terrain() {
    let pkg = Package::new(river());
    for data in [
        None,
        Some(vec![]),
        Some(vec![0u8]),
        Some(vec![255; 51 * 51 * 20]),
    ] {
        let db = rusqlite::Connection::open(&pkg.0).unwrap();
        db.execute("UPDATE terrain SET water=? WHERE x=6 AND z=2", [data])
            .unwrap();
        drop(db);
        let mut stream = pkg.open();
        send(&mut stream, json!({"op":"focus","at":[96,-76]}));
        assert!(reject(&mut stream, json!({"op":"settle"})).contains("water"));
        assert!(reject(&mut stream, json!({"op":"water","at":[96,-76]})).contains("not resident"));
    }
}

#[test]
fn the_widest_survey_must_fit_the_package_at_open() {
    let pkg = Package::new(river());
    // At ceiling 32, the two-ring radius crosses 95 m between these floors.
    // Half the largest baked plot is part of that radius.
    for (floor, ceiling, fits) in [(-5.8, 32., true), (-5.81, 32., false), (-5.81, 31., true)] {
        let db = rusqlite::Connection::open(&pkg.0).unwrap();
        db.execute("UPDATE routes SET floor=?, ceiling=?", [floor, ceiling])
            .unwrap();
        drop(db);
        let result = Stream::open(&pkg.0, false);
        if fits {
            result.unwrap();
        } else {
            let error = result.err().expect("uncoverable survey opened");
            assert!(error.contains("survey prefetch"), "{error}");
        }
    }
}

#[test]
fn streamed_protocols_reject_resident_daylight() {
    // These are separate protocols. A resident edit must be an error,
    // never a successful no-op or a new time saved on the package. Only
    // set_time is shared: it lights the streamed session, not the package.
    let weather = json!({"seed":7,"wind_cm_s":[-800,800],"rain_permille":1000});
    let time = json!({"op":"set_time","minute":1320});
    assert!(serde_json::from_value::<regions::Action>(time.clone()).is_ok());
    #[cfg(feature = "viewer")]
    assert!(serde_json::from_value::<strategy_engine::viewer::drive::Action>(time).is_err());
    for request in [
        json!({"op":"set_weather","weather":weather}),
        json!({"op":"map","plan":{"sites":{},"environment":{"weather":weather}}}),
        json!({"op":"capture","environment":{"weather":weather}}),
        json!({"op":"map","plan":{"sites":{},"environment":{"minute":1320}}}),
        json!({"op":"capture","environment":{"minute":1320}}),
        json!({"op":"map","plan":{"sites":{},"environment":{"minute":600}}}),
        json!({"op":"capture","environment":{"minute":600}}),
        json!({"op":"map","plan":{"sites":{},"environment":{"progression":{"rate":1}}}}),
        json!({"op":"capture","environment":{"minute":720,"progression":{"rate":1}}}),
    ] {
        assert!(serde_json::from_value::<regions::Action>(request.clone()).is_err());
        #[cfg(feature = "viewer")]
        assert!(serde_json::from_value::<strategy_engine::viewer::drive::Action>(request).is_err());
    }
}

#[test]
fn seams_match_the_source_field_even_from_a_single_pinned_chunk() {
    let recipe = range();
    let pkg = Package::new(recipe);
    let mut source = Session::default();
    source.execute(Command::Generate { recipe }).unwrap();
    let height = |p| source.world.surface(p).0;
    let mut stream = pkg.open();
    let mut relief = false;
    for z in -4..4 {
        for x in -4..4 {
            let at = [x * 48, z * 48];
            let away = if x >= 0 { [-180, -180] } else { [180, 180] };
            let request = send(&mut stream, json!({"op":"focus","at":away,"pins":[at]}));
            if let Some(first) = request["missing"].as_array().unwrap().first() {
                assert_eq!(request["pending"], *first);
            }
            let state = send(&mut stream, json!({"op":"settle"}));
            assert!(state["resident"].as_array().unwrap().len() <= 6);
            assert_eq!(state["gpu_bytes"], 0);
            for offset in [[0., 0.], [0.25, 0.75], [47.99, 47.25], [23.25, 0.]] {
                let p = DVec2::from(at.map(f64::from)) + DVec2::from(offset);
                let sample = send(&mut stream, json!({"op":"surface","at":p}));
                assert_eq!(sample["owner"], json!([x + 4, z + 4]));
                let h = sample["elevation"].as_f64().unwrap();
                relief |= h > 1.;
                assert!((h - height(p)).abs() < 1e-10);
                for (i, d) in [DVec2::X, DVec2::Y].into_iter().enumerate() {
                    let actual = sample["gradient"][i].as_f64().unwrap();
                    assert!((actual - (height(p + d) - height(p - d)) * 0.5).abs() < 1e-10);
                }
            }
        }
    }
    assert!(relief);
}

#[test]
fn rapid_refocus_budget_pins_and_hysteresis() {
    let pkg = Package::new(range());
    let mut s = pkg.open();
    assert!(reject(&mut s, json!({"op":"surface","at":[0,0]})).contains("not resident"));
    send(&mut s, json!({"op":"focus","at":[-170,-170]}));
    let state = send(
        &mut s,
        json!({"op":"focus","at":[48,48],"pins":[[-150,160]]}),
    );
    assert_eq!(state["published"], 0);
    assert_eq!(state["missing"][0], json!([0, 7]));
    assert!(reject(&mut s, json!({"op":"focus","at":[0,0],"pins":[[300,1]]})).contains("outside"));
    let first = send(&mut s, json!({"op":"pump"}));
    assert_eq!(first["published"], 0, "stale load");
    assert_eq!(first["focus"], json!([48., 48.]));
    let settled = send(&mut s, json!({"op":"settle"}));
    assert_eq!(settled["published"], 10);
    assert_eq!(settled["discarded"], 1);
    assert_eq!(settled["resident"].as_array().unwrap().len(), 10);
    send(&mut s, json!({"op":"surface","at":[-150,160]}));
    focus(&mut s, [47., 48.]);
    let now = focus(&mut s, [48., 48.]);
    for x in [47., 48., 47., 48.] {
        let next = focus(&mut s, [x, 48.]);
        assert_eq!(next["published"], now["published"]);
        assert_eq!(next["evicted"], now["evicted"]);
    }
    assert!(reject(&mut s, json!({"op":"surface","at":[-150,160]})).contains("not resident"));
    // A pump may see an empty channel. Even with the producer ahead,
    // a region is the publication unit and never an unbounded drain.
    send(&mut s, json!({"op":"focus","at":[-170,-170]}));
    let mut last = now["published"].as_u64().unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let progress = send(&mut s, json!({"op":"pump"}));
        let n = progress["published"].as_u64().unwrap();
        assert!((last..=last + 1).contains(&n));
        last = n;
        if progress["ready"] == true {
            break;
        }
        assert!(std::time::Instant::now() < end);
        std::thread::yield_now();
    }
}

#[test]
fn survey_rejects_resident_queries_without_changing_inspection() {
    let pkg = Package::new(range());
    check_resident_queries("--regions", &pkg.0);
}

#[cfg(feature = "viewer")]
#[test]
#[ignore = "offscreen inspection; requires a wgpu adapter"]
fn drive_rejects_malformed_resident_queries() {
    check_resident_queries("--drive", "scenes/production.jsonl".as_ref());
}

#[cfg(feature = "viewer")]
#[test]
#[ignore = "offscreen survey; requires a wgpu adapter"]
fn survey_rain_refusals_distinguish_cli_from_driver() {
    use strategy_engine::viewer::drive::Driver;

    let pkg = Package::new(range());
    let input = br#"{"op":"rain_sample","at":[0,1,0]}"#;
    assert_eq!(
        refused_queries("--drive", &pkg.0, input),
        b"{\"result\":\"error\",\"error\":\"rain_sample requires --rain-fixture 0 or 1\"}\n"
    );

    // The CLI rejects the flag with .sqlite before opening the survey.
    let driver = Driver::new(Some(&pkg.0)).unwrap();
    assert_eq!(
        driver.rain_sample([0., 1., 0.], true).unwrap_err(),
        "rain_sample requires a resident scene"
    );
}

fn refused_queries(mode: &str, scene: &std::path::Path, input: &[u8]) -> Vec<u8> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_strategy-engine"))
        .arg(mode)
        .arg(scene)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    out.stdout
}

fn check_resident_queries(mode: &str, scene: &std::path::Path) {
    let mut input = include_bytes!("traces/resident-queries.jsonl").to_vec();
    input.extend_from_slice(br#"{"op":"candidate_route","edit":{"op":"remove","id":"bridge"},"from":"bakery","to":"mill","speed":2,"width":0.8,"height":1.8}
{"op":"candidate_impact","edit":{"op":"remove","id":"bridge"}}
{"op":"candidate_route","edit":{"op":"reset"}}
["candidate_impact",1]
{"op":"road_closure","id":"bridge","action":"close"}
{"op":"road_closure","id":"bridge","action":"open"}
{"op":"inspect"}
"#);
    let output = refused_queries(mode, scene, &input);
    let replies: Vec<Value> = serde_json::Deserializer::from_slice(&output)
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(replies.len(), 17);
    assert!(replies[0].get("error").is_none());
    assert_eq!(
        replies[1]["error"],
        "fingerprint unsupported outside a resident session"
    );
    assert_eq!(
        replies[2]["error"],
        "custody trace unsupported outside a resident session"
    );
    assert_eq!(replies[1], replies[3]);
    assert_eq!(replies[2], replies[4]);
    assert_eq!(replies[2], replies[5]);
    assert_eq!(replies[2], replies[6]);
    assert_eq!(replies[2], replies[7]);
    assert!(
        replies[8]["error"]
            .as_str()
            .unwrap()
            .contains("unknown variant")
    );
    assert_eq!(replies[0], replies[9]);
    if mode == "--regions" {
        assert_eq!(
            replies[10]["error"],
            "candidate route unsupported outside a resident session"
        );
        assert_eq!(
            replies[11]["error"],
            "candidate impact unsupported outside a resident session"
        );
        assert_eq!(replies[10], replies[12]);
        assert_eq!(replies[11], replies[13]);
        // Road closures are region actions but require navigation.
        assert!(replies[14..=15].iter().all(|r| r["result"] == "error"));
    } else {
        for reply in &replies[10..=15] {
            assert!(
                reply["error"].as_str().unwrap().contains("unknown variant"),
                "{reply}"
            );
        }
    }
    assert_eq!(replies[0], replies[16]);
}

#[test]
fn save_is_atomic_and_wins_against_loading_eviction_and_reopen() {
    let recipe = Recipe {
        homes: 4,
        ..range()
    };
    let pkg = Package::new(recipe);
    assert!(regions::bake(recipe, &pkg.0).is_err());
    let mut s = pkg.open();
    assert!(
        Stream::open(&pkg.0, false).is_err(),
        "must not allow concurrent writers"
    );
    let inspect = json!({"op":"inspect"});
    let door = json!({"kind":"door","id":"plot1","angle":0});
    let remove = json!({"kind":"prop","id":"tree1","removed":true});
    // A result for the plot is queued before the transaction. Don't let
    // it resurrect the original door when the controller eventually pumps.
    send(&mut s, json!({"op":"focus","at":[5,-6]}));
    let save = send(&mut s, json!({"op":"save","changes":[door,remove]}));
    assert_eq!(save["revision"], 1);
    let settled = send(&mut s, json!({"op":"settle"}));
    assert_eq!(settled["discarded"], 1);
    assert_eq!(
        send(&mut s, inspect.clone())["sites"]["plot1"]["door_angle"],
        0.
    );
    let invalid = json!({"op":"save","changes":[{"kind":"door","id":"plot1","angle":45},{"kind":"prop","id":"plot2","removed":true}]});
    assert!(reject(&mut s, invalid).contains("plot2"));
    focus(&mut s, [170., 170.]);
    assert!(
        send(&mut s, inspect.clone())["sites"]
            .get("plot1")
            .is_none()
    );
    drop(s);
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    let source: String = db
        .query_row("SELECT recipe FROM source", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&source).unwrap(),
        json!(recipe)
    );
    let baked = |id| -> Value {
        let plan: String = db
            .query_row("SELECT plan FROM sites WHERE id=?", [id], |row| row.get(0))
            .unwrap();
        serde_json::from_str(&plan).unwrap()
    };
    assert_eq!(baked("plot1")["door_angle"], 90.);
    let tree = baked("tree1");
    let at = serde_json::from_value(tree["center"].clone()).unwrap();
    drop(db);
    let mut s = pkg.open();
    let loaded = focus(&mut s, [5., -6.]);
    assert_eq!(loaded["revision"], 1);
    assert_eq!(
        send(&mut s, inspect.clone())["sites"]["plot1"]["door_angle"],
        0.
    );
    focus(&mut s, at);
    assert!(
        send(&mut s, inspect.clone())["sites"]
            .get("tree1")
            .is_none()
    );
    send(
        &mut s,
        json!({"op":"save","changes":[{"kind":"prop","id":"tree1","removed":false}]}),
    );
    send(&mut s, json!({"op":"settle"}));
    assert_eq!(send(&mut s, inspect)["sites"]["tree1"], tree);
}

#[test]
fn edge_plots_are_not_lost_on_the_smallest_range() {
    let recipe = Recipe {
        landscape: Landscape::Highlands,
        homes: 4,
        side: 96,
        ..range()
    };
    let pkg = Package::new(recipe);
    let mut s = pkg.open();
    let state = focus(&mut s, [48., 48.]);
    assert_eq!(state["resident"].as_array().unwrap().len(), 4);
    let sites = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(sites["sites"].as_object().unwrap().len(), 308);
}

#[test]
#[ignore = "real streamed frames compared against the full map; requires a wgpu adapter"]
fn region_captures_match_whole_map_before_and_after_eviction() {
    compare_captures(range());
    compare_captures(Recipe {
        forest: true,
        ..range()
    });
}

fn compare_captures(recipe: Recipe) {
    let pkg = Package::new(recipe);
    let mut stream = Stream::open(&pkg.0, true).unwrap();
    let mut all = Session::default();
    all.execute(Command::Generate { recipe }).unwrap();
    let mut images = Vec::new();
    for line in include_str!("traces/regions.jsonl").lines() {
        let action: regions::Action = serde_json::from_str(line).unwrap();
        if matches!(action, regions::Action::Save { .. }) {
            all.execute(Command::Remove {
                id: "tree140".into(),
            })
            .unwrap();
        }
        let reply = stream.execute(action).unwrap();
        match reply {
            regions::Reply::Regions {
                resident,
                gpu_bytes,
                ..
            } => {
                assert!(resident.len() <= 29);
                assert!(gpu_bytes < 2 * 1024 * 1024);
            }
            regions::Reply::Capture(image) => {
                let strategy_engine::Reply::Capture(full) = all
                    .execute(Command::Capture {
                        camera: image.camera,
                        cutaway: None,
                    })
                    .unwrap()
                else {
                    unreachable!()
                };
                assert!(
                    image.png_base64 == full.png_base64,
                    "different pixels at {:?}",
                    image.camera.target
                );
                assert!(image.stats.scene_index_bytes < full.stats.scene_index_bytes / 3);
                images.push(image.png_base64);
            }
            _ => {}
        }
    }
    assert_eq!(images.len(), 4);
    assert!(images[0] != images[1], "missing tree edit");
    assert!(images[1] == images[3], "tree returned after eviction");
    drop(stream);
    let mut reopened = Stream::open(&pkg.0, true).unwrap();
    focus(&mut reopened, [-8., -1.75]);
    let regions::Reply::Capture(image) = reopened.execute(regions::Action::Capture {}).unwrap()
    else {
        unreachable!()
    };
    assert!(images[1] == image.png_base64);
}

#[test]
fn malformed_building_and_ambiguous_revision_are_rejected() {
    let pkg = Package::new(Recipe {
        homes: 1,
        ..range()
    });
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    db.execute(
        "UPDATE sites SET plan=json_set(plan, '$.wall_height', 99) WHERE id='plot1'",
        [],
    )
    .unwrap();
    drop(db);
    let mut s = pkg.open();
    send(&mut s, json!({"op":"focus","at":[5,-6]}));
    assert!(reject(&mut s, json!({"op":"settle"})).contains("wall height"));
    drop(s);
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    db.execute("INSERT INTO clock VALUES(2)", []).unwrap();
    drop(db);
    assert!(Stream::open(&pkg.0, false).is_err());
}

#[test]
fn high_crowns_can_share_a_sector_seam_but_trunks_cannot() {
    let pkg = Package::new(Recipe {
        forest: true,
        side: 768,
        homes: 4,
        seed: 1,
        ..range()
    });
    let mut stream = pkg.open();
    focus(&mut stream, [-65., 0.]);
    let reply = send(&mut stream, json!({"op":"inspect"}));
    let sites = &reply["sites"];
    let trees: std::collections::BTreeMap<String, strategy_engine::Site> =
        serde_json::from_value(sites.clone()).unwrap();
    let (a, south, mut b) = trees
        .values()
        .filter(|a| a.high_crown && a.center.y < 0.)
        .find_map(|a| {
            trees
                .iter()
                .find(|(_, b)| {
                    b.high_crown
                        && b.center.y > 0.
                        && ((a.center - b.center).abs() - (a.size + b.size) * 0.5).max_element()
                            < 0.
                })
                .map(|(id, b)| (a, id, b.clone()))
        })
        .expect("overlap across the sector seam");
    assert!(a.high_crown && b.high_crown);
    assert!(a.center.y < 0. && b.center.y > 0.);
    assert!(((a.center - b.center).abs() - (a.size + b.size) * 0.5).max_element() < 0.);
    // Replay both sides together through resident placement, then try
    // moving just the southern trunk into the northern one's setback.
    let mut s = Session::default();
    s.execute(serde_json::from_value(json!({"op":"map","plan":{"sites":sites}})).unwrap())
        .unwrap();
    b.center = DVec2::new(a.center.x, 0.25);
    assert!(b.center.y > 0.);
    assert!(
        s.execute(Command::Site {
            id: south.into(),
            site: b
        })
        .is_err()
    );
}

#[test]
fn wide_bake_has_continuous_halos_clear_plots_and_one_peak_scale() {
    // Use the smallest of the out-of-core sizes and assemble a full
    // oracle *only* in this test. Each halo overlaps three sample rows.
    let recipe = Recipe {
        side: 768,
        homes: 4,
        ..range()
    };
    assert!(
        Session::default()
            .execute(Command::Generate { recipe })
            .is_err()
    );
    let pkg = Package::new(recipe);
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    let mut surface = vec![None; 771 * 771];
    let mut peak = 0f32;
    {
        let mut query = db.prepare("SELECT x,z,samples FROM terrain").unwrap();
        let mut rows = query.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let x = usize::from(row.get::<_, u16>(0).unwrap());
            let z = usize::from(row.get::<_, u16>(1).unwrap());
            let bytes: Vec<u8> = row.get(2).unwrap();
            assert_eq!(bytes.len(), 51 * 51 * 4);
            for (i, sample) in bytes.as_chunks::<4>().0.iter().enumerate() {
                let col = x * 48 + i % 51;
                let line = z * 48 + i / 51;
                let h = f32::from_le_bytes(*sample);
                assert!((0.0..=14.).contains(&h));
                peak = peak.max(h);
                let slot = &mut surface[line * 771 + col];
                if let Some(old) = slot.replace(h) {
                    assert_eq!(old, h, "seam at {col},{line}");
                }
            }
        }
    }
    assert!(surface.iter().all(Option::is_some));
    assert_eq!(peak, 14.);
    let pixels: Vec<u8> = db
        .query_row("SELECT heights FROM overview", [], |row| row.get(0))
        .unwrap();
    assert_eq!(pixels.len(), 64 * 64);
    for (i, v) in pixels.iter().enumerate() {
        let h = surface[(i / 64 * 12 + 7) * 771 + i % 64 * 12 + 7].unwrap();
        assert_eq!(*v, (f64::from(h) * 255. / 14.).round() as u8);
    }
    let sites: Vec<strategy_engine::Site> = db
        .prepare("SELECT plan FROM sites")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|s| serde_json::from_str(&s.unwrap()).unwrap())
        .collect();
    assert_eq!(sites.len(), 4 + 4 * (240 + 64));
    let mut crosses = 0;
    for (i, a) in sites.iter().enumerate() {
        for b in &sites[..i] {
            let gap = (a.center - b.center).abs() - (a.size + b.size) * 0.5;
            assert!(
                gap.max_element() >= 1.5,
                "plots too close: {:?} {:?}",
                a.center,
                b.center
            );
        }
        let edge = (a.center / 48.).round() * 48.;
        if ((a.center - edge).abs() - a.size * 0.5).min_element() < 0. {
            crosses += 1;
        }
    }
    assert!(crosses > 20, "artificial empty borders");
    drop(db);
    let mut stream = pkg.open();
    let at = [-300., -327.];
    let s = focus(&mut stream, at);
    assert_eq!(s["resident"].as_array().unwrap().len(), 9);
    let sample = send(&mut stream, json!({"op":"surface","at":at}));
    assert_eq!(
        sample["elevation"].as_f64().unwrap(),
        f64::from(surface[58 * 771 + 85].unwrap())
    );
    drop(stream);

    for sql in [
        "INSERT INTO overview SELECT heights FROM overview",
        "DELETE FROM overview; INSERT INTO overview VALUES(zeroblob(16))",
        "DELETE FROM overview",
    ] {
        let db = rusqlite::Connection::open(&pkg.0).unwrap();
        db.execute_batch(sql).unwrap();
        drop(db);
        assert!(Stream::open(&pkg.0, false).is_err(), "{sql}");
    }
}

#[test]
fn wide_bake_keeps_site_identity_after_a_distant_save() {
    let pkg = Package::new(Recipe {
        side: 768,
        homes: 4,
        ..range()
    });
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    let (id, plan): (String, String) = db
        .query_row(
            "SELECT id,plan FROM sites WHERE x<2 AND z<2 AND id LIKE 'tree%' LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let tree: strategy_engine::Site = serde_json::from_str(&plan).unwrap();
    drop(db);
    let mut s = pkg.open();
    focus(&mut s, [375., 375.]);
    send(
        &mut s,
        json!({"op":"save","changes":[{"kind":"prop","id":id,"removed":true},{"kind":"door","id":"plot1","angle":12}]}),
    );
    drop(s);
    let mut s = pkg.open();
    assert_eq!(focus(&mut s, tree.center.into())["revision"], 1);
    assert!(
        send(&mut s, json!({"op":"inspect"}))["sites"]
            .get(&id)
            .is_none()
    );
    focus(&mut s, [0., 0.]);
    assert_eq!(
        send(&mut s, json!({"op":"inspect"}))["sites"]["plot1"]["door_angle"],
        12.
    );
}

#[test]
fn missing_region_never_publishes_fake_ground() {
    let pkg = Package::new(range());
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    db.execute(
        "UPDATE terrain SET samples=zeroblob(4) WHERE x=0 AND z=0",
        [],
    )
    .unwrap();
    drop(db);
    let mut s = pkg.open();
    send(&mut s, json!({"op":"focus","at":[-170,-170]}));
    assert!(reject(&mut s, json!({"op":"settle"})).contains("sample count"));
    assert!(reject(&mut s, json!({"op":"surface","at":[-170,-170]})).contains("not resident"));
    assert_eq!(focus(&mut s, [0., 0.])["ready"], true);
}
