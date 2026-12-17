---
tags:
  - sdd
  - delta
created: 2026-12-17
status: merged
related:
  - "[[006-cli-contract/spec]]"
---

# Delta: batch-lint-and-bindings (#844)

## ADDED

None.

## MODIFIED

No requirement rows; table entries changed:

- Old: Empty input, `~`, comment-only | `parse` succeeds.
- New: Empty, comment-only, `...`-only or BOM-only input | `parse` succeeds and `--stats` prints nothing; `convert` fails with `Empty YAML document`, exit 1 ([[001-parse-validate/spec]] FR-057).
- New: `~` or a lone `---` | One `null` document.

## REMOVED

None.

## Deviations

None.
