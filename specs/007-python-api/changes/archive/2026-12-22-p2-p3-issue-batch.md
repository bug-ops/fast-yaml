---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[007-python-api/spec]]"
---

# Delta: p2-p3-issue-batch (#879 #878 #881 #868 #880 #875 #856 #869 #876 #854)

## ADDED

None.

## MODIFIED

### FR-017

- Old: | FR-017 | `parse_parallel` SHALL preserve document order, honor `ParallelConfig` (`thread_count`: `None` auto, `0` sequential, `1..=128` a fixed pool on the shared per-process pool, out of range `ValueError` with `thread_count must be between 0 and 128, got N`; `min_chunk_size`, `max_input_bytes`, `max_documents`, limits; `max_chunk_size` and `auto_tune` no longer exist and raise `TypeError` as unknown keywords) and release the GIL while parsing (inputs above 64 KiB; smaller inputs that need no parallelism are loaded directly, [[005-batch-parallel/spec]] FR-028). It SHALL equal `safe_load_all` in values, alias identity, error messages and positions; its parse errors carry no `failed to parse YAML: ` prefix (#830). | must |
- New: | FR-017 | `parse_parallel` SHALL preserve document order, honor `ParallelConfig` (`thread_count`: `None` auto, `0` sequential, `1..=128` a fixed pool on the shared per-process pool, out of range `ValueError` with `thread_count must be between 0 and 128, got N`; `min_chunk_size`, `max_input_bytes`, `max_documents`, limits; `max_chunk_size` and `auto_tune` no longer exist and raise `TypeError` as unknown keywords) and release the GIL while parsing or waiting for recorded events; documents are built while later chunks are still being recorded, with a bounded look-ahead (inputs up to 64 KiB that need no parallelism are loaded directly, [[005-batch-parallel/spec]] FR-028, #876). It SHALL equal `safe_load_all` in values, alias identity, error messages and positions; its parse errors carry no `failed to parse YAML: ` prefix (#830). | must |

## REMOVED

None.

## Deviations

None.
