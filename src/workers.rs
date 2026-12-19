//! One bounded pool per process. Engine sessions share no mutable world state.
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::sync::OnceLock;

pub(crate) fn pool() -> Result<Option<&'static ThreadPool>, String> {
    static WORKERS: OnceLock<Result<Option<ThreadPool>, String>> = OnceLock::new();
    let result = WORKERS.get_or_init(|| {
        let n = match std::env::var("STRATEGY_WORKERS") {
            Ok(raw) => raw
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=64).contains(n))
                .ok_or("STRATEGY_WORKERS must be 1..64")?,
            Err(std::env::VarError::NotPresent) => std::thread::available_parallelism()
                .map_err(|e| format!("worker availability: {e}"))?
                .get()
                .min(4),
            Err(e) => return Err(format!("STRATEGY_WORKERS: {e}")),
        };
        if n == 1 {
            return Ok(None);
        }
        ThreadPoolBuilder::new()
            .num_threads(n)
            .thread_name(|i| format!("settlement-{i}"))
            .build()
            .map(Some)
            .map_err(|e| format!("engine worker pool: {e}"))
    });
    result.as_ref().map(Option::as_ref).map_err(Clone::clone)
}
