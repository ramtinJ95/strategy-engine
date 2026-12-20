use super::*;
use crate::traffic::custody::{Event, Stage, Ticket};

const REPLAY: &str = include_str!("../../../../../../tests/terrain/wet-freight.jsonl");

// 60 ticks/s at 2 m/s: 30 ticks/m. Starting at (3,-6), travel 3 m
// west to x=0, 12 m along it, then 3 m west. The 0.8 m crate reaches
// each seam 12 ticks before its centre. Credit needs all 18 m.
const CREDIT: u64 = 540;

fn carrier(s: &mut Stream, world: &World, tick: u64) {
    let t = s.cache.traffic().unwrap();
    let position = t.agents[0].position;
    if tick == CREDIT {
        assert!(position.is_none());
        return;
    }
    let p = position.unwrap();
    let d = tick as f64 / 30.;
    let (x, z, key) = match tick {
        0..=90 => (3. - d, -6., [4, 3]),
        91..=269 => (0., d - 9., [4, 3]),
        270..=450 => (0., d - 9., [4, 4]),
        451..=539 => (15. - d, 6., [3, 4]),
        541 => (-3., 6., [3, 4]), // Leaving empty.
        _ => panic!("unexpected tick {tick}"),
    };
    let at = DVec2::new(p.x, p.z);
    assert!(at.abs_diff_eq(DVec2::new(x, z), 1e-12), "{tick}: {p:?}");
    assert_eq!(owner(384, at), key, "tick {tick}");
    assert_eq!(sample(s, world, at.to_array()).1.depth, 0.);
}

fn checkpoint(s: &mut Stream, r: &mut Session, plan: &World, tick: u64) {
    same(s, r, json!({"op":"resident","id":0})).unwrap();
    same(s, r, json!({"op":"custody_trace","since":0})).unwrap();
    let t = s.cache.traffic().unwrap();
    assert_eq!(t.tick, tick);
    let crate::Reply::Fingerprint(expected) = r.execute(Command::Fingerprint {}).unwrap() else {
        unreachable!()
    };
    assert_eq!(expected.sections.len(), 9);
    assert_eq!(t.fingerprint(plan), expected);

    let credited = tick >= CREDIT;
    let supply = t.supply.as_ref().unwrap();
    let [source, destination] = supply.stock.as_slice() else {
        panic!("expected two grain bins")
    };
    assert_eq!((source.site.as_str(), source.units), ("plot1", 0));
    assert_eq!(
        (destination.site.as_str(), destination.units),
        ("plot2", u32::from(credited))
    );
    assert_eq!(supply.requests[0].delivered, u32::from(credited));

    let event = |tick, stage| Event {
        tick,
        stage,
        resident: 0,
        ticket: Ticket {
            request: 0,
            unit: 0,
            attempt: 1,
        },
    };
    let events = [
        event(0, Stage::Reserved),
        event(0, Stage::Carried),
        event(CREDIT, Stage::AtDestination),
        event(CREDIT, Stage::Delivered),
    ];
    let trace = t.custody_trace(Some(0), None).unwrap();
    let history: Vec<_> = trace.events.iter().map(|row| row.event).collect();
    assert_eq!(history, events[..if credited { 4 } else { 2 }]);
    assert_eq!(trace.active.len(), usize::from(!credited));
    if !credited {
        assert_eq!(trace.active[0].event, events[1]);
        assert_eq!(trace.active[0].good, "grain");
    }
    carrier(s, &r.world, tick);
}

#[test]
fn wet_freight_matches_through_eviction_and_offscreen_credit() {
    let mut scene: Value =
        serde_json::from_str(include_str!("../../../../../../scenes/long-river.jsonl")).unwrap();
    scene["recipe"]["side"] = json!(384);
    let pkg = Package::new(&scene.to_string());
    let mut r = pkg.resident();
    let plan = baked_world(&pkg);
    let mut s = pkg.stream();
    let mut tick = 0;
    let mut stops = vec![];
    let mut views = vec![];
    let mut last_eviction = 0;
    for line in REPLAY.lines() {
        let cmd: Value = serde_json::from_str(line).unwrap();
        match action(cmd.clone()) {
            focus @ Action::Focus { .. } => {
                s.execute(focus).unwrap();
                continue;
            }
            Action::Settle {} => {
                let Reply::Regions {
                    ready,
                    resident,
                    evicted,
                    ..
                } = s.execute(Action::Settle {}).unwrap()
                else {
                    unreachable!()
                };
                assert!(ready);
                // All four pages touched by the crate at the corner
                // must actually disappear and return, not just lose focus.
                let visible = resident.contains(&[4, 4]);
                for key in [[3, 3], [3, 4], [4, 3]] {
                    assert_eq!(resident.contains(&key), visible);
                }
                if !visible {
                    assert!(evicted >= last_eviction + 4);
                }
                last_eviction = evicted;
                views.push((tick, visible));
            }
            Action::CustodyTrace { .. } => {
                same(&mut s, &mut r, cmd).unwrap();
                continue;
            }
            Action::Supply { .. } => {
                same(&mut s, &mut r, cmd).unwrap();
                stops.push(tick);
                let forecast = &json!(s.cache.traffic().unwrap())["lanes"][0]["forecast"];
                assert_eq!(forecast["size"], json!([0.8, 1.8, 0.8]));
                assert_eq!(forecast["tick"], CREDIT);
                // The live channel crosses x=96 elsewhere in the same bake.
                for x in [95.9, 96.1] {
                    let (_, water) = sample(&mut s, &r.world, [x, 35.]);
                    assert!(water.depth > 0. && water.discharge_lps > 0.);
                }
            }
            Action::Step { ticks } => {
                tick += u64::from(ticks);
                same(&mut s, &mut r, cmd).unwrap();
                stops.push(tick);
                if tick == CREDIT {
                    assert!(!s.cache.window.residents.contains_key(&[3, 4]));
                }
            }
            _ => panic!("unexpected command: {line}"),
        }
        if views.is_empty() {
            assert!(s.cache.focus.is_none());
            assert!(s.cache.window.residents.is_empty());
        }
        checkpoint(&mut s, &mut r, &plan, tick);
    }
    assert_eq!(
        stops,
        [
            0, 77, 78, 89, 90, 91, 257, 258, 269, 270, 271, 450, 451, 539, 540, 541
        ]
    );
    assert_eq!(
        views,
        [
            (270, true),
            (270, false),
            (270, true),
            (539, false),
            (540, true)
        ]
    );
}
