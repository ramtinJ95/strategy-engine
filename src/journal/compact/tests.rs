use super::*;
use crate::{
    Session,
    traffic::{Flow, Order, allocations::ALLOCATIONS},
};

#[test]
fn compact_journal_budget_covers_the_widest_json_fields() {
    // All nine cursor integers are 20 digits. The envelope contains two
    // nine-section checks and three more 64-byte digests (build, plan, head).
    // Count commas with each u32/u128, except the last item in each array.
    const CURSOR: usize = 38 + 3 * 20;
    const CHECK: usize = 153 + CURSOR + 10 * 64;
    const ENVELOPE: usize = 151 + 3 * 64 + 2 * CHECK + CURSOR;
    const MAX: usize = ENVELOPE + MAX_BYTES + MAX_FLOWS * 11 + MAX_BINS * 40 - 2;
    const { assert!(MAX < 2 << 20) };
    let digest = "f".repeat(64);
    let cursor = Cursor {
        epoch: u64::MAX,
        tick: u64::MAX,
        last_applied_seq: usize::MAX,
    };
    let check = Check {
        cursor,
        sections: [
            "plan",
            "initializer",
            "clock",
            "residents",
            "lanes",
            "supply",
            "production",
            "work",
            "custody",
        ]
        .map(|s| (s.to_owned(), digest.clone()))
        .into(),
        combined: digest.clone(),
    };
    let mut initializer = Command::Traffic {
        flows: vec![Flow {
            from: "store".into(),
            to: "mill".into(),
            count: 3000,
            interval_ticks: 1,
            trips: 1,
            cargo: None,
            orders: vec![
                Order {
                    job: "a".into(),
                    prepare_ticks: 0,
                    unit_ticks: 1,
                    units: 1,
                };
                3000
            ],
        }],
    };
    let mut left = MAX_BYTES - size(&initializer);
    let Command::Traffic { flows } = &mut initializer else {
        unreachable!()
    };
    for order in &mut flows[0].orders {
        let n = left.min(crate::MAX_ID_LEN - 1);
        order.job.push_str(&"x".repeat(n));
        left -= n;
    }
    assert_eq!(size(&initializer), MAX_BYTES);
    let journal = Compact {
        format: COMPACT,
        fingerprint_version: VERSION,
        build: digest.clone(),
        plan: digest.clone(),
        initializer,
        initial: check.clone(),
        base: check,
        target: cursor,
        folds: Folds {
            reordered: vec![u32::MAX; MAX_FLOWS],
            restocked: vec![u128::MAX; MAX_BINS],
        },
        head: digest,
    };
    let bytes = serde_json::to_vec(&journal).unwrap();
    #[cfg(target_pointer_width = "64")]
    assert_eq!(bytes.len(), MAX);
    assert!(bytes.len() <= MAX);
    SlotTrace::decode(&bytes).unwrap();
}

#[test]
fn compact_journal_rejects_oversized_fields_before_typed_decode() {
    for (field, n) in [
        ("orders", crate::traffic::MAX_AGENTS),
        ("flows", MAX_FLOWS),
        ("inputs", 8),
        ("production", MAX_FLOWS),
        ("crews", MAX_FLOWS),
        ("requests", MAX_FLOWS),
        ("stock", MAX_BINS),
        ("reordered", MAX_FLOWS),
        ("restocked", MAX_BINS),
    ] {
        let attack = format!(r#"{{"format":2,"{field}":[{}false]}}"#, "0,".repeat(n));
        let error = SlotTrace::decode(attack.as_bytes()).err().unwrap();
        assert!(
            error.contains(&format!("slot journal {field} exceeds {n} entries")),
            "{field}: {error}"
        );
    }
    let attack = format!(r#"{{"format":2,"head":"{}"}}"#, "x".repeat(1 << 20));
    assert_eq!(
        SlotTrace::decode(attack.as_bytes()).err().unwrap(),
        "invalid slot journal string"
    );
    assert_eq!(
        SlotTrace::decode(br#"{"format":2,"head":"\u0061"}"#)
            .err()
            .unwrap(),
        "invalid slot journal string"
    );
    let folds = Folds {
        reordered: vec![],
        restocked: vec![u128::MAX],
    };
    assert!(folds.validate(usize::MAX).is_err());
}

#[test]
fn slot_guard_stops_at_the_third_wind_component_without_buffering_the_array() {
    use crate::test_alloc::REQUESTED;

    // The string scan covers the input, but the array visitor must stop
    // at the same byte and allocate only the same diagnostic either way.
    let reject = |n: usize| {
        let input = format!(r#"{{"wind_cm_s":[{}0]}}"#, "0,".repeat(n - 1));
        ALLOCATIONS.set(0);
        REQUESTED.set(0);
        let error = guard::check(input.as_bytes()).unwrap_err();
        let cost = (ALLOCATIONS.get(), REQUESTED.get());
        assert_eq!(
            error,
            "slot journal wind_cm_s exceeds 2 entries at line 1 column 20"
        );
        cost
    };
    // Keep a comma after item three in both cases: Serde's error cleanup
    // allocates less when it sees the closing bracket there instead.
    let cost = reject(100_000);
    assert_eq!(cost, reject(4));
    assert!(cost.1 <= 512, "{cost:?}");
    assert!(guard::check(br#"{"orders":[-1]}"#).is_err());
    assert!(guard::check(br#"{"wind_cm_s":[0,0.5]}"#).is_err());
    // The typed weather reader, not the guard, enforces the wind range.
    guard::check(br#"{"wind_cm_s":[0,801]}"#).unwrap();
}

#[test]
fn crossing_the_last_journal_stop_does_not_allocate_or_capture_a_checkpoint() {
    let mut s = Session::default();
    let mut scene = include_str!("../../../scenes/production.jsonl").lines();
    s.execute(serde_json::from_str(scene.next().unwrap()).unwrap())
        .unwrap();
    s.record("a".repeat(64), Some(Section::plan(&s.world).finish()));
    s.execute(serde_json::from_str(scene.next().unwrap()).unwrap())
        .unwrap();
    for _ in 0..MAX_STOPS {
        s.execute(Command::Step { ticks: 1 }).unwrap();
    }
    assert_eq!(s.export_journal().unwrap().target.tick, MAX_STOPS as u64);
    ALLOCATIONS.set(0);
    for _ in 0..512 {
        s.execute(Command::Step { ticks: 1 }).unwrap();
    }
    assert_eq!(ALLOCATIONS.get(), 0);
    assert_eq!(s.traffic().unwrap().tick, 768);
    assert!(s.export_journal().is_err());
}
