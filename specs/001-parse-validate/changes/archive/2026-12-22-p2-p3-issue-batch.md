---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[001-parse-validate/spec]]"
---

# Delta: p2-p3-issue-batch (#879 #878 #881 #868 #880 #875 #856 #869 #876 #854)

## ADDED

None.

## MODIFIED

### FR-038

- Old: | FR-038 | `EventStream::linking_recursive_aliases()` (implies anchor sharing) SHALL let an alias to a collection still being defined pass through, so a consumer that builds host objects can make a cycle. Such an alias SHALL stay an error as a `<<` value or item (`ParseError::Syntax`, "still being defined") and as a `!!set` value (the set-value error); as a key it is a collection the consumer rejects. `fast_yaml_core::host_load::{EventSource, HostBuilder, load_documents}` is the shared loader that Python and Node.js build on. The CLI, the core `Value` loaders and the other event-stream modes SHALL keep rejecting recursive aliases (#830). | must |
- New: | FR-038 | `EventStream::linking_recursive_aliases()` (implies anchor sharing) SHALL let an alias to a collection still being defined pass through, so a consumer that builds host objects can make a cycle. Such an alias SHALL stay an error as a `<<` value or item (`ParseError::Syntax`, "still being defined") and as a `!!set` value (the set-value error); as a key it is a collection the consumer rejects. `fast_yaml_core::host_load::{EventSource, HostBuilder, load_documents}` is the shared loader that Python and Node.js build on. `HostBuilder` SHALL hand out one token type per container kind (`OpenSequence`, `OpenMapping`, `OpenSet`) from `open_sequence`/`open_mapping`/`open_set`, take it back in the matching `close_*`, and check entries with `check_mapping_pair` or `check_set_member`, so a binding cannot fill a container as the wrong kind (there is no `ContainerKind`, #869). `TapeReader` reads any iterator of tapes (`TapeReader::over`), and `EventTape::append` records further chunks, in input order and with their line offsets, onto a tape (`Default` is the empty tape): replaying it equals replaying one tape per chunk, an error's document index counts the documents already on the tape, and a failed tape records nothing more (#876). The CLI, the core `Value` loaders and the other event-stream modes SHALL keep rejecting recursive aliases (#830). | must |

### FR-043

- Old: | FR-043 | `ParseError` SHALL be `#[non_exhaustive]` with variants `Syntax`, `LimitExceeded`, `Merge`, `SetValue`, `Key`, each carrying `at: SourcePosition` (private `OneBased` line and column read with `line()` and `column()`; `Syntax` holds it in `SyntaxError`) and `document: DocumentIndex` (0-based, a type distinct from the 1-based position), SHALL expose `position()`, `reason()`, `document_index() -> DocumentIndex`, and `relocated(LineCount, DocumentCount)` SHALL shift a fragment error into whole-input coordinates (#621, #638). | must |
- New: | FR-043 | `ParseError` SHALL be an exhaustive enum (no `#[non_exhaustive]`, as `EmitError`, `LintError` and `ConfigFileError`; #868) with variants `Syntax`, `LimitExceeded`, `Merge`, `SetValue`, `Key`, each carrying `at: SourcePosition` (private `OneBased` line and column read with `line()` and `column()`; `Syntax` holds it in `SyntaxError`) and `document: DocumentIndex` (0-based, a type distinct from the 1-based position), SHALL expose `position()`, `reason()`, `document_index() -> DocumentIndex`, and `relocated(LineCount, DocumentCount)` SHALL shift a fragment error into whole-input coordinates (#621, #638). | must |

## REMOVED

None.

## Deviations

- `EventTape::append` and `Default` for `EventTape` are new public API beyond the plan (approver: architect).
