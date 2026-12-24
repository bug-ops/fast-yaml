//! Loading one stream on the calling thread while later chunks are still being recorded.
//!
//! Recording runs ahead of the replay by a bounded number of batches and input bytes, so a
//! binding that builds host values never holds the tapes of a whole stream. The calling thread
//! only waits; recorders never do, so no wait can block forever.

use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use fast_yaml_core::LineCount;
use fast_yaml_core::events::{EventTape, TapeReader, TapeRecorder};
use fast_yaml_core::limits::StreamBudget;
use rayon::ThreadPool;

use crate::chunker::{Chunk, chunk_documents};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::pool;
use crate::processor::{normalize, record_batch, record_whole, should_use_sequential};
use crate::workers::WorkerCount;

/// Input bytes of consecutive chunks recorded by one task into one tape: one task per tiny
/// document would cost more than recording it, and one tape each would scatter the heap.
pub const BATCH_BYTES: usize = 4 * 1024;

/// Input bytes recorded and not yet replayed; a larger batch is only recorded alone.
const WINDOW_BYTES: usize = 256 * 1024;

/// Tape bytes of one slice of a chunk above the window. The replay starts after the first slice, so
/// a larger one delays it while the rest of the chunk could already be recorded.
const SLICE_BYTES: NonZeroUsize = NonZeroUsize::new(640 * 1024).unwrap();

/// Bounds of the number of batches recorded and not yet replayed.
const MIN_WINDOW: usize = 8;
const MAX_WINDOW: usize = 32;

/// Runs the blocking parts of [`load_parallel`] for its caller, e.g. with an interpreter lock
/// released.
///
/// Implementors must run `work` exactly once and return its result. `work` never calls back into
/// the caller, so it may run with any host lock released.
///
/// # Examples
///
/// ```
/// use fast_yaml_parallel::Blocking;
/// use std::cell::Cell;
///
/// struct Counted(Cell<usize>);
///
/// impl Blocking for Counted {
///     fn run<T: Send>(&self, work: impl FnOnce() -> T + Send) -> T {
///         self.0.set(self.0.get() + 1);
///         work()
///     }
/// }
/// ```
pub trait Blocking {
    /// Runs `work`, which parses or waits for other threads.
    fn run<T: Send>(&self, work: impl FnOnce() -> T + Send) -> T;
}

/// [`Blocking`] for a host that has nothing to release while it waits.
#[derive(Debug, Clone, Copy, Default)]
pub struct Inline;

impl Blocking for Inline {
    fn run<T: Send>(&self, work: impl FnOnce() -> T + Send) -> T {
        work()
    }
}

/// Whether [`load_parallel`] may leave the whole load to its caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectLoad {
    /// The caller can load text itself, so nothing is recorded when nothing would run in parallel.
    Allowed,
    /// The events are always recorded, e.g. so parsing runs inside [`Blocking::run`].
    Refused,
}

/// What [`load_parallel`] did with a stream.
#[derive(Debug)]
pub enum ParallelLoad<T> {
    /// Nothing runs in parallel: load the whole input directly, with the parse limits of the
    /// configuration.
    Direct,
    /// What the replay built.
    Loaded(T),
    /// A chunk failed to parse, so what the replay had built was dropped: replay these tapes of
    /// the whole stream, which raise the error of a sequential load. The replay that was dropped
    /// may have seen the events end inside a document.
    Failed(Vec<EventTape>),
}

/// Loads multi-document YAML for a binding that builds its own values on the calling thread,
/// recording chunks in parallel ahead of the replay.
///
/// `replay` is called at most once, with the events of the chunks in order, typically for
/// [`load_documents`](fast_yaml_core::host_load::load_documents), and builds what
/// [`parse_parallel_tapes`](crate::parse_parallel_tapes) would let it build, without holding every
/// tape at once. Recursive aliases are recorded, not rejected.
///
/// It is not called when the result is [`ParallelLoad::Direct`] or an error. When the result is
/// [`ParallelLoad::Failed`] it has already run, on the events before the failure: its return value
/// is dropped, but its side effects stay. Those events may end inside a document, when a later
/// part of it fails to parse.
///
/// # Errors
///
/// Returns an error if the input size or the document count exceeds its limit, the input holds a
/// character YAML does not allow, or the thread pool cannot be built. Parse errors reach `replay`
/// or [`ParallelLoad::Failed`].
///
/// # Panics
///
/// Resumes the panic of a recording task on the calling thread. A panic of `replay` passes through
/// once the running recording tasks finish.
///
/// # Examples
///
/// ```
/// use fast_yaml_parallel::{Config, DirectLoad, Inline, ParallelLoad, load_parallel};
/// use std::assert_matches;
///
/// let loaded = load_parallel(
///     "---\nfoo: 1\n---\nbar: 2",
///     &Config::default().with_sequential_threshold(0),
///     DirectLoad::Allowed,
///     &Inline,
///     |events| events.count(),
/// )?;
/// assert_matches!(loaded, ParallelLoad::Loaded(12));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn load_parallel<T>(
    input: &str,
    config: &Config,
    direct: DirectLoad,
    blocking: &impl Blocking,
    replay: impl FnOnce(TapeReader<&mut dyn Iterator<Item = EventTape>>) -> T,
) -> Result<ParallelLoad<T>> {
    let normalized = blocking.run(|| normalize(input, config))?;
    let chunks =
        blocking.run(|| chunk_documents(&normalized, Some(config.parse_limits().max_documents)))?;
    let sequential = should_use_sequential(&chunks, config);
    if sequential && direct == DirectLoad::Allowed && !chunks.is_empty() {
        return Ok(ParallelLoad::Direct);
    }

    let budget = StreamBudget::new(config.parse_limits());
    let record = |batch: &[Chunk<'_>]| record_batch(batch, &budget);
    // A pool worker that waits for tasks of its own pool can deadlock it.
    let (loaded, failed) = if sequential || rayon::current_thread_index().is_some() {
        replay_inline(&chunks, &record, &budget, blocking, replay)
    } else {
        let pool = pool::for_config(config).map_err(Error::ThreadPool)?;
        let window = window(config.workers().threads());
        replay_ahead(
            pool.as_deref(),
            window,
            &chunks,
            &record,
            &budget,
            blocking,
            replay,
        )
    };
    if failed {
        drop(loaded);
        return Ok(ParallelLoad::Failed(
            blocking.run(|| record_whole(&normalized, config)),
        ));
    }
    Ok(ParallelLoad::Loaded(loaded))
}

fn window(workers: WorkerCount) -> usize {
    (2 * workers.get()).clamp(MIN_WINDOW, MAX_WINDOW)
}

/// Splits the first batch off `chunks`, with its input bytes: consecutive chunks of at most
/// `limit` bytes together, or a single larger one.
pub fn take_batch<'c, 'a>(chunks: &mut &'c [Chunk<'a>], limit: usize) -> (&'c [Chunk<'a>], usize) {
    let mut bytes = 0;
    let len = chunks
        .iter()
        .enumerate()
        .take_while(|(index, chunk)| {
            let fits = *index == 0 || bytes + chunk.input.as_str().len() <= limit;
            if fits {
                bytes += chunk.input.as_str().len();
            }
            fits
        })
        .count();
    let (batch, rest) = chunks.split_at(len);
    *chunks = rest;
    (batch, bytes)
}

/// The recorder of `batch` when it is a chunk above the byte window, which is recorded slice by
/// slice.
fn slicer<'c>(
    batch: &'c [Chunk<'_>],
    bytes: usize,
    budget: &StreamBudget,
) -> Option<TapeRecorder<'c>> {
    match batch {
        [chunk] if bytes > WINDOW_BYTES => {
            let lines = LineCount::new(chunk.origin.line);
            Some(TapeRecorder::new(&chunk.input, budget, lines))
        }
        _ => None,
    }
}

/// Hands `tapes` to `replay` up to the first failed one, and says whether there was one.
fn until_failure<T>(
    tapes: &mut dyn Iterator<Item = EventTape>,
    replay: impl FnOnce(TapeReader<&mut dyn Iterator<Item = EventTape>>) -> T,
) -> (T, bool) {
    let mut failed = false;
    let mut good = tapes.map_while(|tape| {
        failed |= tape.is_failed();
        (!failed).then_some(tape)
    });
    let loaded = replay(TapeReader::over(&mut good));
    (loaded, failed)
}

/// Records each batch on the calling thread right before its replay, and a chunk above the byte
/// window slice by slice, so its events are not all held at once.
///
/// A batch fills the whole byte window: a host that gives up a lock in [`Blocking::run`] waits to
/// take it back after every call, which small batches would pay hundreds of times.
fn replay_inline<T, R: Fn(&[Chunk<'_>]) -> EventTape + Sync>(
    mut chunks: &[Chunk<'_>],
    record: &R,
    budget: &StreamBudget,
    blocking: &impl Blocking,
    replay: impl FnOnce(TapeReader<&mut dyn Iterator<Item = EventTape>>) -> T,
) -> (T, bool) {
    let mut sliced: Option<TapeRecorder<'_>> = None;
    let mut tapes = std::iter::from_fn(move || {
        loop {
            if let Some(recorder) = &mut sliced {
                if let Some(tape) = blocking.run(|| recorder.next_slice(SLICE_BYTES)) {
                    return Some(tape);
                }
                sliced = None;
            }
            if chunks.is_empty() {
                return None;
            }
            let (batch, bytes) = take_batch(&mut chunks, WINDOW_BYTES);
            sliced = slicer(batch, bytes, budget);
            if sliced.is_none() {
                return Some(blocking.run(|| record(batch)));
            }
        }
    });
    until_failure(&mut tapes, replay)
}

/// Records batches on `pool` (the current one when `None`) while the calling thread replays them.
fn replay_ahead<'scope, T, B: Blocking, R: Fn(&[Chunk<'_>]) -> EventTape + Sync>(
    pool: Option<&ThreadPool>,
    window: usize,
    chunks: &'scope [Chunk<'_>],
    record: &'scope R,
    budget: &'scope StreamBudget,
    blocking: &B,
    replay: impl FnOnce(TapeReader<&mut dyn Iterator<Item = EventTape>>) -> T,
) -> (T, bool) {
    let load = |scope: &rayon::Scope<'scope>| {
        let mut ahead = Ahead {
            scope,
            chunks,
            record,
            budget,
            window,
            in_flight: VecDeque::with_capacity(window),
            bytes: 0,
            blocking,
        };
        ahead.fill();
        let outcome = until_failure(&mut ahead, replay);
        ahead.drain();
        outcome
    };
    match pool {
        Some(pool) => pool.in_place_scope(load),
        None => rayon::in_place_scope(load),
    }
}

/// A batch, or one slice of a chunk above the byte window, being recorded.
struct Recording<'scope> {
    /// Input bytes of the whole batch, charged until its last tape is read.
    bytes: usize,
    step: Receiver<Step<'scope>>,
}

/// What a recording task sends back.
enum Step<'scope> {
    Batch(EventTape),
    /// A slice of a chunk above the byte window, with the recorder of the rest.
    Slice(EventTape, Box<TapeRecorder<'scope>>),
    /// The sliced chunk has ended.
    End,
}

impl<'scope> Step<'scope> {
    fn slice(mut recorder: Box<TapeRecorder<'scope>>) -> Self {
        recorder
            .next_slice(SLICE_BYTES)
            .map_or(Self::End, |tape| Self::Slice(tape, recorder))
    }
}

/// The tapes of the batches of `chunks` in order, recorded by tasks of `scope` ahead of their
/// reader.
struct Ahead<'r, 'scope, 'a, R, B> {
    scope: &'r rayon::Scope<'scope>,
    /// Not yet handed to a task.
    chunks: &'scope [Chunk<'a>],
    record: &'scope R,
    budget: &'scope StreamBudget,
    window: usize,
    in_flight: VecDeque<Recording<'scope>>,
    /// Input bytes of `in_flight`.
    bytes: usize,
    blocking: &'r B,
}

impl<'scope, 'a: 'scope, R, B> Ahead<'_, 'scope, 'a, R, B>
where
    R: Fn(&[Chunk<'_>]) -> EventTape + Sync,
    B: Blocking,
{
    /// Starts recording batches until the window is full.
    fn fill(&mut self) {
        while !self.chunks.is_empty() && self.in_flight.len() < self.window {
            let mut rest = self.chunks;
            let (batch, bytes) = take_batch(&mut rest, BATCH_BYTES);
            if !self.in_flight.is_empty() && self.bytes + bytes > WINDOW_BYTES {
                return;
            }
            self.chunks = rest;
            self.bytes += bytes;
            let record = self.record;
            let sliced = slicer(batch, bytes, self.budget);
            let step = self.spawn(move || {
                sliced.map_or_else(
                    || Step::Batch(record(batch)),
                    |recorder| Step::slice(Box::new(recorder)),
                )
            });
            self.in_flight.push_back(Recording { bytes, step });
        }
    }

    /// Runs `work` on a task of the scope and returns where its result arrives.
    fn spawn(&self, work: impl FnOnce() -> Step<'scope> + Send + 'scope) -> Receiver<Step<'scope>> {
        // One message into an empty slot: the task never blocks.
        let (sender, step) = mpsc::sync_channel(1);
        self.scope.spawn(move |_| {
            // Sending only fails when the replay panicked and nobody reads any more.
            let _ = sender.send(work());
        });
        step
    }

    /// Waits for the tasks still running, which `scope` would otherwise do outside
    /// [`Blocking::run`].
    fn drain(&mut self) {
        let in_flight = std::mem::take(&mut self.in_flight);
        if !in_flight.is_empty() {
            self.blocking.run(move || {
                for recording in in_flight {
                    // A panicked task is reported by `scope`.
                    drop(recording.step.recv());
                }
            });
        }
    }
}

impl<'scope, 'a: 'scope, R, B> Iterator for Ahead<'_, 'scope, 'a, R, B>
where
    R: Fn(&[Chunk<'_>]) -> EventTape + Sync,
    B: Blocking,
{
    type Item = EventTape;

    fn next(&mut self) -> Option<EventTape> {
        loop {
            let Recording { bytes, step } = self.in_flight.pop_front()?;
            // A panicked task drops its sender, which ends the stream; `scope` raises the panic.
            let step = match step.try_recv() {
                Ok(step) => step,
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) => self.blocking.run(move || step.recv()).ok()?,
            };
            match step {
                Step::Batch(tape) => {
                    self.bytes -= bytes;
                    self.fill();
                    return Some(tape);
                }
                // The chunk keeps its place and bytes, so only this slice and the next are alive.
                Step::Slice(tape, recorder) => {
                    let step = self.spawn(move || Step::slice(recorder));
                    self.in_flight.push_front(Recording { bytes, step });
                    return Some(tape);
                }
                Step::End => {
                    self.bytes -= bytes;
                    self.fill();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::assert_matches;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::Duration;

    use fast_yaml_core::NormalizedInput;

    use super::*;
    use crate::chunker::SourceOrigin;
    use crate::workers::Workers;

    /// One-line chunks of `bytes` bytes, numbered by their origin line.
    fn chunks(count: usize, bytes: usize) -> Vec<Chunk<'static>> {
        let text: &str = "x".repeat(bytes).leak();
        (0..count)
            .map(|line| Chunk {
                input: NormalizedInput::new(text).unwrap(),
                origin: SourceOrigin { line },
            })
            .collect()
    }

    fn budget() -> StreamBudget {
        StreamBudget::new(fast_yaml_core::ParseLimits::default())
    }

    fn tape(batch: &[Chunk<'_>]) -> EventTape {
        record_batch(batch, &budget())
    }

    /// A pipeline over `chunks` that has not started to record.
    fn ahead<'r, 'scope, R>(
        scope: &'r rayon::Scope<'scope>,
        chunks: &'scope [Chunk<'static>],
        record: &'scope R,
        budget: &'scope StreamBudget,
    ) -> Ahead<'r, 'scope, 'static, R, Inline> {
        Ahead {
            scope,
            chunks,
            record,
            budget,
            window: MIN_WINDOW,
            in_flight: VecDeque::new(),
            bytes: 0,
            blocking: &Inline,
        }
    }

    /// The farthest a chunk was recorded ahead of the chunks already read, for a slow reader.
    fn farthest_ahead(window: usize, chunks: &[Chunk<'_>]) -> usize {
        let read = AtomicUsize::new(0);
        let farthest = AtomicUsize::new(0);
        let budget = budget();
        let record = |batch: &[Chunk<'_>]| {
            let last = batch.last().unwrap().origin.line;
            let ahead = last.saturating_sub(read.load(Ordering::SeqCst));
            farthest.fetch_max(ahead, Ordering::SeqCst);
            tape(batch)
        };
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let ((), failed) = replay_ahead(
            Some(&pool),
            window,
            chunks,
            &record,
            &budget,
            &Inline,
            |mut events| {
                for item in &mut events {
                    let event = item.unwrap().event;
                    if matches!(event, fast_yaml_core::events::Event::DocumentStart { .. }) {
                        thread::sleep(Duration::from_millis(1));
                        read.fetch_add(1, Ordering::SeqCst);
                    }
                }
            },
        );
        assert!(!failed);
        assert_eq!(read.load(Ordering::SeqCst), chunks.len());
        farthest.load(Ordering::SeqCst)
    }

    #[test]
    fn test_recording_stays_within_the_batch_window() {
        let ahead = farthest_ahead(8, &chunks(40, BATCH_BYTES));
        assert!(ahead <= 9, "{ahead}");
    }

    #[test]
    fn test_recording_stays_within_the_byte_window() {
        let ahead = farthest_ahead(32, &chunks(12, 100 * 1024));
        assert!(ahead <= 3, "{ahead}");
    }

    #[test]
    fn test_a_chunk_above_the_byte_window_holds_back_later_batches() {
        // Above the byte window as input, and above two slices as tape.
        const ITEMS: usize = 128 * 1024;
        let large = format!("---\n{}", "- x\n".repeat(ITEMS));
        let chunks: Vec<_> = [large.as_str(), "---\nb\n"]
            .into_iter()
            .enumerate()
            .map(|(line, text)| Chunk {
                input: NormalizedInput::new(text).unwrap(),
                origin: SourceOrigin { line },
            })
            .collect();
        let scalars = AtomicUsize::new(0);
        let read_when_recorded = AtomicUsize::new(0);
        let record = |batch: &[Chunk<'_>]| {
            read_when_recorded.store(scalars.load(Ordering::SeqCst), Ordering::SeqCst);
            tape(batch)
        };
        let budget = budget();
        let ((), failed) = replay_ahead(None, 8, &chunks, &record, &budget, &Inline, |events| {
            for item in events {
                if matches!(
                    item.unwrap().event,
                    fast_yaml_core::events::Event::Scalar { .. }
                ) {
                    scalars.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
        assert!(!failed);
        assert_eq!(scalars.load(Ordering::SeqCst), ITEMS + 1);
        assert_eq!(read_when_recorded.load(Ordering::SeqCst), ITEMS);
    }

    #[test]
    fn test_batches_take_small_chunks_together_and_large_ones_alone() {
        let mixed = [
            chunks(3, BATCH_BYTES * 3 / 8),
            chunks(1, BATCH_BYTES + 1),
            chunks(1, 8),
        ]
        .concat();
        let mut rest = mixed.as_slice();
        let sizes: Vec<_> = std::iter::from_fn(|| {
            (!rest.is_empty()).then(|| take_batch(&mut rest, BATCH_BYTES).0.len())
        })
        .collect();
        assert_eq!(sizes, [2, 1, 1, 1]);
    }

    #[test]
    fn test_window_follows_the_workers_within_its_bounds() {
        for (workers, expected) in [(1, MIN_WINDOW), (6, 12), (128, MAX_WINDOW)] {
            assert_eq!(window(WorkerCount::new(workers).unwrap()), expected);
        }
    }

    #[test]
    fn test_a_panicking_recorder_resumes_on_the_caller() {
        let chunks = chunks(64, BATCH_BYTES);
        let record = |batch: &[Chunk<'_>]| {
            assert!(
                batch.iter().all(|chunk| chunk.origin.line != 20),
                "recorder failure"
            );
            tape(batch)
        };
        let budget = budget();
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            replay_ahead(None, 8, &chunks, &record, &budget, &Inline, |events| {
                events.count()
            })
        }));
        let payload = outcome.unwrap_err();
        assert_eq!(payload.downcast_ref(), Some(&"recorder failure"));
    }

    #[test]
    fn test_a_panicking_slice_task_ends_the_stream_and_resumes_on_the_caller() {
        let budget = budget();
        let chunks = chunks(0, 0);
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            rayon::in_place_scope(|scope| {
                let mut ahead = ahead(scope, &chunks, &tape, &budget);
                let step = ahead.spawn(|| panic!("slice failure"));
                ahead.in_flight.push_back(Recording { bytes: 0, step });
                assert!(ahead.next().is_none());
            });
        }));
        let payload = outcome.unwrap_err();
        assert_eq!(payload.downcast_ref(), Some(&"slice failure"));
    }

    #[test]
    fn test_sequential_records_on_the_calling_thread_within_the_byte_window() {
        const BYTES: usize = 1024;
        let chunks = chunks(600, BYTES);
        let caller = thread::current().id();
        let read = AtomicUsize::new(0);
        let farthest = AtomicUsize::new(0);
        let record = |batch: &[Chunk<'_>]| {
            assert_eq!(thread::current().id(), caller);
            let ahead = batch.last().unwrap().origin.line - read.load(Ordering::SeqCst);
            farthest.fetch_max(ahead, Ordering::SeqCst);
            tape(batch)
        };
        let budget = budget();
        let ((), failed) = replay_inline(&chunks, &record, &budget, &Inline, |events| {
            for item in events {
                let event = item.unwrap().event;
                if matches!(event, fast_yaml_core::events::Event::DocumentStart { .. }) {
                    read.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
        assert!(!failed);
        assert_eq!(read.load(Ordering::SeqCst), chunks.len());
        assert!(farthest.load(Ordering::SeqCst) < WINDOW_BYTES / BYTES);
    }

    /// Counts the [`Blocking::run`] calls.
    #[derive(Default)]
    struct Counted(AtomicUsize);

    impl Blocking for Counted {
        fn run<T: Send>(&self, work: impl FnOnce() -> T + Send) -> T {
            self.0.fetch_add(1, Ordering::SeqCst);
            work()
        }
    }

    #[test]
    fn test_a_chunk_above_the_byte_window_is_replayed_in_slices() {
        // Above the byte window as input, and above two slices as tape.
        const ITEMS: usize = 128 * 1024;
        let large = format!("---\n{}", "- x\n".repeat(ITEMS));
        let chunks: Vec<_> = ["---\na\n", &large, "---\nb\n"]
            .into_iter()
            .map(|text| Chunk {
                input: NormalizedInput::new(text).unwrap(),
                origin: SourceOrigin { line: 0 },
            })
            .collect();
        let budget = budget();
        let calls = Counted::default();
        let mut scalars = 0;
        let ((), failed) = replay_inline(&chunks, &tape, &budget, &calls, |events| {
            scalars = events
                .filter(|item| {
                    matches!(
                        item.as_ref().unwrap().event,
                        fast_yaml_core::events::Event::Scalar { .. }
                    )
                })
                .count();
        });
        assert!(!failed);
        assert_eq!(scalars, ITEMS + 2);
        // Two batches, at least two slices and the call that finds the chunk ended.
        let calls = calls.0.load(Ordering::SeqCst);
        assert!(calls >= 5, "{calls}");
    }

    #[test]
    fn test_a_chunk_above_the_byte_window_is_recorded_ahead_in_slices() {
        let chunks = [Chunk {
            input: NormalizedInput::new("- x\n".repeat(384 * 1024).leak()).unwrap(),
            origin: SourceOrigin { line: 0 },
        }];
        let budget = budget();
        let tapes = rayon::in_place_scope(|scope| {
            let mut ahead = ahead(scope, &chunks, &tape, &budget);
            ahead.fill();
            ahead.count()
        });
        assert!(tapes > 2, "{tapes}");
    }

    #[test]
    fn test_a_failed_chunk_replaces_the_load_with_the_whole_stream() {
        let input = "---\na\n---\n[\n---\nc\n---\nd\n";
        let parallel = Config::new().with_sequential_threshold(0);
        for config in [parallel.clone(), parallel.with_workers(Workers::Sequential)] {
            let loaded = load_parallel(input, &config, DirectLoad::Refused, &Inline, |events| {
                events.count()
            })
            .unwrap();
            let ParallelLoad::Failed(tapes) = loaded else {
                panic!("expected a failed load: {loaded:?}");
            };
            assert_eq!(tapes.len(), 1);
            assert!(tapes[0].is_failed());
        }
    }

    #[test]
    fn test_a_load_from_a_pool_worker_does_not_wait_for_its_own_pool() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        let config = Config::new().with_sequential_threshold(0);
        let loaded = pool.install(|| {
            load_parallel(
                "---\na\n---\nb\n",
                &config,
                DirectLoad::Allowed,
                &Inline,
                |events| events.count(),
            )
        });
        assert_matches!(loaded, Ok(ParallelLoad::Loaded(_)));
    }
}
