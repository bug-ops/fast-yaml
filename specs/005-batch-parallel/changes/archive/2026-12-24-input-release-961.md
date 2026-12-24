---
tags:
  - sdd
  - delta
created: 2026-12-24
status: merged
related:
  - "[[005-batch-parallel/spec]]"
---

# Delta: input-release (#961)

## ADDED

None.

## MODIFIED

### Item 18

- Old: | 18 | Tape memory of parallel parsing (P3) | Resolved in part by #889 (compact tape, sliced inline replay) and #898 (a chunk above 256 KiB is recorded ahead in slices; on macOS arm64 a large document among four small ones went from 2.69x to 1.04x of a sequential load). Measured on macOS arm64 against a sequential load of the same build, on record-shaped inputs: Python `parse_parallel` 1.06-1.18x (before #897), Node.js `parseParallelAsync` about 1.5-1.8x since #897 (2-2.4x before; 1.49x for one document of 150,000 records, 1.78x for 90,000 small documents); Linux was not measured and no multiple is a guarantee. The rare excess over 2x of many small documents on loaded macOS did not reproduce (#899: 230 pairs, max 1.16x); the test now takes the minimum of 3 runs. `parseParallelAsync` still records every tape before replay. #897 packed a tape record into 32 bytes; #948 replaced it with a byte code and records small documents in shared tapes, which lowered peak RSS growth over `safeLoadAll` on macOS arm64 from 1.55x to 1.17x (one document of 150,000 records), from 1.93x to 1.21x (1,500 documents of 100 records) and from 2.02x to 1.34x (90,000 small documents). The 1.1x of #948 is not reachable while every tape is held until replay. | #889, #897, #898, #899, #948 closed, rest tracked in #961 |
- New: | 18 | Tape memory of parallel parsing (P3) | Resolved in part by #889 (compact tape, sliced inline replay) and #898 (a chunk above 256 KiB is recorded ahead in slices; on macOS arm64 a large document among four small ones went from 2.69x to 1.04x of a sequential load). Measured on macOS arm64 against a sequential load of the same build, on record-shaped inputs: Python `parse_parallel` 1.06-1.18x (before #897), Node.js `parseParallelAsync` about 1.5-1.8x since #897 (2-2.4x before; 1.49x for one document of 150,000 records, 1.78x for 90,000 small documents); Linux was not measured and no multiple is a guarantee. The rare excess over 2x of many small documents on loaded macOS did not reproduce (#899: 230 pairs, max 1.16x); the test now takes the minimum of 3 runs. `parseParallelAsync` still records every tape before replay. #897 packed a tape record into 32 bytes; #948 replaced it with a byte code and records small documents in shared tapes, which lowered peak RSS growth over `safeLoadAll` on macOS arm64 from 1.55x to 1.17x (one document of 150,000 records), from 1.93x to 1.21x (1,500 documents of 100 records) and from 2.02x to 1.34x (90,000 small documents). #961 frees the input copy before replay. Measured before and after with one method (release addon, peak RSS growth around the call, fresh process per run, median of 7 interleaved runs, input built with `join` or read from a file; not comparable with the figures above): Linux arm64 1.08-1.36x to 1.05-1.35x, macOS arm64 1.09-1.39x to 1.10-1.38x; worst for 1,500 documents of 100 records built with `join`. Every tape is still recorded before replay. | #889, #897, #898, #899, #948, #961 closed; streaming tracked in #970 |

## REMOVED

None.

## Deviations

None.
