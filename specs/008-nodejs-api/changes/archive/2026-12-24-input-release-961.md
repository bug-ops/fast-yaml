---
tags:
  - sdd
  - delta
created: 2026-12-24
status: merged
related:
  - "[[008-nodejs-api/spec]]"
---

# Delta: input-release (#961)

## ADDED

None.

## MODIFIED

### FR-011

- Old: | FR-011 | `parseParallel`/`parseParallelAsync` SHALL preserve document order, run on the shared per-process pool, honor `ParallelConfig` (`threadCount`: omitted is auto, `0` sequential, `1..=128` a fixed pool; `minChunkSize`, `maxInputBytes`, `maxDocuments`, limits) and fall back to sequential parsing for single documents. They SHALL equal `safeLoadAll` in values, alias identity and errors (messages carry no `failed to parse YAML: ` prefix); a stream with no document gives `[]` (FR-031), and a document holding other whitespace (NBSP, U+3000) is kept (#830). `parseParallel` builds objects while later chunks are still being recorded, with a bounded look-ahead; `parseParallelAsync` rejects its promise for a lone surrogate (FR-034) and records every tape first ([[005-batch-parallel/spec]] FR-028, #876, #854). | must |
- New: | FR-011 | `parseParallel`/`parseParallelAsync` SHALL preserve document order, run on the shared per-process pool, honor `ParallelConfig` (`threadCount`: omitted is auto, `0` sequential, `1..=128` a fixed pool; `minChunkSize`, `maxInputBytes`, `maxDocuments`, limits) and fall back to sequential parsing for single documents. They SHALL equal `safeLoadAll` in values, alias identity and errors (messages carry no `failed to parse YAML: ` prefix); a stream with no document gives `[]` (FR-031), and a document holding other whitespace (NBSP, U+3000) is kept (#830). `parseParallel` builds objects while later chunks are still being recorded, with a bounded look-ahead; `parseParallelAsync` rejects its promise for a lone surrogate (FR-034), records every tape first and releases its copy of the input before it builds objects ([[005-batch-parallel/spec]] FR-028, #876, #854, #961). | must |

## REMOVED

None.

## Deviations

None.
