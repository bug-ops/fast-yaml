//! Ordered parallel work: results are produced by the pool's workers and consumed in index order
//! through a bounded window, so output is deterministic and finished results do not pile up.
//! Also the share of the lint budget that decides which files may run only one at a time.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use fast_yaml_linter::config::MaxLintNodes;
use fast_yaml_parallel::WorkerCount;
use rayon::{Scope, ThreadPool};

/// A worker's part of the lint budget of a batch.
#[derive(Debug, Clone, Copy)]
pub struct NodeShare(usize);

impl NodeShare {
    /// Divides `max_nodes` among `workers`.
    pub const fn of(max_nodes: MaxLintNodes, workers: WorkerCount) -> Self {
        Self(max_nodes.get() / workers.get())
    }

    /// Whether a file of `len` bytes may take more than one worker's share, so no other such
    /// file may be worked on at the same time.
    pub const fn is_heavy(self, len: usize) -> bool {
        MaxLintNodes::units_upper(len) > self.0
    }
}

/// Runs `work(0..count)` on the pool and hands the results to `consume` in index order.
///
/// At most `window` indices are started but not yet consumed. The calling thread consumes, so
/// `consume` may block on output without stalling the workers, and it stops the remaining
/// work when it returns early.
pub fn run_ordered<T: Send, R>(
    pool: &ThreadPool,
    count: usize,
    window: usize,
    work: &(impl Fn(usize) -> T + Sync),
    consume: impl FnOnce(&mut dyn Iterator<Item = T>) -> R,
) -> R {
    let cancelled = AtomicBool::new(false);
    pool.in_place_scope(|scope| {
        // Dropped before the scope joins its jobs, on return and on unwind (a re-raised panic),
        // so the queued work is skipped instead of run
        let _cancel = CancelOnDrop(&cancelled);
        let (sender, receiver) = mpsc::channel::<(usize, std::thread::Result<T>)>();
        let mut ordered = Ordered {
            scope,
            sender,
            receiver,
            work,
            cancelled: &cancelled,
            count,
            window,
            launched: 0,
            consumed: 0,
            finished: HashMap::new(),
        };
        consume(&mut ordered)
    })
}

/// Sets the flag when dropped.
struct CancelOnDrop<'a>(&'a AtomicBool);

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Iterator over the results of a [`run_ordered`] call, in index order.
struct Ordered<'a, 'scope, T, W> {
    scope: &'a Scope<'scope>,
    sender: Sender<(usize, std::thread::Result<T>)>,
    receiver: Receiver<(usize, std::thread::Result<T>)>,
    work: &'scope W,
    cancelled: &'scope AtomicBool,
    count: usize,
    window: usize,
    launched: usize,
    consumed: usize,
    finished: HashMap<usize, std::thread::Result<T>>,
}

impl<'scope, T: Send + 'scope, W: Fn(usize) -> T + Sync> Ordered<'_, 'scope, T, W> {
    /// Starts work until the window of unconsumed indices is full.
    fn top_up(&mut self) {
        while self.launched < self.count && self.launched - self.consumed < self.window {
            let index = self.launched;
            self.launched += 1;
            let sender = self.sender.clone();
            let (work, cancelled) = (self.work, self.cancelled);
            self.scope.spawn(move |_| {
                if !cancelled.load(Ordering::Relaxed) {
                    // A panic is carried to the consumer, which re-raises it at this index;
                    // the sender is never dropped before then, so waiting would hang
                    let outcome = catch_unwind(AssertUnwindSafe(|| work(index)));
                    // The consumer may be gone after an early return
                    let _ = sender.send((index, outcome));
                }
            });
        }
    }
}

impl<'scope, T: Send + 'scope, W: Fn(usize) -> T + Sync> Iterator for Ordered<'_, 'scope, T, W> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        if self.consumed == self.count {
            return None;
        }
        self.top_up();
        let item = loop {
            if let Some(item) = self.finished.remove(&self.consumed) {
                break item;
            }
            let (index, item) = self.receiver.recv().ok()?;
            self.finished.insert(index, item);
        };
        self.consumed += 1;
        match item {
            Ok(item) => {
                self.top_up();
                Some(item)
            }
            Err(payload) => resume_unwind(payload),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn pool(threads: usize) -> ThreadPool {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
    }

    #[test]
    fn run_ordered_yields_results_in_index_order_whatever_the_finish_order() {
        let started = AtomicUsize::new(0);
        let work = |index: usize| {
            started.fetch_add(1, Ordering::SeqCst);
            // Early indices finish last
            std::thread::sleep(std::time::Duration::from_millis(
                (40 - index.min(40)) as u64,
            ));
            index
        };
        let all = run_ordered(&pool(4), 40, 8, &work, |items| items.collect::<Vec<_>>());
        assert_eq!(all, (0..40).collect::<Vec<_>>());
        assert_eq!(started.load(Ordering::SeqCst), 40);
    }

    #[test]
    fn run_ordered_never_has_more_than_a_window_in_flight() {
        let (consumed, max_ahead) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let started = AtomicUsize::new(0);
        let work = |_: usize| {
            let ahead =
                started.fetch_add(1, Ordering::SeqCst) + 1 - consumed.load(Ordering::SeqCst);
            max_ahead.fetch_max(ahead, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        run_ordered(&pool(4), 200, 6, &work, |items| {
            for () in items {
                consumed.fetch_add(1, Ordering::SeqCst);
            }
        });
        // The consumer counts an item after `next` has already topped the window up
        assert!(max_ahead.load(Ordering::SeqCst) <= 6 + 1);
    }

    #[test]
    fn run_ordered_handles_no_work_and_an_early_stop() {
        let work = |index: usize| index;
        assert!(run_ordered(&pool(2), 0, 4, &work, |items| items.next()).is_none());
        let first = run_ordered(&pool(2), 1000, 4, &work, |items| items.next());
        assert_eq!(first, Some(0));
    }

    #[test]
    fn run_ordered_re_raises_a_worker_panic_instead_of_hanging() {
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let work = |index: usize| {
                assert!(index != 3, "worker failed");
                index
            };
            let result = catch_unwind(AssertUnwindSafe(|| {
                run_ordered(&pool(2), 20, 4, &work, |items| items.collect::<Vec<_>>())
            }));
            let _ = done.send(result.is_err());
        });
        let panicked = finished
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("run_ordered hung after a worker panic");
        assert!(panicked);
    }

    #[test]
    fn run_ordered_skips_queued_work_when_the_consumer_stops_or_panics() {
        for panics in [false, true] {
            let executed = AtomicUsize::new(0);
            let work = |index: usize| {
                executed.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(10));
                index
            };
            let stop = |items: &mut dyn Iterator<Item = usize>| {
                assert_eq!(items.next(), Some(0));
                if panics {
                    // Skips the panic hook, whose backtrace capture is slow enough to let the worker run ahead
                    resume_unwind(Box::new("consumer failed"));
                }
            };
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                run_ordered(&pool(1), 1000, 64, &work, stop);
            }));
            assert_eq!(outcome.is_err(), panics);
            assert!(executed.load(Ordering::SeqCst) < 50, "{panics}");
        }
    }
}
