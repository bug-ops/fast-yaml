---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[005-batch-parallel/spec]]"
---

# Delta: p2-p3-issue-batch (#879 #878 #881 #868 #880 #875 #856 #869 #876 #854)

## ADDED

None.

## MODIFIED

### FR-012

- Old: | FR-012 | THE SYSTEM SHALL let each `InPlaceTarget` state a `SymlinkPolicy` (`with_symlinks`): `Follow` (library default) reads and rewrites the link's target; `Refuse` fails a path that is itself a symlink with `SymlinkRefused` as the `io::Error` payload, without reading or writing what it names (`O_NOFOLLOW` on Unix, best effort elsewhere, re-checked before the write). Symlinked parent directories are followed under both (#812). | must |
- New: | FR-012 | THE SYSTEM SHALL let each `InPlaceTarget` state a `SymlinkPolicy` (`with_symlinks`): `Follow` (library default) reads and rewrites the link's target; `Refuse` fails a path that is itself a symlink (`Error::ReadSymlinkRefused` or `WriteSymlinkRefused`; the single-file `io::Error` carries `SymlinkRefused` as its payload), without reading or writing what it names (`O_NOFOLLOW` on Unix, best effort elsewhere, re-checked before the write). Symlinked parent directories are followed under both (#812). | must |

### FR-027

- Old: | FR-027 | `parse_parallel_tapes(input, config)` SHALL chunk and limit the stream like `parse_parallel`, record the parser events of each chunk (recursive aliases linked, [[001-parse-validate/spec]] FR-038) and leave value building to the caller, which replays them with `TapeReader` and `load_documents`. WHEN any chunk fails THE SYSTEM SHALL record the whole stream again as one tape, so values, alias identity, error messages and positions equal a sequential load; the chunk-error rule of FR-023 and the divergences of FR-025 apply to the `Value` API only (#830). A tape stores its events in fixed-size segments, so a large document does not need one growing buffer (#840). Parse errors stay in the tapes; input size, document count, disallowed characters and thread-pool failures are returned at once. | must |
- New: | FR-027 | `parse_parallel_tapes(input, config)` SHALL chunk and limit the stream like `parse_parallel`, record the parser events of each chunk (recursive aliases linked, [[001-parse-validate/spec]] FR-038) and leave value building to the caller, which replays them with `TapeReader` and `load_documents`. WHEN any chunk fails THE SYSTEM SHALL record the whole stream again as one tape, so values, alias identity, error messages and positions equal a sequential load; the chunk-error rule of FR-023 and the divergences of FR-025 apply to the `Value` API only (#830). A tape may hold several consecutive chunks (`EventTape::append`), and `TapeReader` reads any tape source. A tape stores its events in fixed-size segments, so a large document does not need one growing buffer (#840). Parse errors stay in the tapes; input size, document count, disallowed characters and thread-pool failures are returned at once. | must |

### FR-028

- Old: | FR-028 | `plan_parallel_load(input, config)` SHALL return `ParallelPlan::Direct`, recording nothing, when the chunks would be read sequentially, and `ParallelPlan::Tapes` otherwise. Python `parse_parallel` uses it for inputs up to 64 KiB (larger inputs are always recorded, with the GIL released); Node.js `parseParallel` (synchronous) uses it for any size (#830). | should |
- New: | FR-028 | `load_parallel(input, config, direct, blocking, replay)` SHALL let a binding build host values on the calling thread while later chunks are still being recorded (#876, #854). It SHALL return `ParallelLoad::Direct`, recording nothing, only with `DirectLoad::Allowed` when nothing would run in parallel and the input has a chunk; `Loaded(T)` with what `replay` built; or `Failed(tapes)` when a chunk fails: the partial result is dropped (side effects of `replay` stay) and the whole stream is recorded again. `replay` SHALL be called at most once. Recording SHALL be bounded: at most `clamp(2 * workers, 8, 32)` batches and 256 KiB of input recorded and not yet replayed (a larger batch is recorded alone), a batch being consecutive chunks of at most 4 KiB together or one larger chunk, recorded into one tape. A sequential load, or a caller already on a rayon worker, records inline. Waiting runs inside `Blocking::run`; a recorder panic resumes on the caller and no task outlives the call. Python `parse_parallel` passes `DirectLoad::Allowed` for inputs up to 64 KiB and releases the GIL while parsing or waiting; synchronous Node.js `parseParallel` allows it for any size; `parseParallelAsync` still records every tape first. `plan_parallel_load` and `ParallelPlan` do not exist. | should |

### Entity `Error`

- Old: | `Error` | `Parse`, `Io`, `Decode`, `Format`, `EmptyDocument`, `Write`, `InputTooLarge`, `ThreadPool` (a document-limit failure is `Parse` with `LimitKind::Documents`). |
- New: | `Error` | Exhaustive enum: `Parse`, `Io`, `Decode`, `Format`, `Markdown` (feature `markdown`), `EmptyDocument`, `Write`, `ReadSymlinkRefused`, `WriteSymlinkRefused`, `HardLinkRefused` (refusals are not `Io`/`Write`; `kind()` and messages are unchanged, #868), `InputTooLarge`, `ThreadPool` (a document-limit failure is `Parse` with `LimitKind::Documents`). A downstream `match` must follow the enabled features. |

### Known deviations, item 18

- Old: | 9 | Aggregate memory (P3) | Memory is roughly threads x file size x parse budget; no global budget. | [NEEDS CLARIFICATION] Cap concurrent bytes in flight? |
- New: | 9 | Aggregate memory (P3) | Memory is roughly threads x file size x parse budget; no global budget. | [NEEDS CLARIFICATION] Cap concurrent bytes in flight? |
| 18 | Tape memory of parallel parsing (P3) | `load_parallel` bounds what is recorded ahead, but a single large document, `parseParallelAsync` and rare runs on macOS still peak far above a sequential load; no multiple of the sequential peak is guaranteed. | open, #889 |

## REMOVED

None.

## Deviations

- The window unit is a batch of chunks, not a chunk; inline mode records up to 256 KiB per `Blocking::run`; an mpsc channel per batch replaces the planned drop guard; a caller on a pool worker records inline (approver: architect).
- Batch size is 4 KiB, within the approved ceiling of 16 KiB (approver: architect, by that ceiling).
- The planned memory target of twice the sequential peak for `parse_parallel` is missed in rare runs and is not claimed (accepted by the user; remainder #889).
