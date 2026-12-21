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

#[test]
fn fingerprint_matches_wet_map_and_independent_hydrology_edit() {
    let mut plan = json!({
        "roads":{"path":[[-2,0],[2,0]]},
        "sites":{
            "from":{"center":[-6,0],"size":[4,4],"door":"east","door_angle":90},
            "to":{"center":[6,0],"size":[4,4],"door":"west","door_angle":90}
        },
        "relief":{"seed":3,"side":96,"peak":14,"half_pass":10},
        "hydrology":{"spillway":{"id":1,"at":[24,-16],"release_lps":1450},"runoff_mm_day":20}
    });
    let mut wet = map(&plan);
    let water = plan["hydrology"].take();
    let mut dry = map(&plan);
    let edit = json!({"op":"hydrology","plan":water});
    dry.execute(serde_json::from_value(edit).unwrap()).unwrap();
    assert_eq!(read(&mut wet), read(&mut dry));
}

#[test]
fn fingerprint_tracks_plan_changes_off_the_delivery_route() {
    let base = layout();
    let mut edited = base.clone();
    edited["sites"]["extra"]["wall_height"] = json!(3.0);
    let (mut before, mut after) = (read(&mut map(&base)), read(&mut map(&edited)));
    assert_ne!(
        before.sections.remove("plan"),
        after.sections.remove("plan")
    );
    assert_ne!(before.combined, after.combined);
    assert_eq!(before.sections, after.sections);
}
