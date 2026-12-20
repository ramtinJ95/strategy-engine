use super::{hillside, ridge, send};
use serde_json::{Value, json};
use strategy_engine::Session;

fn round_trip(s: &mut Session) -> Value {
    let save = serde_json::to_string(&s.world).unwrap();
    let before = send(s, json!({"op":"inspect"}));
    let plan: Value = serde_json::from_str(&save).unwrap();
    send(s, json!({"op":"map","plan":plan}));
    assert_eq!(serde_json::to_string(&s.world).unwrap(), save);
    assert_eq!(send(s, json!({"op":"inspect"})), before);
    before
}

#[test]
fn legacy_roads_resolve_once_and_save_their_level() {
    let layered = round_trip(&mut ridge());
    for (id, level) in [("ascent", "ridge"), ("approach", "ground")] {
        assert_eq!(layered["roads"][id]["level"], level);
    }
    for (id, level) in [
        ("west", "ridge"),
        ("east", "ridge"),
        ("north", "ground"),
        ("south", "ground"),
    ] {
        assert_eq!(layered["paths"][id]["level"], level);
    }
    let generated = layered["generated_roads"].as_array().unwrap();
    assert_eq!(generated.len(), 4);
    for r in generated {
        let p = &r["points"][0];
        let outside = p[1].as_f64().unwrap().abs() > 6.;
        assert_eq!(r["level"], if outside { "ground" } else { "ridge" });
    }
    let mut plain = hillside();
    send(
        &mut plain,
        json!({"op":"road","id":"lane","level":"ground","points":[[12,2],[18,2]]}),
    );
    let flat = round_trip(&mut plain);
    assert!(flat["roads"]["lane"].is_array());
    assert!(flat["paths"]["mill"].is_array());
    assert!(
        flat["generated_roads"]
            .as_array()
            .unwrap()
            .iter()
            .all(Value::is_array)
    );
}
