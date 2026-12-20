use super::*;
use crate::traffic::allocations::ALLOCATIONS;

#[test]
fn basic_timestamps_suffice_and_an_empty_mask_is_unsupported() {
    // Metal here offers pass boundaries, not in-pass timestamp commands.
    assert!(Probes::inactive(true, Features::TIMESTAMP_QUERY).is_none());
    let json = |p| serde_json::to_value(p).unwrap();
    assert_eq!(
        json(Probes::inactive(true, Features::empty())),
        serde_json::json!({"status":"unsupported"})
    );
    assert_eq!(
        json(Probes::inactive(false, Features::all())),
        serde_json::json!({"status":"disabled"})
    );
}

fn nonblocking(mode: wgpu::PollType) -> bool {
    assert!(!mode.is_wait(), "GPU telemetry must never wait");
    true
}

fn no_progress(ring: &mut Ring) -> Option<(usize, Signal)> {
    ring.paint(
        nonblocking,
        |_, _| panic!("early resolve"),
        |_| panic!("early read"),
    )
}

#[test]
fn full_ring_skips_without_waiting_or_resolving() {
    let mut ring = Ring::default();
    for paint in 1..=80 {
        let slot = no_progress(&mut ring).map(|(i, _)| i);
        let expected = (paint % 8 == 0 && paint <= 64).then(|| paint / 8 - 1);
        assert_eq!(slot, expected);
    }
    assert_eq!((ring.submitted, ring.pending, ring.dropped), (8, 8, 2));
}

#[test]
fn writes_and_maps_retire_out_of_order_without_allocating() {
    let mut ring = Ring::default();
    let before = ALLOCATIONS.get();
    let [a, b, c] = std::array::from_fn(|_| (0..8).find_map(|_| no_progress(&mut ring)).unwrap().1);
    let resolve = |ring: &mut Ring, write: Signal, expected| {
        write.written();
        let mut callback = None;
        ring.paint(
            nonblocking,
            |i, done| {
                assert_eq!(i, expected);
                callback = Some(done);
            },
            |_| panic!("read before map"),
        );
        callback.unwrap()
    };
    let map_c = resolve(&mut ring, c, 2);
    let map_a = resolve(&mut ring, a, 0);
    no_progress(&mut ring); // Both maps and the middle write are still pending.
    map_a.mapped(true);
    map_c.mapped(false);
    ring.paint(
        nonblocking,
        |_, _| unreachable!(),
        |i| {
            assert_eq!(i, 0); // Never read a failed map.
            Ok(true)
        },
    );
    let map_b = resolve(&mut ring, b, 1);
    map_b.mapped(true);
    ring.paint(
        |mode| !nonblocking(mode),
        |_, _| unreachable!(),
        |i| {
            assert_eq!(i, 1);
            Ok(false)
        },
    );
    assert_eq!(
        (
            ring.pending,
            ring.completed,
            ring.invalid,
            ring.map_errors,
            ring.poll_errors
        ),
        (0, 1, 1, 1, 1)
    );
    for next in [0, 1, 3] {
        // Slot 2 retired on failure.
        assert_eq!((0..8).find_map(|_| no_progress(&mut ring)).unwrap().0, next);
    }
    assert_eq!(ALLOCATIONS.get(), before);
}
