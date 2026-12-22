---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[005-batch-parallel/spec]]"
---

# Delta: p2-p4-issue-batch (#893 #894 #896 #858 #898 #899 #901 #900 #871)

## ADDED

None.

## MODIFIED

### FR-028

- Old: | FR-028 | `load_parallel(input, config, direct, blocking, replay)` SHALL let a binding build host values on the calling thread while later chunks are still being recorded (#876, #854). It SHALL return `ParallelLoad::Direct`, recording nothing, only with `DirectLoad::Allowed` when nothing would run in parallel and the input has a chunk; `Loaded(T)` with what `replay` built; or `Failed(tapes)` when a chunk fails: the partial result is dropped (side effects of `replay` stay) and the whole stream is recorded again. `replay` SHALL be called at most once. Recording SHALL be bounded: at most `clamp(2 * workers, 8, 32)` batches and 256 KiB of input recorded and not yet replayed (a larger batch is recorded alone), a batch being consecutive chunks of at most 4 KiB together or one larger chunk, recorded into one tape. Inline replay records a chunk larger than 256 KiB in slices of about 4 MiB of tape (#889). `replay` MAY see the events end inside a document when a later part of the chunk fails to parse; its result is then dropped. A sequential load, or a caller already on a rayon worker, records inline. Waiting runs inside `Blocking::run`; a recorder panic resumes on the caller and no task outlives the call. Python `parse_parallel` passes `DirectLoad::Allowed` for inputs up to 64 KiB and releases the GIL while parsing or waiting; synchronous Node.js `parseParallel` allows it for any size; `parseParallelAsync` still records every tape first. `plan_parallel_load` and `ParallelPlan` do not exist. | should |
- New: | FR-028 | `load_parallel(input, config, direct, blocking, replay)` SHALL let a binding build host values on the calling thread while later chunks are still being recorded (#876, #854). It SHALL return `ParallelLoad::Direct`, recording nothing, only with `DirectLoad::Allowed` when nothing would run in parallel and the input has a chunk; `Loaded(T)` with what `replay` built; or `Failed(tapes)` when a chunk fails: the partial result is dropped (side effects of `replay` stay) and the whole stream is recorded again. `replay` SHALL be called at most once. Recording SHALL be bounded: at most `clamp(2 * workers, 8, 32)` batches and 256 KiB of input recorded and not yet replayed (a larger batch holds back later ones), a batch being consecutive chunks of at most 4 KiB together or one larger chunk. A batch of at most 256 KiB is recorded into one tape; a chunk larger than 256 KiB is recorded in slices of about 4 MiB of tape, both by inline replay (#889) and ahead of it on the pool, one slice ahead of the one being replayed, keeping its place and byte charge until its recorder ends (#898). No recording task blocks. `replay` MAY see the events end inside a document when a later part of the chunk fails to parse; its result is then dropped. A sequential load, or a caller already on a rayon worker, records inline. Waiting runs inside `Blocking::run`; a recorder panic resumes on the caller and no task outlives the call. Python `parse_parallel` passes `DirectLoad::Allowed` for inputs up to 64 KiB and releases the GIL while parsing or waiting; synchronous Node.js `parseParallel` allows it for any size; `parseParallelAsync` still records every tape first. `plan_parallel_load` and `ParallelPlan` do not exist. | should |

### Open question 18

- Old: | 18 | Tape memory of parallel parsing (P3) | Resolved in part by #889 (compact tape, sliced inline replay). Measured on macOS arm64 against a sequential load of the same build, on record-shaped inputs: Python `parse_parallel` 1.06-1.18x, Node.js `parseParallelAsync` about 2-2.4x (the small-document figure depends on how the baseline is taken); Linux was not measured and no multiple is a guarantee. Remaining: `parseParallelAsync` records every tape before replay (#897), a large chunk among several is still recorded whole (#898), and the rare excess over 2x on loaded macOS was not re-measured (#899). | #889 closed; open, #897, #898, #899 |
- New: | 18 | Tape memory of parallel parsing (P3) | Resolved in part by #889 (compact tape, sliced inline replay) and #898 (a chunk above 256 KiB is recorded ahead in slices; on macOS arm64 a large document among four small ones went from 2.69x to 1.04x of a sequential load). Measured on macOS arm64 against a sequential load of the same build, on record-shaped inputs: Python `parse_parallel` 1.06-1.18x, Node.js `parseParallelAsync` about 2-2.4x (the small-document figure depends on how the baseline is taken); Linux was not measured and no multiple is a guarantee. The rare excess over 2x of many small documents on loaded macOS did not reproduce (#899: 230 pairs, max 1.16x); the test now takes the minimum of 3 runs. Remaining: `parseParallelAsync` records every tape before replay (#897). | #889, #898, #899 closed; open, #897 |

## REMOVED

None.

## Deviations

None.
