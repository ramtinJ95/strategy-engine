use super::{Part, Session, Value, height, json, send};

const LANDING: &str = include_str!("../../scenes/dry-landing.jsonl");

fn map() -> Value {
    serde_json::from_str(LANDING.lines().next().unwrap()).unwrap()
}

fn refuse(s: &mut Session, edit: Value, reason: &str) {
    assert_eq!(
        s.execute(serde_json::from_value(edit).unwrap())
            .unwrap_err(),
        reason
    );
}

#[test]
fn full_width_to_the_lip_and_back() {
    let mut s = Session::default();
    let mut replies = LANDING
        .lines()
        .map(|line| send(&mut s, serde_json::from_str(line).unwrap()));
    let [_, surface, forecast, start, end] = std::array::from_fn(|_| replies.next().unwrap());
    assert_eq!(surface["elevation"], 2.35);
    // The native centre rail starts at 1.3618943691253662 at z=-96.
    // Seven of its eight equal rises remain from -95 to -88, then
    // one flat metre. 8.053192... m at 2 m/s × 60 Hz rounds up to 242.
    let rise = (2.35 - 1.3618943691253662) / 8.;
    let distance = 7. * f64::hypot(1., rise) + 1.;
    assert!((forecast["distance"].as_f64().unwrap() - distance).abs() < 1e-12);
    assert_eq!(forecast["points"], start["points"]);
    assert_eq!(end["tick"], 242);
    assert_eq!(end["status"], "arrived");
    for key in ["position", "status", "distance", "points", "tick"] {
        assert_eq!(end[key], forecast[key]);
    }
    let saved = json!(s.world);
    assert_eq!(saved["fills"], map()["plan"]["fills"]);
    send(&mut s, json!({"op":"map","plan":saved}));
    // Enter over the toe, then walk back down across it. Either way
    // the profile must meet native ground at the toe, not a step.
    for points in [[[96, -97], [96, -87]], [[96, -87], [96, -97]]] {
        let request =
            json!({"op":"forecast","route":{"points":points},"speed":2,"width":0.6,"height":1.8});
        assert_eq!(send(&mut s, request)["status"], "arrived");
    }
    // Tangency on the low side hits the east wall: don't certify a
    // road for a 1 m body which would be blocked at the first tick.
    let outside =
        |x| json!({"op":"native_road","id":"rise","points":[[x,-90],[x,-87]],"native_width":1});
    refuse(
        &mut s,
        outside(97.5),
        "road rise: native road crosses a retained side",
    );
    send(&mut s, outside(97.50001));
    for points in [
        [[96., -91.], [98., -91.]],
        [[96., -87.], [96., -85.]],
        [[96., -95.], [96.125, -87.]],
    ] {
        refuse(
            &mut s,
            json!({"op":"forecast","route":{"points":points},"speed":2,"width":2,"height":1.8}),
            "walking footprint crosses a retained side",
        );
        refuse(
            &mut s,
            json!({"op":"native_road","id":"rise","points":points,"native_width":2}),
            "road rise: native road crosses a retained side",
        );
    }
}

#[test]
fn lip_wall_and_native_toe_share_the_rendered_faces() {
    let mut s = Session::default();
    send(&mut s, map());
    // Three rounded barycentric products can move a level top one ULP.
    assert_eq!(height(&s, 95.8, -87.478), 2.35);
    let outside = 1.3847458362579346;
    assert_eq!(height(&s, 96., -96.5), outside);
    assert_eq!(height(&s, 96., -96.), 1.3618943691253662);
    // Halfway down the NW/SE diagonal of the first cell.
    let east = 1.3618943691253662;
    let ne_rail = east + (2.35 - east) / 8.;
    assert!((height(&s, 95.5, -95.5) - (1.283536434173584 + ne_rail) / 2.).abs() < 1e-12);
    for (x, y, z, yaw, face_y) in [
        (96., 2.35, -87., 0, f64::from(2.35_f32)),
        (97., 1.5, -87., 90, 1.5),
        (96., outside, -96.5, 0, outside),
    ] {
        let pick = send(
            &mut s,
            json!({"op":"pick","camera":{"target":[x,z],"target_y":y,"yaw":yaw,
            "tilt":30,"span":12,"size":[100,100]},"pixel":[50,50]}),
        );
        assert_eq!(pick["terrain"], "relief");
        // The lip rounds down in the mesh. Allow for the 1 nm contact
        // margin, but require the f64 hit to stay on the 30° centre ray.
        let elevation = pick["elevation"].as_f64().unwrap();
        assert!((elevation - face_y).abs() < 1e-8);
        let along = usize::from(yaw == 0);
        let aim = [x, z];
        assert_eq!(pick["ground"][1 - along], aim[1 - along]);
        let expected = aim[along] + (elevation - y) * 3_f64.sqrt();
        assert!((pick["ground"][along].as_f64().unwrap() - expected).abs() < 1e-12);
    }
    assert_eq!(
        send(&mut s, json!({"op":"water","at":[96,-87]}))["bed_elevation"],
        2.35
    );
    let rain = |at, drift| s.world.shelter(at, drift).unwrap().unwrap().position;
    // The native bed is still available for grading, but it is no
    // longer a rain surface under a finished cell.
    assert!((rain([96., 0., -87.], [0., 0.]).y - 2.35).abs() < 1e-6);
    assert!((rain([97.4, 1., -87.], [1., 0.]).x - 97.).abs() < 1e-8);
    assert!((rain([96., 0., -96.5], [0., 0.]).y - outside).abs() < 1e-8);
    let hit = s
        .world
        .sweep([99., 1.5, -87.], [96., 1.5, -87.], [0.1; 3])
        .unwrap()
        .unwrap();
    assert_eq!(hit.part, Part::Relief);
    assert!((hit.position.x - 97.05).abs() < 1e-8);
}

#[test]
fn the_contact_envelope_includes_the_rounded_lip_above_the_native_peak() {
    let mut s = Session::default();
    let mut layout = map();
    layout["plan"]["relief"]["peak"] = json!(1);
    layout["plan"]["fills"][0]["top"] = json!(2.015);
    layout["plan"]["roads"] = json!({});
    send(&mut s, layout);
    // The top face rounds UP by 105 nm. The broad phase must not cull
    // a ray that starts on it just because the authored top is lower.
    let drawn = f64::from(2.015_f32);
    assert_eq!(height(&s, 96., -87.), 2.015);
    let at = [96., drawn, -87.];
    let hit = s.world.shelter(at, [0.; 2]).unwrap().unwrap();
    assert_eq!(hit.position.to_array(), at);
}

#[test]
fn the_opposite_toe_also_ties_into_native_ground() {
    let mut s = Session::default();
    let mut layout = map();
    layout["plan"]["fills"]
        .as_array_mut()
        .unwrap()
        .push(json!({"toe":[95,-64],"end":[97,-68],"top":2.35}));
    send(&mut s, layout.clone());
    // Native ground falls faster than the rail: a descending taper
    // can still be fill. Do not turn the far wall into a one-cell slope.
    let toe = 2.4021146297454834;
    assert_eq!(height(&s, 96., -64.), toe);
    assert_eq!(height(&s, 96., -65.), (toe + 2.35) / 2.);
    assert_eq!(height(&s, 96., -66.), 2.35);
    assert_eq!(height(&s, 96., -68.), 2.35);
    assert_eq!(height(&s, 96., -69.), 1.6311403512954712);
    assert_eq!(height(&s, 96., -87.), 2.35);
    layout["plan"]["fills"][1] = json!({"toe":[97,-96],"end":[99,-86],"top":2.35});
    refuse(&mut s, layout, "retained fill intersects a structure");
}

// At length 3 the first row after the native toe is already level.
// Each fill fails at one interior vertex; even the edges pass.
fn interior_fills() -> (Value, Value, Value) {
    let layout = json!({"op":"map","plan":{"sites":{},
        "relief":{"seed":73,"peak":1,"half_pass":10}}});
    let cut = json!({"toe":[31,-31],"end":[33,-28],"top":0.71});
    let high = json!({"toe":[33,10],"end":[35,13],"top":2.35});
    (layout, cut, high)
}

#[test]
fn fill_cannot_cut_an_interior_vertex() {
    let (mut layout, cut, _) = interior_fills();
    let mut s = Session::default();
    send(&mut s, layout.clone());
    // Next highest bed on the level part is 0.6994 m.
    assert_eq!(height(&s, 32., -30.), 0.7300437688827515);
    layout["plan"]["fills"] = json!([cut]);
    refuse(&mut s, layout, "retained fill would cut native ground");
}

#[test]
fn fill_cannot_raise_an_interior_vertex_over_two_metres() {
    let (mut layout, _, high) = interior_fills();
    let mut s = Session::default();
    send(&mut s, layout.clone());
    // Next lowest is 0.3533 m, so a 2.35 m top adds <2 m everywhere else.
    assert_eq!(height(&s, 34., 11.), 0.34055233001708984);
    layout["plan"]["fills"] = json!([high]);
    refuse(
        &mut s,
        layout,
        "retained fill exceeds 2 m above native ground",
    );
}

#[test]
fn fill_refusal_names_the_first_failure_in_authored_order() {
    let (mut layout, cut, high) = interior_fills();
    let mut s = Session::default();
    layout["plan"]["fills"] = json!([cut, high]);
    refuse(
        &mut s,
        layout.clone(),
        "retained fill would cut native ground",
    );
    layout["plan"]["fills"] = json!([high, cut]);
    refuse(
        &mut s,
        layout,
        "retained fill exceeds 2 m above native ground",
    );
}

#[test]
fn fill_height_is_relative_and_each_refusal_keeps_the_delivery() {
    let mut s = Session::recording().unwrap();
    let mut layout = map();
    let plan = &mut layout["plan"];
    plan["sites"] = json!({
        "north":{"center":[0,-9],"size":[4,4],"door":"south","door_angle":90},
        "south":{"center":[0,9],"size":[4,4],"door":"north","door_angle":90}
    });
    plan["roads"] = json!({"pass":[[0,-5],[0,5]]});
    let fills = plan.as_object_mut().unwrap().remove("fills").unwrap();
    let start = |s: &mut Session, plan: &Value| {
        send(s, json!({"op":"map","plan":plan}));
        send(
            s,
            json!({"op":"traffic","flows":[{"from":"north","to":"south","count":1,"interval_ticks":24}]}),
        );
        send(s, json!({"op":"step","ticks":60}));
        send(s, json!({"op":"fingerprint"}))
    };
    let mut bare = start(&mut s, plan);
    assert!(json!(s.world).get("fills").is_none());
    // Deepest retained corner: f32 bed plus exactly 2 m is representable
    // in f64. The adjacent top above it must fail, not round down to f32.
    let limit = height(&s, 97., -86.) + 2.;
    assert_eq!(limit, 2.568285822868347);
    plan["fills"] = fills;
    plan["fills"][0]["top"] = json!(limit);
    let fingerprint = start(&mut s, plan);
    let mut filled = fingerprint.clone();
    assert_ne!(bare["combined"], filled["combined"]);
    assert_ne!(
        bare["sections"].as_object_mut().unwrap().remove("plan"),
        filled["sections"].as_object_mut().unwrap().remove("plan")
    );
    assert_eq!(bare["sections"], filled["sections"]);

    let before = json!(s.world);
    let trial = send(&mut s, json!({"op":"step","ticks":0}));
    let mut reject = |edit, reason: &str| {
        refuse(&mut s, edit, reason);
        assert_eq!(json!(s.world), before);
        assert_eq!(send(&mut s, json!({"op":"step","ticks":0})), trial);
        assert_eq!(send(&mut s, json!({"op":"fingerprint"})), fingerprint);
    };
    let mut raised = layout.clone();
    raised["plan"]["fills"][0]["top"] = json!(limit.next_up());
    reject(raised, "retained fill exceeds 2 m above native ground");
    let mut cut = layout.clone();
    cut["plan"]["fills"][0]["top"] = json!(0.5);
    reject(cut, "retained fill would cut native ground");
    let mut span = layout.clone();
    span["plan"]["spans"]["ridge"] = json!({"center":[96,-90],"size":[16,12],
        "height":5,"clear_height":3.25,"opening_width":5});
    reject(span, "retained fill intersects a structure");
    let mut smaller = layout.clone();
    smaller["plan"]["relief"]["side"] = json!(192);
    reject(
        smaller,
        "fill needs a 2..16 m eastward width and 3..64 m length in one relief band",
    );
    let mut buried = layout;
    buried["plan"]["sites"]["stone"] = json!({"center":[96,-90],"size":[1,1],"prop":"boulder"});
    reject(buried, "site stone: retained fill would displace a plot");
    reject(
        json!({"op":"hydrology","plan":{"spillway":{"id":1,"at":[48,-40],"release_lps":1450},
        "runoff_mm_day":20}}),
        "retained fill requires dry relief",
    );
    reject(
        json!({"op":"relief","plan":{"seed":73,"peak":1,"half_pass":10,"side":384}}),
        "retained fill exceeds 2 m above native ground",
    );
    reject(
        json!({"op":"relief","plan":{"seed":73,"peak":14,"half_pass":10,"side":192}}),
        "relief change leaves a retained fill outside its band",
    );
    // Restore verifies the saved Plan's digest against the assembled
    // World's. Dropping fills from either encoding must break the replay.
    let trace = json!(s.export_journal().unwrap());
    s.prepare_restore(
        serde_json::from_value(before).unwrap(),
        serde_json::from_value(trace).unwrap(),
    )
    .unwrap()
    .publish();
    assert_eq!(send(&mut s, json!({"op":"fingerprint"})), fingerprint);
    assert_eq!(send(&mut s, json!({"op":"step","ticks":1}))["tick"], 61);
}
