use super::*;
use crate::traffic::allocations::ALLOCATIONS;
use crate::viewer::{Recorder, drive::Reply};
use serde_json::json;

#[test]
fn profile_read_omits_gpu_only_when_disabled() {
    let recording = Recorder::default();
    let read = |probes: &Probes| json!(Reply::profile_read(&recording, probes, 0));
    assert_eq!(
        read(&Probes::Disabled),
        json!({"result":"profile_read","overrun":0,"samples":[]})
    );
    assert_eq!(
        read(&Probes::Unsupported)["gpu"],
        json!({"status":"unsupported"})
    );

    // Construct real handles without opening a hardware adapter.
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor {
        required_features: FEATURE,
        ..Default::default()
    });
    let enabled = Probes::Enabled(Box::new(Sampler {
        period: 1.,
        buffers: std::array::from_fn(|_| Buffers::new(&device)),
        ring: Ring::default(),
    }));
    let page = read(&enabled);
    assert_eq!(page["gpu"]["status"], "enabled");
    assert_eq!(page["gpu"], json!(enabled));
}

#[test]
fn probes_require_explicit_opt_in() {
    use std::env::VarError;
    assert_eq!(parse_flag(Err(VarError::NotPresent)), Ok(false));
    assert_eq!(parse_flag(Ok("0".into())), Ok(false));
    assert_eq!(parse_flag(Ok("1".into())), Ok(true));
    for bad in ["", "2", "true"] {
        assert!(parse_flag(Ok(bad.into())).is_err());
    }
    assert!(parse_flag(Err(VarError::NotUnicode(Default::default()))).is_err());
}

#[test]
fn only_nonzero_increasing_pairs_are_valid() {
    for pair in [[0u64, 0], [0, 5], [5, 5], [6, 5], [5, 6]] {
        assert_eq!(
            ui_ns(bytemuck::bytes_of(&pair), 2.5),
            (pair == [5, 6]).then_some(2.5),
            "{pair:?}"
        );
    }
    let large = [u64::MAX - 3, u64::MAX];
    assert_eq!(ui_ns(bytemuck::bytes_of(&large), 2.5), Some(7.5));
    for period in [0., -1., f64::INFINITY, f64::NAN] {
        assert_eq!(ui_ns(bytemuck::bytes_of(&large), period), None);
    }
}

#[test]
#[ignore = "exercise a real idle read buffer; requires timestamp queries"]
fn failed_range_retires_without_unmapping() {
    let renderer = Renderer::offscreen(FEATURE).unwrap();
    if !renderer.device.features().contains(FEATURE) {
        eprintln!("no timestamp queries on this adapter");
        return;
    }
    let buffers = Buffers::new(&renderer.device);
    // Model a successful callback followed by an unreadable range. Calling
    // unmap on an idle buffer would trigger wgpu's uncaptured error handler.
    let mut ring = Ring::default();
    let (_, signal) = (0..8).find_map(|_| no_progress(&mut ring)).unwrap();
    signal.mapped(true);
    ring.paint(
        None,
        |_, _| unreachable!(),
        nonblocking,
        |_, _| unreachable!(),
        |_| buffers.read_ns(1.),
    );
    assert_eq!((ring.pending, ring.map_errors), (0, 1));
    assert_eq!(ring.slots[0].0.load(Acquire), RETIRED);
}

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
        None,
        |_, _| unreachable!(),
        nonblocking,
        |_, _| panic!("early resolve"),
        |_| panic!("early read"),
    )
    .1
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
            None,
            |_, _| unreachable!(),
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
        None,
        |_, _| unreachable!(),
        nonblocking,
        |_, _| unreachable!(),
        |i| {
            assert_eq!(i, 0); // Never read a failed map.
            Ok(Some(12.))
        },
    );
    let map_b = resolve(&mut ring, b, 1);
    map_b.mapped(true);
    ring.paint(
        None,
        |_, _| unreachable!(),
        |mode| !nonblocking(mode),
        |_, _| unreachable!(),
        |i| {
            assert_eq!(i, 1);
            Ok(None)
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
    assert_eq!(ring.late_dropped, 0); // No recording at submission.
    for next in [0, 1, 3] {
        // Slot 2 retired on failure.
        assert_eq!((0..8).find_map(|_| no_progress(&mut ring)).unwrap().0, next);
    }
    assert_eq!(ALLOCATIONS.get(), before);
}

#[test]
fn one_poll_joins_both_the_oldest_and_a_newer_sample() {
    let mut r = Recorder::default();
    let mut ring = Ring::default();
    r.start(std::time::Instant::now);
    for n in 1..=248 {
        r.begin();
        let both = (n == 248).then(|| [ring.slots[0].clone(), ring.slots[1].clone()]);
        let (state, _) = ring.paint(
            r.active_serial(),
            |id, result| r.join(id, result),
            |mode| {
                if let Some(signals) = both {
                    for signal in signals {
                        signal.mapped(true);
                    }
                }
                nonblocking(mode)
            },
            |_, _| unreachable!(),
            |slot| Ok(Some([12., 35.][slot])),
        );
        if n == 248 {
            // Before finish evicts serial 8, the 240 retained paints are 8..=247.
            let samples = json!(r.read(0));
            assert_eq!(samples[0]["serial"], 8);
            assert_eq!(samples[0]["gpu"], json!({"status":"ready","ui_ns":12.}));
            assert_eq!(samples[8]["serial"], 16);
            assert_eq!(samples[8]["gpu"], json!({"status":"ready","ui_ns":35.}));
            assert_eq!((ring.completed, ring.late_dropped), (2, 0));
        }
        r.finish(None, Some(state));
    }
}

#[test]
fn scripted_profile_joins_only_retained_paints_without_allocating() {
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };

    fn clock() -> Instant {
        thread_local! { static NOW: Cell<Instant> = Cell::new(Instant::now()); }
        NOW.with(|t| t.replace(t.get() + Duration::from_nanos(13)))
    }
    let mut r = Recorder::default();
    let mut ring = Ring::default();
    r.serial = 100; // Neither the slot nor the number of probes is the CPU serial.
    r.start(clock);
    let paint = |r: &mut Recorder, ring: &mut Ring| {
        let before = ALLOCATIONS.get();
        r.begin();
        let ring_paint = ring.paints + 1;
        let (state, _) = ring.paint(
            r.active_serial(),
            |id, result| r.join(id, result),
            nonblocking,
            |_, _| unreachable!(),
            |slot| {
                let pair = match (ring_paint, slot) {
                    (25, 2) => [7_u64, 10],
                    (26, 1) => [20, 28],
                    (33, 1) => [40, 40],
                    (249, 0) | (250, 2) | (251, 3) => [90, 101],
                    _ => panic!("unexpected read"),
                };
                Ok(ui_ns(bytemuck::bytes_of(&pair), 2.5))
            },
        );
        r.finish(None, Some(state));
        assert_eq!(ALLOCATIONS.get(), before);
    };
    for n in 1..=96 {
        // Slots 2 and 1 return in reverse order. Reuse 1, then retire it.
        match n {
            25 => ring.slots[2].clone().mapped(true),
            26 | 33 => ring.slots[1].clone().mapped(true),
            41 => ring.slots[1].clone().mapped(false),
            _ => {}
        }
        paint(&mut r, &mut ring);
        match n {
            24 => {
                let before = json!(r.read(115));
                for i in [0, 8] {
                    assert_eq!(before[i]["gpu"], json!({"status":"pending"}));
                }
            }
            25 => assert!(ring.serials[2].is_none()), // Successful read.
            41 => assert!(ring.serials[1].is_none()), // Failed map.
            _ => {}
        }
    }
    let samples = json!(r.read(0));
    assert_eq!(samples[7]["gpu"], json!({"status":"pending"}));
    assert_eq!(samples[8]["gpu"], json!({"status":"not_sampled"}));
    assert_eq!(
        samples[15],
        json!({
            "serial":116, "ticks":null, "throttle_ns":0, "update_ns":0, "step_ns":0, "prepare_ns":0,
            "scene_ns":0, "ui_ns":13, "gpu":{"status":"ready","ui_ns":20.0},
            "upload_bytes":{"static_scene":0,"dynamic":0,"region_pages":0,"ui":0}
        })
    );
    assert_eq!(samples[23]["gpu"], json!({"status":"ready","ui_ns":7.5}));
    assert_eq!(samples[31]["gpu"], json!({"status":"invalid"}));
    assert_eq!(samples[39]["gpu"], json!({"status":"map_error"}));
    assert_eq!(samples[95]["gpu"], json!({"status":"dropped"}));
    assert_eq!(
        (ring.completed, ring.invalid, ring.map_errors, ring.dropped),
        (2, 1, 1, 1)
    );

    for _ in 97..=248 {
        paint(&mut r, &mut ring);
    }
    assert_eq!(r.overrun, 8);
    assert_eq!(json!(r.read(0))[0]["serial"], 109);
    ring.slots[0].clone().mapped(true); // Serial 108 was evicted; 348 is not its replacement.
    paint(&mut r, &mut ring);
    assert_eq!((ring.completed, ring.late_dropped), (3, 1));
    assert_eq!(json!(r.read(347))[0]["gpu"], json!({"status":"dropped"}));
    r.stop();
    let frozen = json!(r.read(0));
    ring.slots[2].clone().mapped(true);
    paint(&mut r, &mut ring);
    assert_eq!(json!(r.read(0)), frozen);
    r.start(clock);
    ring.slots[3].clone().mapped(true);
    paint(&mut r, &mut ring);
    assert_eq!((ring.completed, ring.late_dropped), (5, 3));
    assert_eq!(json!(r.read(0))[0]["serial"], 351);
    r.begin();
    r.finish(None, Some(GpuSample::Unsupported));
    r.begin();
    r.finish(None, None);
    let last = json!(r.read(351));
    assert_eq!(last[0]["gpu"], json!({"status":"unsupported"}));
    assert!(last[1].get("gpu").is_none());
}
