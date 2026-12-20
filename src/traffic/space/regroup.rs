use super::*;
use crate::{Command, Session, traffic::Traffic};
use serde_json::json;

fn disjoint() -> Traffic {
    let mut sites = json!({});
    let mut roads = json!({});
    let mut flows = Vec::new();
    for i in 0..256 {
        // Odd multiplier permutes all 256 streets. Input isn't sweep order.
        let z = ((i * 73) % 256 - 128) * 8;
        let (a, b) = (format!("a{i}"), format!("b{i}"));
        sites[&a] = json!({"center":[-12,z],"size":[5,5],"door":"east","door_angle":90});
        sites[&b] = json!({"center":[12,z],"size":[5,5],"door":"west","door_angle":90});
        roads[format!("r{i}")] = json!([[-8, z], [8, z]]);
        flows.push(json!({"from":a,"to":b,"count":1,"interval_ticks":24}));
    }
    let mut s = Session::default();
    s.execute(Command::Map {
        plan: serde_json::from_value(json!({"sites":sites,"roads":roads})).unwrap(),
    })
    .unwrap();
    s.execute(serde_json::from_value(json!({"op":"traffic","flows":flows})).unwrap())
        .unwrap();
    s.traffic().unwrap().clone()
}

// Pre-sweep implementation, including its original label and output order.
impl Districts {
    fn reference(&mut self, lanes: &[Lane]) {
        debug_assert_eq!(self.ids.len(), lanes.len());
        let mut labels: arrayvec::ArrayVec<_, { crate::traffic::MAX_FLOWS }> =
            (0..lanes.len()).collect();
        for (i, a) in lanes.iter().enumerate() {
            for (j, b) in lanes[..i].iter().enumerate() {
                if labels[i] != labels[j]
                    && a.corridors().any(|x| b.corridors().any(|y| x.overlaps(y)))
                {
                    let lo = labels[i].min(labels[j]);
                    let hi = labels[i].max(labels[j]);
                    for id in &mut labels[..=i] {
                        if *id == hi {
                            *id = lo;
                        }
                    }
                }
            }
        }
        // Same order as grouping by minimum lane ID, then by input order.
        self.ids.sort_unstable_by_key(|&i| (labels[i], i));
        self.parts.clear();
        for ids in self.ids.chunk_by(|&a, &b| labels[a] == labels[b]) {
            self.parts.push(Part {
                lanes: ids.len(),
                people: ids.iter().map(|&i| usize::from(lanes[i].flow.count)).sum(),
            });
        }
    }
}

pub(in crate::traffic) fn compare(t: &Traffic) {
    let mut expected = Districts::single(t.lanes.len(), t.agents.len());
    expected.reference(&t.lanes);
    let mut actual = t.districts.clone();
    // A previous grouping need not have left the IDs in input order.
    actual.ids.reverse();
    actual.partition(&t.lanes);
    assert_eq!(actual.parts, expected.parts, "district sizes at {}", t.tick);
    assert_eq!(actual.ids, expected.ids, "lane order at {}", t.tick);
}

#[test]
fn regroup_matches_reference_on_avenues_and_deliveries() {
    for scene in [
        include_str!("../../../scenes/avenues.jsonl"),
        include_str!("../../../tests/dispatch/working-street.jsonl"),
    ] {
        let mut s = Session::default();
        for line in scene.lines() {
            s.execute(serde_json::from_str(line).unwrap()).unwrap();
            if let Some(t) = s.traffic() {
                compare(t);
            }
        }
        assert!(s.traffic().is_some());
    }
}

#[test]
fn regroup_disjoint_lanes_has_bounded_work_and_no_tick_allocations() {
    use crate::traffic::allocations::ALLOCATIONS;

    let mut t = disjoint();
    assert_eq!(t.districts.len(), 256);
    assert_eq!(t.census().worker_limit, 1);
    compare(&t);
    REGROUP_CHECKS.set(0);
    ALLOCATIONS.set(0);
    t.districts.partition(&t.lanes);
    assert_eq!(ALLOCATIONS.get(), 0, "regroup");
    let checks = REGROUP_CHECKS.get();
    // Includes endpoint comparisons in the unstable sort. Leave room for
    // different sort implementations, but not 256 × 255 / 2 corridor tests.
    assert!((255..=8192).contains(&checks), "{checks} regroup checks");
    for tick in 1..=2 {
        ALLOCATIONS.set(0);
        t.advance(1).unwrap();
        assert_eq!(ALLOCATIONS.get(), 0, "tick {tick}");
        assert_eq!(t.tick, tick);
    }

    // Only the extra legs bridge these three otherwise disjoint lanes.
    t.lanes[1].reverse = Some(t.lanes[0].leg.clone());
    t.lanes[2].detour = Some(Box::new(crate::traffic::control::Detour {
        avoid: "shortcut".into(),
        original: t.lanes[1].leg.clone(),
    }));
    t.districts.partition(&t.lanes);
    assert_eq!(t.districts.len(), 254);
    compare(&t);

    // Pin inclusive contact independently of the sweep: move one wall
    // of a single segment to meet the next lane exactly on the Z axis.
    // Lanes 10 and 3 occupy rows 218 and 219 in the permutation.
    let rim = t.lanes[3].leg.corridor.bounds.0.z;
    let c = &mut std::sync::Arc::make_mut(&mut t.lanes[10].leg).corridor;
    c.bounds.1.z = rim;
    c.segments[0].1.z = rim;
    t.districts.partition(&t.lanes);
    assert_eq!(t.districts.len(), 253);
    compare(&t);
}

#[test]
#[ignore = "provisional timings; only the comparison count gates regressions"]
fn measure_regroup() {
    let mut t = disjoint();
    for n in [3, 8, 64, 256] {
        let lanes = &t.lanes[..n];
        t.districts = Districts::single(n, n);
        for (label, group) in [
            ("old", Districts::reference as fn(&mut Districts, &[Lane])),
            ("new", Districts::partition),
        ] {
            REGROUP_CHECKS.set(0);
            group(&mut t.districts, lanes);
            let work = REGROUP_CHECKS.get();
            assert_eq!(t.districts.len(), n);
            let runs = if n < 16 { 20000 } else { 100 };
            let mut times = [0; 7];
            for time in &mut times {
                let start = std::time::Instant::now();
                for _ in 0..runs {
                    group(&mut t.districts, std::hint::black_box(lanes));
                    std::hint::black_box(&t.districts);
                }
                *time = start.elapsed().as_nanos() / runs;
            }
            times.sort_unstable();
            eprintln!(
                "{label} {n} lanes: {work} checks, {} ns per regroup (provisional)",
                times[3]
            );
        }
    }
}
