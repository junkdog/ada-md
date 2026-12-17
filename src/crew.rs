//! A crew of threads kept for the process, lent to one job at a time (LAY-015): a large layout's
//! pieces. Started for each layout, three scoped threads cost 27 µs and 45 µs of CPU (the kernel's:
//! their stacks, their start and end), +14% CPU on L's resize; kept, a job wakes them.
//!
//! [`with_help`] runs a job on the caller's thread and on up to that many of the crew at once, and
//! returns once every helper is done with it, so a job may borrow what the caller has. One job at a
//! time: a caller that finds the crew lent works alone.

use std::any::Any;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

static CREW: Crew = Crew::new();

/// Run `job` on up to `helpers` of the crew's threads while `main` runs on this one, and return
/// `main`'s result once no helper is at `job` any more: each runs it once, those that start before
/// `main` returns. With the crew lent to another caller, `main` runs alone. A panic in a helper's
/// `job` is this thread's once all are done.
pub fn with_help<R>(helpers: usize, job: &(dyn Fn() + Sync), main: impl FnOnce() -> R) -> R {
    CREW.with_help(helpers, job, main)
}

/// What `piece` makes of 0 to `n`, in that order, on this thread and up to a core each of the crew's:
/// each thread claims the next that none has.
pub fn pieces<T: Send + Sync>(n: usize, piece: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let done: Vec<OnceLock<T>> = (0..n).map(|_| OnceLock::new()).collect();
    let job = || {
        loop {
            let k = next.fetch_add(1, Ordering::Relaxed);
            let Some(slot) = done.get(k) else {
                return;
            };
            _ = slot.set(piece(k));
        }
    };
    // a helper's panic is this thread's here, before its empty slot is read
    with_help(crate::cores().min(n).saturating_sub(1), &job, job);
    let made = |slot: OnceLock<T>| slot.into_inner().expect("a piece claimed is made");
    done.into_iter().map(made).collect()
}

struct Crew {
    state: Mutex<State>,
    /// A job came for the crew.
    wake: Condvar,
    /// The last helper at work on the job is done.
    idle: Condvar,
}

struct State {
    /// The job lent out, while it is.
    job: Option<Job>,
    /// Helpers still to start on it: set to 0 once the caller is done, so none starts late.
    wanted: usize,
    /// Helpers at work on it.
    busy: usize,
    /// The crew's threads, at work or not.
    threads: usize,
    /// What a helper's job panicked with, for the caller to panic on.
    panic: Option<Box<dyn Any + Send>>,
}

/// The caller's job, its lifetime erased: [`Crew::with_help`] keeps it alive until no helper is at
/// it, and a helper reaches it only while it counts in [`State::busy`].
#[derive(Clone, Copy)]
struct Job(*const (dyn Fn() + Sync + 'static));

// SAFETY: the job is `Sync`, and outlives every helper's use of it (`with_help`)
unsafe impl Send for Job {}

impl Crew {
    const fn new() -> Self {
        Crew {
            state: Mutex::new(State {
                job: None,
                wanted: 0,
                busy: 0,
                threads: 0,
                panic: None,
            }),
            wake: Condvar::new(),
            idle: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// [`with_help`] on this crew.
    fn with_help<R>(
        &'static self,
        helpers: usize,
        job: &(dyn Fn() + Sync),
        main: impl FnOnce() -> R,
    ) -> R {
        if helpers == 0 {
            return main();
        }
        let mut st = self.lock();
        if st.job.is_some() {
            drop(st);
            return main();
        }
        while st.threads < helpers {
            let started = std::thread::Builder::new()
                .name("crew".into())
                .spawn(|| self.serve());
            if started.is_err() {
                break;
            }
            st.threads += 1;
        }
        let job: *const (dyn Fn() + Sync + '_) = job;
        // SAFETY: only the lifetime goes: `finish`, below however `main` ends, waits for every
        // helper at the job, and none starts on it after
        let job = unsafe {
            std::mem::transmute::<*const (dyn Fn() + Sync + '_), *const (dyn Fn() + Sync + 'static)>(
                job,
            )
        };
        st.job = Some(Job(job));
        st.wanted = helpers.min(st.threads);
        drop(st);
        self.wake.notify_all();

        /// The loan's end if `main` panics: it waits for the helpers all the same.
        struct Unwinding(&'static Crew, bool);
        impl Drop for Unwinding {
            fn drop(&mut self) {
                if self.1 {
                    self.0.finish();
                }
            }
        }
        let mut unwinding = Unwinding(self, true);
        let out = main();
        unwinding.1 = false;
        if let Some(payload) = self.finish() {
            panic::resume_unwind(payload);
        }
        out
    }

    /// End the loan: no helper starts on the job any more, and those at work are waited for. What
    /// one of them panicked with, if any did.
    fn finish(&self) -> Option<Box<dyn Any + Send>> {
        let mut st = self.lock();
        st.wanted = 0;
        while st.busy > 0 {
            st = self.idle.wait(st).unwrap_or_else(PoisonError::into_inner);
        }
        st.job = None;
        st.panic.take()
    }

    /// A helper's life: wait for a job that wants one, work on it, again.
    fn serve(&'static self) {
        loop {
            let mut st = self.lock();
            while st.wanted == 0 {
                st = self.wake.wait(st).unwrap_or_else(PoisonError::into_inner);
            }
            let Some(job) = st.job else {
                st.wanted = 0;
                continue;
            };
            st.wanted -= 1;
            st.busy += 1;
            drop(st);
            // a session that loaded a large document keeps small blocks apart: this thread lives
            // as long, so it keeps lists of its own
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            crate::small::own_lists();
            // SAFETY: the job lives until `busy` is 0 again, which it can't be while this counts
            let done = panic::catch_unwind(AssertUnwindSafe(|| unsafe { (*job.0)() }));
            let mut st = self.lock();
            st.busy -= 1;
            if let Err(payload) = done {
                st.panic.get_or_insert(payload);
            }
            if st.busy == 0 {
                self.idle.notify_all();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Pieces come in their order, whichever thread made each.
    #[test]
    fn pieces_come_in_order() {
        for n in [0, 1, 2, 50] {
            let made = pieces(n, |k| {
                std::thread::sleep(Duration::from_micros(50 * (k % 3) as u64));
                k * k
            });
            assert!(made.into_iter().eq((0..n).map(|k| k * k)), "{n}");
        }
    }

    /// Wait until `f` holds, for a few seconds at most.
    fn until(f: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while !f() {
            if start.elapsed() > Duration::from_secs(5) {
                return false;
            }
            std::thread::yield_now();
        }
        true
    }

    /// Helpers run the job beside `main`, which returns only once they're done with it: what the
    /// job borrows outlives it. A second loan finds the threads started.
    #[test]
    fn helpers_run_the_job_and_are_waited_for() {
        static CREW: Crew = Crew::new();
        for round in 0..3 {
            let (started, finished) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let job = || {
                started.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(20));
                finished.fetch_add(1, Ordering::SeqCst);
            };
            let out = CREW.with_help(3, &job, || {
                assert!(
                    until(|| started.load(Ordering::SeqCst) == 3),
                    "round {round}"
                );
                7
            });
            assert_eq!(out, 7);
            assert_eq!(
                finished.load(Ordering::SeqCst),
                3,
                "waited for, round {round}"
            );
            assert_eq!(CREW.lock().threads, 3);
        }
    }

    /// No helper starts on a job once `main` has returned.
    #[test]
    fn no_helper_starts_late() {
        static CREW: Crew = Crew::new();
        let ran = AtomicUsize::new(0);
        let job = || {
            ran.fetch_add(1, Ordering::SeqCst);
        };
        CREW.with_help(2, &job, || ());
        let after = ran.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(ran.load(Ordering::SeqCst), after);
        assert!(after <= 2);
    }

    /// A helper's panic is the caller's once all are done, and the crew goes on serving.
    #[test]
    fn a_helpers_panic_is_the_callers() {
        static CREW: Crew = Crew::new();
        let started = AtomicUsize::new(0);
        let job = || {
            if started.fetch_add(1, Ordering::SeqCst) == 0 {
                panic!("a helper's");
            }
        };
        let caught = panic::catch_unwind(AssertUnwindSafe(|| {
            CREW.with_help(2, &job, || until(|| started.load(Ordering::SeqCst) == 2))
        }));
        let payload = caught.expect_err("the helper's panic");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"a helper's"));
        let again = AtomicUsize::new(0);
        let count = || {
            again.fetch_add(1, Ordering::SeqCst);
        };
        CREW.with_help(2, &count, || until(|| again.load(Ordering::SeqCst) == 2));
        assert_eq!(again.load(Ordering::SeqCst), 2);
    }

    /// A loan asked for while the crew is lent runs alone.
    #[test]
    fn a_crew_lent_out_leaves_the_next_caller_alone() {
        static CREW: Crew = Crew::new();
        let inner = AtomicUsize::new(0);
        CREW.with_help(1, &|| (), || {
            let job = || {
                inner.fetch_add(1, Ordering::SeqCst);
            };
            assert_eq!(CREW.with_help(2, &job, || 5), 5);
        });
        assert_eq!(inner.load(Ordering::SeqCst), 0);
    }
}
