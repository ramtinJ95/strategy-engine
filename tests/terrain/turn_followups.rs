use super::{near, send};
use serde_json::{Value, json};
use strategy_engine::Session;

fn ridge(orientation: &str) -> Value {
    json!({"op":"map","plan":{"sites":{},"spans":{"ridge":{
        "center":[0,0],"size":[36,12],"height":5,"clear_height":3.25,
        "opening_width":5,"orientation":orientation}}}})
}

fn refusal(map: Value) -> String {
    Session::default()
        .execute(serde_json::from_value(map).unwrap())
        .unwrap_err()
}

#[test]
fn east_west_refuses_a_south_bank_alone() {
    let mut map = ridge("east_west");
    map["plan"]["spans"]["ridge"]["south_bank"] = json!({"length":4,"height":5});
    assert_eq!(
        refusal(map),
        "span ridge: east_west spans do not support north_bank or south_bank"
    );
}

#[test]
fn turned_refusal_names_the_unsupported_ends() {
    for field in ["east_bank", "west_bank", "stair_x"] {
        let mut map = ridge("north_south");
        map["plan"]["spans"]["ridge"][field] = if field == "stair_x" {
            json!(-5)
        } else {
            json!({"length":4,"height":5})
        };
        assert_eq!(
            refusal(map),
            "span ridge: north_south spans do not support stairs or banks on the west or east ends"
        );
    }
}

#[test]
fn lifted_cap_keeps_both_shoulders_and_slanted_rain_hits_their_sides() {
    let mut s = Session::default();
    send(&mut s, ridge("north_south"));
    // The shoulders occupy |x| <= 6 and 2.5 <= |z| <= 18.
    // Aim at the middle of the top face, well inside the physical rim.
    for z in [-12, 12] {
        let pick = send(
            &mut s,
            json!({"op":"pick","cutaway":"ridge","pixel":[480,300],
            "camera":{"target":[0,z],"target_y":5,"yaw":90,"tilt":75}}),
        );
        assert_eq!(pick["level"], "ridge");
        assert_eq!(pick["terrain"], "span");
        near(&pick["elevation"], 5.);
        near(&pick["ground"][0], 0.);
        near(&pick["ground"][1], f64::from(z));

        // Trace upstream one metre inward per metre of rise. From x=-9
        // reach -6 at y=1+3=4, mirroring +9 to +6. From ±11 the
        // five metres to the side put the ray at y=6, above both the
        // shoulder top here and the cap over the opening (both y=5).
        for side in [-1, 1] {
            let mut rain = |x: i32| {
                send(
                    &mut s,
                    json!({"op":"shelter","at":[side*x,1,z],"drift":[side,0]}),
                )
            };
            let hit = &rain(9)["cover"];
            assert_eq!(hit["level"], "ridge");
            assert_eq!(hit["part"], "span");
            assert_eq!(
                hit["position"],
                json!([6.0 * f64::from(side), 4.0, f64::from(z)])
            );
            assert!(rain(11)["cover"].is_null());
        }
    }
}
