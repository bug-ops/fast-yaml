---
tags:
  - sdd
  - delta
created: 2026-12-17
status: merged
related:
  - "[[013-lint-autofix/spec]]"
---

# Delta: batch-lint-and-bindings (#851 #852 #844)

## ADDED

- **FR-010**: WHEN `--fix` or `--diff` gets several files THE SYSTEM SHALL process them in parallel (`-j`), with stdout, stderr, exit code and file contents equal to `-j 1`, hard links included. A file too large for a worker's share of `--max-lint-nodes`, a file reachable under several names in the run and a file that cannot be identified SHALL be processed one at a time, in order; other files may run alongside (#852).
- **FR-011**: A non-empty file that holds no document SHALL count as one `null` in the data check of FR-002, so no fix pass empties a blank or comment-only file (#844).

## MODIFIED

### FR-003

- Old: Fixing SHALL stop after 10 passes, at most 100 000 fixes per pass, and report `safe fixes remain; run --fix again`. `max-diagnostics` does not limit what is fixed.
- New: One run SHALL apply every safe fix it can, with no per-pass cap on their number, in time linear in the input (#851). Fixing SHALL stop after 10 passes and, when safe fixes are left, report `safe fixes remain; run --fix again`. `max-diagnostics` does not limit what is fixed.

## REMOVED

None.

## Deviations

- Peak memory may be up to about 1.5x on some inputs (approved by the user).
