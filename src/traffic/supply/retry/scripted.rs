use super::*;
use crate::dispatch::Draft;

/// A module whose load handler has this body.
fn load(body: &str) -> Dispatcher {
    Draft::fixture(&format!(
        "return {{ version = 1, load = function(job) {body} end }}"
    ))
}

fn attempts(session: &Session) -> usize {
    let Dispatcher::Luau(draft) = &session.dispatcher else {
        panic!("lost scripted dispatcher")
    };
    draft.attempts
}

/// Crew one's call fails, whatever the reason.
fn exercise(body: &str) {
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
            session.dispatcher = load(body);
            session.world.environment = serde_json::from_value(json!({
                "minute": 599, "progression": {"rate": 3600}
            }))
            .unwrap();
        }
        trial(&mut s).pool = workers;
        control.execute(Command::Step { ticks: 1 }).unwrap();
        // Tick one commits. At tick two production finishes and crew zero
        // tentatively claims one plank before crew one's call fails.
        let refused = |s: &mut Session, step| {
            let why = s.execute(step).unwrap_err();
            assert!(why.starts_with("crew 1: "), "{body}: {why}");
        };
        let mut step = || refused(&mut s, Command::Step { ticks: 4 });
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
                refused(&mut s, Command::StepCensus { ticks: 1 });
            }
        }
    }
}

#[test]
fn scripted_invalid_results_preserve_the_prefix() {
    for value in [
        "'1'",
        "1, nil",
        "0 / 0",
        "1 / 0",
        "0.5",
        "-1",
        "4294967296",
        "2", // more than there is
        "0", // with no other job left
    ] {
        exercise(&format!(
            "if job.crew == 1 then return {value} end return 1"
        ));
    }
}

#[test]
fn scripted_errors_and_budget_preserve_the_prefix() {
    exercise("if job.crew == 1 then return job.nothing.at_all end return 1");
    exercise("while job.crew == 1 do end return 1");
}
