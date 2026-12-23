//! The threads of the jobs no frame waits for, one of them kept for the next (RLD-006): git's runs
//! and the lookups of a document's links. Each live reload asks for both, and starting a thread for
//! each was a fifth of what the reload cost ada.
//!
//! A job never waits for another, as when each had a thread of its own: git takes as long as its
//! repository is large, and a vault's first alias lookup reads every note's front matter.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

/// How many threads stay once their job is done. A reload of an 86 KB note asks for two at once: side
/// by side it took 0.33 ms of CPU with none kept, 0.31 with one and 0.29 with both, but 120 reloads
/// left the heap 45 to 85 KiB larger than before with one, 170 with both.
const KEPT: usize = 1;

type Job = Box<dyn FnOnce() + Send>;

/// The threads kept. They end when this is dropped, or once done with the job they are at.
#[derive(Default)]
pub(super) struct Spares(Arc<Shared>);

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// A job came for a thread that waits, or no more will.
    wake: Condvar,
}

#[derive(Default)]
struct State {
    /// The jobs handed to the threads that wait, never more than those.
    jobs: VecDeque<Job>,
    /// The threads that wait, those woken for a job they haven't taken yet too.
    waiting: usize,
    /// No more jobs come.
    closed: bool,
}

impl Spares {
    /// Run `job` at once: on a thread that waits for one, or else on a new one.
    pub(super) fn run(&self, job: impl FnOnce() + Send + 'static) {
        let mut state = self.0.lock();
        if state.waiting > state.jobs.len() {
            state.jobs.push_back(Box::new(job));
            drop(state);
            self.0.wake.notify_one();
            return;
        }
        drop(state);
        let shared = Arc::clone(&self.0);
        thread::spawn(move || {
            job();
            while let Some(job) = shared.next() {
                job();
            }
        });
    }
}

impl Drop for Spares {
    fn drop(&mut self) {
        self.0.lock().closed = true;
        self.0.wake.notify_all();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next job of a thread done with its last, waited for; none when enough threads wait
    /// already, or no more jobs come.
    fn next(&self) -> Option<Job> {
        let mut state = self.lock();
        if state.waiting >= KEPT {
            return None;
        }
        state.waiting += 1;
        let mut state = (self.wake)
            .wait_while(state, |s| s.jobs.is_empty() && !s.closed)
            .unwrap_or_else(PoisonError::into_inner);
        state.waiting -= 1;
        state.jobs.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::*;

    const SOON: Duration = Duration::from_secs(10);

    /// Wait until `n` threads wait for a job.
    fn until_waiting(spares: &Spares, n: usize) {
        let start = Instant::now();
        while spares.0.lock().waiting != n {
            assert!(start.elapsed() < SOON);
            thread::yield_now();
        }
    }

    /// RLD-006: a job runs on the thread the last one left, and none waits for another.
    #[test]
    fn threads_are_kept_and_no_job_waits() {
        let spares = Spares::default();
        let (tx, rx) = mpsc::channel();
        let id = |tx: &mpsc::Sender<_>| {
            let tx = tx.clone();
            move || tx.send(thread::current().id()).unwrap()
        };
        spares.run(id(&tx));
        let first = rx.recv_timeout(SOON).unwrap();
        until_waiting(&spares, 1);
        spares.run(id(&tx));
        assert_eq!(rx.recv_timeout(SOON), Ok(first));

        // more at once than are kept, all under way before any ends
        let stuck: Vec<_> = (0..KEPT + 2)
            .map(|_| {
                let (go, wait) = mpsc::channel::<()>();
                let started = tx.clone();
                spares.run(move || {
                    started.send(thread::current().id()).unwrap();
                    let _ = wait.recv();
                });
                rx.recv_timeout(SOON).unwrap();
                go
            })
            .collect();
        drop(stuck);
        until_waiting(&spares, KEPT);
    }

    /// The threads end with what keeps them.
    #[test]
    fn threads_end_when_dropped() {
        let spares = Spares::default();
        spares.run(|| {});
        until_waiting(&spares, 1);
        let shared = Arc::downgrade(&spares.0);
        drop(spares);
        let start = Instant::now();
        while shared.strong_count() > 0 {
            assert!(start.elapsed() < SOON);
            thread::yield_now();
        }
    }
}
