use super::*;
use crate::{Command, Session, traffic::Traffic};
use serde_json::json;

fn disjoint() -> Traffic {
    streets(256, 0, false)
}

// Lay 256 flows across the streets in round-robin order. At 128 streets
// the second pass shares each route with a lane half a roster away.
fn streets(rows: i32, stagger: i32, along_z: bool) -> Traffic {
    let mut sites = json!({});
    let mut roads = json!({});
    let mut flows = Vec::new();
    let half = if stagger == 0 { 12 } else { 1200 };
    let (out, back) = if along_z {
        ("south", "north")
    } else {
        ("east", "west")
    };
    for i in 0..rows {
        // Odd multiplier permutes the power-of-two row count.
        let across = ((i * 73) % rows - rows / 2) * 8;
        let point = |distance| {
            let along = (i - rows / 2) * stagger + distance;
            if along_z {
                [across, along]
            } else {
                [along, across]
            }
        };
        sites[format!("a{i}")] =
            json!({"center":point(-half),"size":[5,5],"door":out,"door_angle":90});
        sites[format!("b{i}")] =
            json!({"center":point(half),"size":[5,5],"door":back,"door_angle":90});
        roads[format!("r{i}")] = json!([point(4 - half), point(half - 4)]);
    }
    for lane in 0..256 {
        let i = lane % rows;
        flows.push(json!({
            "from": format!("a{i}"), "to": format!("b{i}"),
            "count": 1 + lane / rows, "interval_ticks": 24
        }));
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

fn cost(districts: &mut Districts, lanes: &[Lane]) -> usize {
    use crate::traffic::allocations::ALLOCATIONS;
    REGROUP_CHECKS.set(0);
    ALLOCATIONS.set(0);
    districts.partition(lanes);
    assert_eq!(ALLOCATIONS.get(), 0, "regroup");
    REGROUP_CHECKS.get()
}

#[test]
fn regroup_staggered_streets_uses_the_separating_axis() {
    // 255 × 9 m along the road exceeds 255 × 8 m between rows, yet
    // every 2392 m road crosses the same longitudinal origin.
    // Also cover an unstaggered layout separated only along X.
    for (stagger, along_z) in [(9, false), (9, true), (0, true)] {
        let mut t = streets(256, stagger, along_z);
        let checks = cost(&mut t.districts, &t.lanes);
        eprintln!("256 streets, stagger={stagger}, along_z={along_z}: {checks} checks");
        assert_eq!(t.districts.len(), 256);
        compare(&t);
        assert!(
            (255..=8192).contains(&checks),
            "stagger={stagger}, along_z={along_z}: {checks} checks"
        );
    }
}

#[test]
fn regroup_shared_streets_preserves_priority_and_population() {
    let mut t = streets(128, 9, true);
    t.districts.ids.reverse();
    let checks = cost(&mut t.districts, &t.lanes);
    eprintln!("128 shared streets: {checks} checks");
    assert_eq!(t.districts.len(), 128);
    for (i, part) in t.districts.parts.iter().enumerate() {
        // One person in the first lane, two in its partner.
        assert_eq!((part.lanes, part.people), (2, 3));
        assert_eq!(t.districts.ids[2 * i..2 * i + 2], [i, i + 128]);
    }
    compare(&t);
    assert!((255..=8192).contains(&checks), "{checks} checks");
}

#[test]
fn regroup_disjoint_lanes_has_bounded_work_and_no_tick_allocations() {
    use crate::traffic::allocations::ALLOCATIONS;

    let mut t = disjoint();
    assert_eq!(t.districts.len(), 256);
    assert_eq!(t.census().worker_limit, 1);
    compare(&t);
    for n in 1..=4 {
        // Each unordered pair has one corridor per lane. No sweep or sort.
        // Start at lane 1: the fourth row wraps, so an accidental sweep
        // can't match six checks by sorting an already ordered slice.
        let mut small = Districts::single(n, n);
        assert_eq!(cost(&mut small, &t.lanes[1..=n]), n * (n - 1) / 2);
        assert_eq!(small.len(), n);
    }
    let checks = cost(&mut t.districts, &t.lanes);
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
