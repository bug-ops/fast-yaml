---
tags:
  - sdd
  - delta
created: 2026-12-25
status: merged
related:
  - "[[003-lint/spec]]"
---

# Delta: batch-large-cache (#836)

## ADDED

### FR-099

- A `fy lint` batch on macOS restarts itself once with `MallocLargeCache=0`, so a batch whose files are processed one at a time peaks at no more than 1.2x of one file, while smaller files that run alongside each other add up; a value already set is kept, a failed restart leaves the run going with the cache and `SIGPIPE` at its default, and a single-file run does not restart.

## MODIFIED

### D-39

- Old: accepted deviation, the batch peak budget of 1.2x a single file is exceeded with a raised node budget on the macOS default allocator.
- New: resolved, the budget holds on macOS through FR-099.

### Other specs

- [[cross-feature-open-questions]]: X-21 is met, with the measured figures.

## REMOVED

None.

## Deviations

None.
