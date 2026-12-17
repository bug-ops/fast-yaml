---
tags:
  - sdd
  - delta
created: 2026-12-17
status: merged
related:
  - "[[004-convert/spec]]"
---

# Delta: batch-lint-and-bindings (#844)

## ADDED

None.

## MODIFIED

### FR-010

- Old: WHEN the input has no document THE SYSTEM SHALL fail with `Empty YAML document` and exit 1.
- New: WHEN the input has no document (empty, or only white space, comments, `...` markers or a byte order mark) THE SYSTEM SHALL fail with `Empty YAML document` and exit 1 (#844).

## REMOVED

None.

## Deviations

None.
