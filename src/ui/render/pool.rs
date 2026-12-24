//! A few parked threads that share out one frame's rows. They are made on
//! first use and sleep on a condition variable between frames, so they cost
//! no wakeups while nothing asks for them.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

/// More than this and waking the threads costs what they save.
const MAX_THREADS: usize = 8;

#[derive(Clone)]
struct Job {
    /// Borrowed from [`run`]'s caller, which does not return while a worker
    /// that took this job is still running.
    f: &'static (dyn Fn(usize) + Sync),
    parts: usize,
    next: Arc<AtomicUsize>,
    failed: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    job: Option<Job>,
    epoch: u64,
    running: usize,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    work: Condvar,
    done: Condvar,
    /// One frame at a time (tests render from several threads).
    caller: Mutex<()>,
}

struct Pool {
    shared: Arc<Shared>,
    workers: usize,
}

fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| {
        let shared = Arc::new(Shared::default());
        let want = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(MAX_THREADS)
            .saturating_sub(1);
        let workers = (0..want)
            .filter(|_| {
                let shared = shared.clone();
                std::thread::Builder::new()
                    .name("pilo-draw".into())
                    .spawn(move || worker(&shared))
                    .is_ok()
            })
            .count();
        Pool { shared, workers }
    })
}

fn take_parts(job: &Job) {
    loop {
        let i = job.next.fetch_add(1, Ordering::Relaxed);
        if i >= job.parts {
            break;
        }
        (job.f)(i);
    }
}

fn worker(shared: &Shared) {
    let mut seen = 0;
    let mut state = shared.state.lock().unwrap();
    loop {
        match &state.job {
            Some(job) if state.epoch != seen => {
                let job = job.clone();
                seen = state.epoch;
                state.running += 1;
                drop(state);
                let run = std::panic::AssertUnwindSafe(|| take_parts(&job));
                if std::panic::catch_unwind(run).is_err() {
                    job.failed.store(true, Ordering::Relaxed);
                }
                state = shared.state.lock().unwrap();
                state.running -= 1;
                if state.running == 0 {
                    shared.done.notify_all();
                }
            }
            _ => state = shared.work.wait(state).unwrap(),
        }
    }
}

/// How many threads [`run`] works with, the caller included.
pub fn threads() -> usize {
    pool().workers + 1
}

/// Call `f(0..parts)` across the pool and the calling thread, returning when
/// all of them have.
pub fn run(parts: usize, f: &(dyn Fn(usize) + Sync)) {
    let pool = pool();
    if pool.workers == 0 || parts <= 1 {
        (0..parts).for_each(f);
        return;
    }
    let shared = &*pool.shared;
    let _one = shared.caller.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: `Wait` below keeps this frame alive until every worker that
    // took the job has finished with it, unwinding included.
    let f: &'static (dyn Fn(usize) + Sync) = unsafe { std::mem::transmute(f) };
    let job = Job {
        f,
        parts,
        next: Default::default(),
        failed: Default::default(),
    };
    {
        let mut state = shared.state.lock().unwrap();
        state.job = Some(job.clone());
        state.epoch += 1;
    }
    shared.work.notify_all();

    struct Wait<'a>(&'a Shared);
    impl Drop for Wait<'_> {
        fn drop(&mut self) {
            let mut state = self.0.state.lock().unwrap();
            state.job = None;
            while state.running > 0 {
                state = self.0.done.wait(state).unwrap();
            }
        }
    }
    let wait = Wait(shared);
    take_parts(&job);
    drop(wait);
    assert!(
        !job.failed.load(Ordering::Relaxed),
        "a drawing thread panicked"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_runs_exactly_once_and_before_run_returns() {
        for parts in [0, 1, 2, 7, 64] {
            let seen: Vec<AtomicUsize> = (0..parts).map(|_| AtomicUsize::new(0)).collect();
            for _ in 0..50 {
                run(parts, &|i| {
                    seen[i].fetch_add(1, Ordering::Relaxed);
                });
            }
            assert!(
                seen.iter().all(|n| n.load(Ordering::Relaxed) == 50),
                "{parts}"
            );
        }
    }
}
