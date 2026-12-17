---
tags:
  - sdd
  - delta
created: 2026-12-17
status: merged
related:
  - "[[005-batch-parallel/spec]]"
---

# Delta: batch-lint-and-bindings (#844 #852 #853 #840)

## ADDED

None.

## MODIFIED

### FR-026

- Old: WHEN the input is empty, THE SYSTEM SHALL return zero documents; WHEN it is only a BOM, one null document.
- New: WHEN the input holds no document (empty, only a BOM, only white space, comments or `...`) THE SYSTEM SHALL return zero documents ([[001-parse-validate/spec]] FR-057).

### FR-027

- Old: `parse_parallel_tapes(input, config)` SHALL chunk and limit the stream like `parse_parallel`, record the parser events of each chunk (recursive aliases linked, [[001-parse-validate/spec]] FR-038) and leave value building to the caller, which replays them with `TapeReader` and `load_documents`. WHEN any chunk fails THE SYSTEM SHALL record the whole stream again as one tape, so values, alias identity, error messages and positions equal a sequential load; the chunk-error rule of FR-023 and the divergences of FR-025 apply to the `Value` API only (#830). Parse errors stay in the tapes; input size, document count, disallowed characters and thread-pool failures are returned at once.
- New: `parse_parallel_tapes(input, config)` SHALL chunk and limit the stream like `parse_parallel`, record the parser events of each chunk (recursive aliases linked, [[001-parse-validate/spec]] FR-038) and leave value building to the caller, which replays them with `TapeReader` and `load_documents`. WHEN any chunk fails THE SYSTEM SHALL record the whole stream again as one tape, so values, alias identity, error messages and positions equal a sequential load; the chunk-error rule of FR-023 and the divergences of FR-025 apply to the `Value` API only (#830). A tape stores its events in fixed-size segments, so a large document does not need one growing buffer (#840). Parse errors stay in the tapes; input size, document count, disallowed characters and thread-pool failures are returned at once.

## REMOVED

None.

## Deviations

None.
