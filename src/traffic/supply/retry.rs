#[cfg(feature = "luau-dispatch")]
mod scripted;
use super::*;
use crate::{Command, Reply, Session, Trial};
use serde_json::json;

fn trial(s: &mut Session) -> &mut Traffic {
    let Some(Trial::Traffic(t)) = &mut s.trial else {
        unreachable!()
    };
    t
}

fn fixture(north: u16) -> Session {
    let mut s = Session::default();
    let map = include_str!("../../../scenes/ridge.jsonl")
        .lines()
        .next()
        .unwrap();
    s.execute(serde_json::from_str(map).unwrap()).unwrap();
    // Two crews can claim planks from the same batch. In the other district
    // resident 2 already has ore, so rollback has a nonempty ring to preserve.
    s.execute(serde_json::from_value(json!({"op":"supply","plan":{
        "crews":[{"home":"west","count":1},{"home":"west","count":1},{"home":"north","count":north}],
        "stock":[{"site":"west","good":"log","units":2},{"site":"north","good":"ore","units":1}],
        "requests":[{"from":"west","to":"east","good":"plank","units":3},
                    {"from":"north","to":"south","good":"ore","units":1}],
        "production":[{"site":"west","inputs":[{"good":"log","units":1}],
                       "output":{"good":"plank","units":3},"batches":2,"ticks":2}]
    }})).unwrap()).unwrap();
    trial(&mut s).pool = None;
    s
}

fn same(control: &mut Session, replay: &mut Session) {
    let board = |s: &Session| s.traffic().unwrap().supply.as_ref().unwrap().stock.clone();
    assert_eq!(board(control), board(replay));
    let trace = |s: &mut Session| {
        serde_json::to_value(
            s.execute(Command::CustodyTrace {
                since: Some(0),
                limit: Some(256),
            })
            .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(trace(control), trace(replay));
    let fingerprint = |s: &mut Session| {
        let Reply::Fingerprint(fp) = s.execute(Command::Fingerprint {}).unwrap() else {
            unreachable!()
        };
        fp
    };
    assert_eq!(fingerprint(control), fingerprint(replay));
}

fn refused(s: &mut Session, command: Command, tick: u64) {
    let err = s.execute(command).unwrap_err();
    assert_eq!(err, "crew 1: rule refused");
    let t = s.traffic().unwrap();
    let board = t.supply.as_ref().unwrap();
    assert_eq!(t.tick, tick);
    assert_eq!((board.pending_output, board.next_due), (6, Some(2)));
    assert_eq!(board.production[0].finished, 0);
    // oldest, truncated, active, history. Only the tick-zero ore ticket.
    assert_eq!(
        t.custody.as_ref().unwrap().trace_bytes(),
        br#"[0,false,[[0,2,1,0,1,1]],[[0,2,1,0,1,0],[0,2,1,0,1,1]]]"#
    );
}

fn compare_after_retry(control: &mut Session, replay: &mut Session, early_stock: u32) {
    trial(replay).supply.as_mut().unwrap().refuse_crew = None;
    for tick in (trial(control).tick + 1)..=6 {
        for s in [&mut *control, &mut *replay] {
            s.execute(Command::Step { ticks: 1 }).unwrap();
        }
        let t = replay.traffic().unwrap();
        assert_eq!(t.tick, tick);
        let b = t.supply.as_ref().unwrap();
        let station = &b.production[0];
        let expected = match tick {
            1 => (0, 6, Some(2), 0),
            2 | 3 => (1, 3, Some(4), 1 + early_stock),
            _ => (2, 0, None, 4 + early_stock),
        };
        // Two claims, three planks per batch; no second completion at 3 or 5.
        assert_eq!(
            (
                station.finished,
                b.pending_output,
                station.due(),
                b.stock[0].units
            ),
            expected
        );
        same(control, replay);
    }
}

fn first_step(workers: Option<&rayon::ThreadPool>, step: impl FnOnce()) {
    if workers.is_some() {
        crate::traffic::space::assert_split(workers, 2, step);
    } else {
        // The avenues test checks for one-worker pool escapes in its own process.
        step();
    }
}

#[test]
fn refused_due_tick_retries_once_on_one_and_four_workers() {
    // Exercise the real two-district split even on a single-core test host.
    static FOUR: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    let pool = FOUR.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap()
    });
    for workers in [None, Some(pool)] {
        let mut control = fixture(2046);
        let mut replay = fixture(2046);
        trial(&mut replay).pool = workers;
        control.execute(Command::Step { ticks: 1 }).unwrap();
        first_step(workers, || {
            replay.execute(Command::Step { ticks: 1 }).unwrap();
        });
        trial(&mut replay).supply.as_mut().unwrap().refuse_crew = Some(1);
        refused(&mut replay, Command::Step { ticks: 1 }, 1);
        same(&mut control, &mut replay);
        compare_after_retry(&mut control, &mut replay, 0);
    }
}

#[test]
fn progression_counts_the_accepted_prefix_and_due_retry_once() {
    static FOUR: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    let pool = FOUR.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap()
    });
    for workers in [None, Some(pool)] {
        for (rate, first, second) in [(3600, 0, 0), (3601, 1, 2)] {
            let mut control = fixture(2046);
            let mut s = fixture(2046);
            trial(&mut s).pool = workers;
            // One minute per tick, with and without a fractional carry.
            // The serial control accepts both ticks without a refusal.
            let clock = |minute, remainder| {
                json!({
                    "minute": minute, "progression": {"rate": rate, "remainder": remainder}
                })
            };
            s.world.environment = serde_json::from_value(clock(599, 0)).unwrap();
            control.world.environment = s.world.environment;
            control.execute(Command::Step { ticks: 1 }).unwrap();
            trial(&mut s).supply.as_mut().unwrap().refuse_crew = Some(1);
            first_step(workers, || refused(&mut s, Command::Step { ticks: 4 }, 1));
            assert_eq!(json!(s.world.environment), clock(600, first));
            same(&mut control, &mut s);
            refused(&mut s, Command::StepCensus { ticks: 1 }, 1);
            assert_eq!(json!(s.world.environment), clock(600, first));
            same(&mut control, &mut s);
            trial(&mut s).supply.as_mut().unwrap().refuse_crew = None;
            control.execute(Command::Step { ticks: 1 }).unwrap();
            s.execute(Command::StepCensus { ticks: 1 }).unwrap();
            assert_eq!(s.traffic().unwrap().tick, 2);
            assert_eq!(json!(s.world.environment), clock(601, second));
            same(&mut control, &mut s);
        }
    }
}

#[test]
fn refused_due_tick_twice_preserves_accepted_prefix() {
    let (mut control, mut replay) = (fixture(1), fixture(1));
    control.execute(Command::Step { ticks: 1 }).unwrap();
    trial(&mut replay).supply.as_mut().unwrap().refuse_crew = Some(1);
    refused(&mut replay, Command::Step { ticks: 4 }, 1);
    same(&mut control, &mut replay);
    refused(&mut replay, Command::StepCensus { ticks: 1 }, 1);
    same(&mut control, &mut replay);
    compare_after_retry(&mut control, &mut replay, 0);
}

#[test]
fn refused_tick_before_due_keeps_wake_and_deadline() {
    let (mut control, mut replay) = (fixture(1), fixture(1));
    // Wake both crews one tick early, without touching the running batch.
    for s in [&mut control, &mut replay] {
        s.execute(Command::Restock {
            stock: Stock {
                site: "west".into(),
                good: "plank".into(),
                units: 2,
            },
        })
        .unwrap();
    }
    trial(&mut replay).supply.as_mut().unwrap().refuse_crew = Some(1);
    refused(&mut replay, Command::StepCensus { ticks: 1 }, 0);
    same(&mut control, &mut replay);
    compare_after_retry(&mut control, &mut replay, 2);
}
