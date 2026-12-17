---
tags:
  - sdd
  - delta
created: 2026-12-17
status: merged
related:
  - "[[001-parse-validate/spec]]"
---

# Delta: batch-lint-and-bindings (#844)

## ADDED

- **FR-057**: THE SYSTEM SHALL count documents by document events alone, in every loader (core, event tapes, parallel chunks, bindings): a stream that holds no document is zero documents, never one implicit null, and a lone `---` is one `null` document. `EventTape::is_empty` reports a tape that recorded no document; `EventSource::null_when_empty` and `EventTape::implicit_null` do not exist (#844).

## MODIFIED

### FR-011

- Old: WHEN the input is empty THE SYSTEM SHALL return no documents (`parse_all` -> `[]`, `parse_str` -> `None`) and `fy parse` SHALL report valid.
- New: WHEN a stream holds no document (empty, or only white space, comments, `...` markers or a byte order mark) THE SYSTEM SHALL return no documents (`parse_all` -> `[]`, `parse_str` -> `None`) and `fy parse` SHALL report valid.

### FR-055

- Old: `fy parse --stats` SHALL count keys and maximum depth over every document of the stream (keys summed, depth the deepest), including mappings and sequences nested inside mapping keys and set members.
- New: `fy parse --stats` SHALL count keys and maximum depth over every document of the stream (keys summed, depth the deepest), including mappings and sequences nested inside mapping keys and set members. WHEN the stream holds no document it SHALL print no statistics.

## REMOVED

None.

## Deviations

- The zero-documents rule also skips the schema rule and custom `DocumentRule`s for such streams (approved by the user; custom rules: consequence of the core rule).
- `EventTape::is_empty` added in place of the removed `implicit_null` (architect).
