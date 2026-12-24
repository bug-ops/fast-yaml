---
tags:
  - sdd
  - delta
created: 2026-12-24
status: merged
related:
  - "[[008-nodejs-api/spec]]"
---

# Delta: loader-memory (#970, #974, #976)

## ADDED

### FR-036

- | FR-036 | WHEN a loader closes a container that no `<<` can take any more ([[001-parse-validate/spec]] FR-058) THE SYSTEM SHALL drop what it keeps to merge it, and SHALL drop an inline merge source after its merge; anchored containers keep it for the whole load (#970). The handles made to set the elements, properties or members of a closed container SHALL be created in a handle scope of their own, closed with the container (#974). Values, alias identity and errors are unaffected, and no memory figure is contractual. Measured with release addons on 1,500 documents of 100 records, medians of interleaved runs of the pre-change and the changed build: macOS arm64 peak footprint, 31 runs, `parseParallelAsync` 254 to 213 MB and `parseParallel` 233 to 199 MB; Linux arm64 peak growth over the input, 15 runs, 147 to 98 MB and 133 to 73 MB. | must |

### Section 9

- | Memory of `parseParallelAsync` (#982) | #970 is closed; this is its remainder. Every tape is recorded before replay, so the tapes add to the peak of the replay. Rejected designs: replay in `resolve` from a bounded channel (blocks the event loop while the rayon pool is busy) and a dedicated producer outside the pool (loses `threadCount`). Untested: a producer that also records the chunks the pool has not started, and a builder that yields between callbacks. A new design keeps `threadCount` and parallel recording, and blocks the event loop no longer than today with a busy pool | open: #982 |

## MODIFIED

### GAP-NODE-024

- Old: | Test coverage (GAP-NODE-024) | Crate Rust unit tests are excluded from CI (`edge-cases.spec.ts` runs again, #819) | Run the crate unit tests? |
- New: | Test coverage (GAP-NODE-024) | Resolved by #976: `test:nodejs` runs the crate's Rust unit tests before `vitest` on every `Test NodeJS` leg ([[010-ci-tooling/spec]] FR-065); `edge-cases.spec.ts` runs again (#819) | closed |

### Other specs

- [[001-parse-validate/spec]]: FR-058 added (`HostBuilder::release_merge_source`).
- [[005-batch-parallel/spec]]: open question 18 records the #970 figures and the remainder #982.
- [[010-ci-tooling/spec]]: FR-065 added (`test:nodejs` runs the crate's unit tests); [[010-ci-tooling/plan]] follows it.

## REMOVED

None.

## Deviations

None.
