use super::*;
use crate::{dispatch::Draft, traffic::allocations::ALLOCATIONS};

fn attempts(session: &Session) -> usize {
    let Dispatcher::Luau(draft) = &session.dispatcher else {
        panic!("lost scripted dispatcher")
    };
    draft.attempts
}

fn exercise(body: &str, expected: &str) {
    static FOUR: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    let pool = FOUR.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap()
    });
    for workers in [None, Some(pool)] {
        let mut control = fixture(2046);
        let mut s = fixture(2046);
        for session in [&mut control, &mut s] {
            session.dispatcher = Draft::fixture(body);
            session.world.environment = serde_json::from_value(json!({
                "minute": 599, "progression": {"rate": 3600}
            }))
            .unwrap();
        }
        trial(&mut s).pool = workers;
        control.execute(Command::Step { ticks: 1 }).unwrap();
        // Tick one commits. At tick two production finishes and crew zero
        // tentatively claims one plank before crew one's call fails.
        let mut step = || assert_eq!(s.execute(Command::Step { ticks: 4 }).unwrap_err(), expected);
        if workers.is_some() {
            // The rendezvous probes belong to the pool, not to the test thread.
            static ARMED: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _guard = ARMED.lock().unwrap();
            crate::traffic::space::assert_split(workers, 2, step);
        } else {
            step();
        }
        for count in [2, 4] {
            assert_eq!(attempts(&s), count);
            assert_eq!(s.world.environment.minute(), 600);
            assert_eq!(trial(&mut s).tick, 1);
            trial(&mut control).assert_same_state(trial(&mut s));
            same(&mut control, &mut s); // stock, custody trace and fingerprint
            if count == 2 {
                assert_eq!(
                    s.execute(Command::StepCensus { ticks: 1 }).unwrap_err(),
                    expected
                );
            }
        }
    }
}

#[test]
fn scripted_invalid_results_preserve_the_prefix() {
    for (value, reason) in [
        ("'1'", "expected one number"),
        ("1, nil", "expected one number"),
        ("0 / 0", "expected a u32 load"),
        ("1 / 0", "expected a u32 load"),
        ("0.5", "expected a u32 load"),
        ("-1", "expected a u32 load"),
        ("4294967296", "expected a u32 load"),
        ("2", "load exceeds stock, demand or crew capacity"),
        ("0", "cannot skip the last eligible request"),
    ] {
        exercise(
            &format!("if crew == 1 then return {value} end return 1"),
            &format!("crew 1: {reason}"),
        );
    }
}

#[test]
fn scripted_vm_error_preserves_the_prefix() {
    exercise(
        "if crew == 1 then return os.clock() end return 1",
        "crew 1: VM call",
    );
}

#[test]
fn scripted_budget_preserves_the_prefix() {
    let guards = (10..60)
        .map(|n| format!("if delivered == {n} then return 1 end\n"))
        .collect::<String>();
    exercise(
        &format!("if crew == 0 then return 1 end\n{guards}return 1"),
        "crew 1: step budget",
    );
}

#[test]
fn scripted_due_and_wake_calls_do_not_allocate() {
    let reference = include_str!("../../../../tests/dispatch/working-street.luau")
        .strip_prefix("--!strict\n")
        .unwrap();
    for early in [false, true] {
        let mut s = fixture(1);
        s.dispatcher = Draft::fixture(reference);
        if early {
            s.execute(Command::Restock {
                stock: Stock {
                    site: "west".into(),
                    good: "plank".into(),
                    units: 2,
                },
            })
            .unwrap();
        }
        let before = ALLOCATIONS.get();
        s.execute(Command::Step {
            ticks: if early { 1 } else { 2 },
        })
        .unwrap();
        assert_eq!(ALLOCATIONS.get(), before);
        assert_eq!(attempts(&s), 2);
    }
}

#[test]
fn scripted_call_limit_counts_skips_across_crews_not_per_crew() {
    // At most 32 * 32 decisions fit. Each crew skips 31 eligible requests.
    for n in [32, 33] {
        let mut s = fixture(1);
        let mut plan: SupplyPlan = serde_json::from_value(json!({
            "crews": [{"home":"west","count":1}],
            "stock": [],
            "requests": [{"from":"west","to":"east","good":"ore","units":40}]
        }))
        .unwrap();
        plan.crews.resize(n, plan.crews[0].clone());
        plan.requests.resize(32, plan.requests[0].clone());
        s.dispatcher = Draft::fixture("if last_eligible then return 1 end return 0");
        s.execute(Command::Supply { plan }).unwrap();
        s.execute(Command::Restock {
            stock: Stock {
                site: "west".into(),
                good: "ore".into(),
                units: 40,
            },
        })
        .unwrap();
        let before = trial(&mut s).clone();
        let fp = |s: &mut Session| {
            serde_json::to_value(s.execute(Command::Fingerprint {}).unwrap()).unwrap()
        };
        let fingerprint = fp(&mut s);
        let allocations = ALLOCATIONS.get();
        let result = s.execute(Command::Step { ticks: 1 });
        if n == 32 {
            result.unwrap();
            // Inline: 992 skips and 32 loads on the caller's thread.
            assert_eq!(ALLOCATIONS.get(), allocations);
            assert_eq!(trial(&mut s).tick, 1);
            assert_eq!(
                trial(&mut s).supply.as_ref().unwrap().requests[31].unclaimed,
                8
            );
        } else {
            assert_eq!(result.unwrap_err(), "crew 32: dispatch call budget");
            before.assert_same_state(trial(&mut s));
            assert_eq!(fp(&mut s), fingerprint);
        }
        assert_eq!(attempts(&s), 1024);
    }
}
