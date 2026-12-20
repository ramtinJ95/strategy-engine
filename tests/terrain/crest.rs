use super::{reject, send, stepped_forecast, trip};
use serde_json::{Value, json};
use strategy_engine::{Command, Session};

fn crest() -> Session {
    let mut s = Session::default();
    send(
        &mut s,
        json!({"op":"generate","recipe":{
            "landscape":"highlands","seed":73,"homes":0,"trees":0,"rocks":0
        }}),
    );
    s
}

fn road(width: f64) -> Value {
    json!({"op":"native_road","id":"above","native_width":width,"points":[[22,-4],[22,4]]})
}

fn walk(points: Value) -> Value {
    trip(json!({"on":{"level":"ground","points":points}}), 0.6)
}

fn bytes(s: &mut Session, command: Command) -> Vec<u8> {
    serde_json::to_vec(&s.execute(command).unwrap()).unwrap()
}

const STEEP: &str = "road above: native road too steep for full-width foot clearance";

#[test]
fn narrow_road_survives_reload_and_refused_widening() {
    let mut s = crest();
    send(&mut s, road(0.6));
    let before = bytes(&mut s, Command::Inspect {});
    let plan = serde_json::to_value(&s.world).unwrap();
    assert_eq!(
        plan["roads"]["above"],
        json!({"native_width":0.6,"points":[[22.,-4.],[22.,4.]]})
    );
    let mut loaded = Session::default();
    send(&mut loaded, json!({"op":"map","plan":plan}));
    assert_eq!(bytes(&mut loaded, Command::Inspect {}), before);
    reject(&mut loaded, road(1.3), STEEP);
    assert_eq!(bytes(&mut loaded, Command::Inspect {}), before);
}

#[test]
fn refused_regrade_preserves_the_road_and_live_walk() {
    let start = || {
        let mut s = crest();
        send(&mut s, road(0.6));
        send(&mut s, walk(json!([[22, -4], [22, 4]])));
        send(&mut s, json!({"op":"step","ticks":60}));
        s
    };
    let (mut s, mut control) = (start(), start());
    let before = bytes(&mut s, Command::Inspect {});
    reject(
        &mut s,
        json!({"op":"relief","plan":{"seed":74,"peak":14,"half_pass":10}}),
        STEEP,
    );
    assert_eq!(bytes(&mut s, Command::Inspect {}), before);
    assert_eq!(
        bytes(&mut s, Command::Step { ticks: 60 }),
        bytes(&mut control, Command::Step { ticks: 60 })
    );
}

#[test]
fn follow_the_crest_but_stop_on_the_steeper_flank() {
    let mut s = crest();
    // Seed 73's baked vertices at x=22, z=-4..4 are one metre apart in plan.
    // Sum sqrt(1 + (h[i+1]-h[i])²) over the eight rises (body lift cancels).
    // At 2 m/s and 60 Hz this takes ceil(30 * 8.086405830352009) ticks.
    let top = stepped_forecast(&mut s, walk(json!([[22, -4], [22, 4]])), 300);
    assert_eq!(top["status"], "arrived");
    assert_eq!(top["distance"], 8.086405830352009);
    assert_eq!(top["tick"], 243);
    let flank = stepped_forecast(&mut s, walk(json!([[29, -4], [29, 4]])), 300);
    assert_eq!(flank["status"], "blocked");
    assert_eq!(flank["hit"]["part"], "relief");
    assert_eq!(flank["tick"], 0);
}

#[test]
fn crest_and_flat_control_meet_only_with_the_explicit_waypoint() {
    // Tick 120 is 4 m. Subtract the three hypotenuses from z=-3 to 0:
    // -3 - (4 - 3.0062466392676916) / 1.0067218116455583 = -3.987118138533174.
    // Back up two f64 steps (2 * 2^-51) so the forward sum lands on 4
    // exactly with or without the waypoint. One step only synchronizes
    // the split walk: the unsplit grid cuts round differently.
    let z = -3.987118138533175;
    for (points, offsets) in [
        (
            json!([[22, z], [22, 0], [22, 4]]),
            [-0.03330777722671974, 0., 0.033247205280867144],
        ),
        // The unsplit cut uses t = -z/(4-z) = 0.49919358514276396.
        // z*(1-t) + 4*t rounds to 2^-52. Keep this replay bit: inserting
        // a waypoint would silently turn the unsplit case into the first.
        (
            json!([[22, z], [22, 4]]),
            [
                -0.03330777722671953,
                2.220446049250313e-16,
                0.033247205280867366,
            ],
        ),
    ] {
        let mut s = crest();
        send(&mut s, walk(points));
        for (tick, ticks, position) in [
            (119, 119, [22., 13.508275551051694, offsets[0]]),
            (120, 1, [22., 13.506970527172088, offsets[1]]),
            // u = (121/30 - 4) / 1.0025905351062887 on the next facet.
            // Even constant x rounds up one ULP in 22*(1-u) + 22*u.
            (121, 1, [22.000000000000004, 13.504575855561411, offsets[2]]),
        ] {
            let at = send(&mut s, json!({"op":"step","ticks":ticks}));
            assert_eq!(at["tick"], tick);
            assert_eq!(at["position"], json!(position));
        }
        let end = send(&mut s, json!({"op":"step","ticks":180}));
        assert_eq!(end["status"], "arrived");
        assert_eq!(end["tick"], 243);
    }

    // A separate world, not a tunnel under the ridge yet.
    let mut flat = Session::default();
    send(&mut flat, walk(json!([[18, 0], [26, 0]])));
    let at = send(&mut flat, json!({"op":"step","ticks":120}));
    assert_eq!(at["tick"], 120);
    assert_eq!(at["position"], json!([22., 1.1200000071525573, 0.]));
    let end = send(&mut flat, json!({"op":"step","ticks":120}));
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["tick"], 240);
}
