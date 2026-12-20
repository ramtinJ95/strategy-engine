use serde_json::{Value, json};
use strategy_engine::{Command, Fingerprint, Reply, Session};

fn layout() -> Value {
    json!({
        "roads":{"path":[[-5,0],[5,0]]},
        "sites":{
            "from":{"center":[-9,0],"size":[4,4],"door":"east","door_angle":90},
            "to":{"center":[9,0],"size":[4,4],"door":"west","door_angle":90},
            "extra":{"center":[0,24],"size":[6,6],"door":"north"}
        }
    })
}

fn map(plan: &Value) -> Session {
    let mut s = Session::default();
    let cmd = json!({"op":"map","plan":plan});
    s.execute(serde_json::from_value(cmd).unwrap()).unwrap();
    s
}

fn read(s: &mut Session) -> Fingerprint {
    for cmd in [
        json!({"op":"traffic","flows":[{"from":"from","to":"to","count":1,"interval_ticks":24}]}),
        json!({"op":"step","ticks":60}),
    ] {
        s.execute(serde_json::from_value(cmd).unwrap()).unwrap();
    }
    let Reply::Fingerprint(f) = s.execute(Command::Fingerprint {}).unwrap() else {
        unreachable!()
    };
    f
}

fn compare(a: &Value, b: &Value, field: &str) {
    let (mut before, mut after) = (read(&mut map(a)), read(&mut map(b)));
    assert_ne!(
        before.sections.remove("plan"),
        after.sections.remove("plan"),
        "{field}"
    );
    assert_ne!(before.combined, after.combined, "{field}");
    assert_eq!(before.sections, after.sections, "{field}");
}

#[test]
fn fingerprint_tracks_boulder_level_off_the_delivery_route() {
    let mut plan = layout();
    plan["spans"]["pass"] = json!({"center":[40,40],"size":[36,12],"height":5,
        "clear_height":3.25,"opening_width":10});
    plan["sites"]["boulder"] =
        json!({"center":[43,42.5],"size":[3,3],"prop":"boulder","level":"ground"});
    let mut raised = plan.clone();
    raised["sites"]["boulder"]["level"] = json!("pass");
    compare(&plan, &raised, "site level");

    // Both plots are outside the span. Swap explicit and implicit ground:
    // the suffix still contains exactly one "ground", but on a different ID.
    plan["sites"]["boulder"]["center"] = json!([65, 40]);
    plan["sites"]["other"] = json!({"center":[75,40],"size":[3,3],"prop":"boulder"});
    let mut swapped = plan.clone();
    swapped["sites"]["boulder"]
        .as_object_mut()
        .unwrap()
        .remove("level");
    swapped["sites"]["other"]["level"] = json!("ground");
    compare(&plan, &swapped, "site level owner");
}

#[test]
fn fingerprint_tracks_the_terrace_landing_off_the_route() {
    let mut plan = layout();
    plan["terrace"] = json!({"edge_z":-48,"stair_x":20,"steps":20});
    plan["spans"]["pass"] = json!({"center":[40,-40],"size":[16,12],"height":3.6,
        "clear_height":3.25,"opening_width":5,"orientation":"north_south","north_terrace_x":41});
    let mut edited = plan.clone();
    edited["spans"]["pass"]["north_terrace_x"] = json!(42);
    compare(&plan, &edited, "north_terrace_x");
}

#[test]
fn fingerprint_tracks_turned_bank_fields_off_the_delivery_route() {
    let mut north = layout();
    north["spans"]["pass"] = json!({"center":[40,40],"size":[16,12],"height":5,
        "clear_height":3.25,"opening_width":5,"orientation":"north_south",
        "north_bank":{"length":11,"height":5,"link_x":41},"south_bank":null});
    let bank = &north["spans"]["pass"]["north_bank"];
    for (field, value) in [
        ("/north_bank", Value::Null),
        ("/south_bank", bank.clone()),
        ("/north_bank/length", json!(12)),
        // Snapped to 5 m in the geometry, but distinct in the authored plan.
        ("/north_bank/height", json!(5.0000005)),
        ("/north_bank/link_x", json!(42)),
        ("/north_bank/link_x", Value::Null),
    ] {
        let mut edited = north.clone();
        *edited["spans"]["pass"].pointer_mut(field).unwrap() = value;
        compare(&north, &edited, field);
    }

    let mut south = north.clone();
    let span = &mut south["spans"]["pass"];
    span["south_bank"] = span["north_bank"].take();
    compare(&north, &south, "north vs south");

    let mut west = north.clone();
    let span = &mut west["spans"]["pass"];
    span["orientation"] = json!("east_west");
    span["north_bank"] = Value::Null;
    span["west_bank"] = json!({"length":11,"height":5,"link_z":41});
    compare(&north, &west, "north vs west");
}

// Keep the delivery in the flat pass. Only the saved river controls differ,
// never the roads, buildings or traffic state.
fn river_plan() -> Value {
    json!({
        "roads":{"path":[[-2,0],[2,0]]},
        "sites":{
            "from":{"center":[-6,0],"size":[4,4],"door":"east","door_angle":90},
            "to":{"center":[6,0],"size":[4,4],"door":"west","door_angle":90}
        },
        "relief":{"seed":3,"side":96,"peak":14,"half_pass":10},
        "hydrology":{"spillway":{"id":1,"at":[24,-16],"release_lps":1450},"runoff_mm_day":20}
    })
}

#[test]
fn fingerprint_matches_wet_map_and_independent_hydrology_edit() {
    let mut plan = river_plan();
    let mut wet = map(&plan);
    let water = plan["hydrology"].take();
    let mut dry = map(&plan);
    let edit = json!({"op":"hydrology","plan":water});
    dry.execute(serde_json::from_value(edit).unwrap()).unwrap();
    assert_eq!(read(&mut wet), read(&mut dry));
}

fn compare_river(field: &str, value: Value) {
    let plan = river_plan();
    let mut edited = plan.clone();
    *edited.pointer_mut(field).unwrap() = value;
    compare(&plan, &edited, field);
}

macro_rules! river_fields {
    ($($test:ident: $field:literal => $value:expr),+ $(,)?) => {$(
        #[test]
        fn $test() {
            compare_river($field, $value);
        }
    )+};
}

river_fields! {
    fingerprint_hydrology: "/hydrology" => Value::Null,
    fingerprint_runoff: "/hydrology/runoff_mm_day" => json!(21),
    fingerprint_spillway: "/hydrology/spillway" => json!({"id":2,"at":[28,-16],"release_lps":1450}),
    fingerprint_spillway_id: "/hydrology/spillway/id" => json!(2),
    fingerprint_spillway_at: "/hydrology/spillway/at" => json!([28,-16]),
    fingerprint_spillway_sign: "/hydrology/spillway/at/0" => json!(-24),
    fingerprint_spillway_release: "/hydrology/spillway/release_lps" => json!(1500),
}

#[test]
fn fingerprint_distinguishes_adjacent_optional_site_heights() {
    let (mut wall, mut roof) = (layout(), layout());
    wall["sites"]["extra"]["wall_height"] = json!(3.0);
    roof["sites"]["extra"]["roof_rise"] = json!(3.0);
    compare(&wall, &roof, "wall_height vs roof_rise");
}

#[test]
fn progression_rate_and_remainder_are_plan_state() {
    let fixed = layout();
    let mut running = fixed.clone();
    running["environment"] = json!({"progression":{"rate":7,"remainder":60}});
    compare(&fixed, &running, "opt-in at noon");
    let mut edited = running.clone();
    edited["environment"]["progression"]["remainder"] = json!(61);
    compare(&running, &edited, "one sixtieth of a second");
    // Both reach 480 at tick 60. Only the rate distinguishes them.
    edited["environment"]["progression"] = json!({"rate":8});
    compare(&running, &edited, "rate");
}

#[test]
fn fingerprint_tracks_authored_fields_off_the_delivery_route() {
    // All changes go through map validation, not a private World edit.
    let check = |base: &Value, at: &str, field: &str, value: Value| {
        let mut edited = base.clone();
        edited.pointer_mut(at).unwrap()[field] = value;
        compare(base, &edited, field);
    };
    let mut plan = layout();
    plan["environment"] = json!({"minute":720});
    check(&plan, "/environment", "minute", json!(600));
    let site = "/sites/extra";
    for (field, value) in [
        ("door", Value::Null),
        ("wall_height", json!(3.0)),
        ("roof_rise", json!(3.0)),
        ("door_angle", json!(45)),
        ("landmark", json!("sails")),
        ("asset_seed", json!(7)),
    ] {
        check(&plan, site, field, value);
    }
    plan["sites"]["extra"]["door"] = Value::Null;
    check(&plan, site, "prop", json!("oak"));

    let building = &mut plan["sites"]["extra"];
    *building = json!({"center":[0,24],"size":[6,5.25],"door":"east",
        "wall_height":3.64,"roof_rise":1.33,"door_angle":90});
    let kit = json!({"roof":"hip","front_bay":"window","side_bay":"window",
        "plaster":"lime","tile":"tile"});
    check(&plan, site, "construction", kit.clone());
    plan["sites"]["extra"]["construction"] = kit;
    check(
        &plan,
        "/sites/extra/construction",
        "plaster",
        json!("ochre"),
    );

    let mut plan = layout();
    plan["spans"]["pass"] = json!({"center":[0,-40],"size":[16,12],"height":5,
        "clear_height":3.25,"opening_width":5,"orientation":"east_west"});
    let span = "/spans/pass";
    check(&plan, span, "orientation", json!("north_south"));
    check(&plan, span, "stair_x", json!(5));
    let bank = json!({"length":11,"height":5});
    check(&plan, span, "west_bank", bank.clone());
    check(&plan, span, "east_bank", bank.clone());
    plan["spans"]["pass"]["west_bank"] = bank;
    check(&plan, "/spans/pass/west_bank", "link_z", json!(-40));

    let mut plan = layout();
    plan["terrace"] = json!({"edge_z":-25,"stair_x":0,"steps":10});
    check(&plan, "/terrace", "steps", json!(11));
    let mut plan = layout();
    plan["relief"] = json!({"seed":17,"peak":4,"half_pass":18});
    check(&plan, "/relief", "seed", json!(18));
    let mut plan = layout();
    plan["roads"]["spur"] = json!([[-5, -20], [5, -20]]);
    check(&plan, "/roads", "spur", json!([[-5, -20], [6, -20]]));
}
