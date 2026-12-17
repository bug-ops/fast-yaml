---
tags:
  - sdd
  - delta
created: 2026-12-17
status: merged
related:
  - "[[009-limits-security/spec]]"
---

# Delta: batch-lint-and-bindings (#838 #839)

## ADDED

None.

## MODIFIED

### FR-007

- Old: WHEN a schema comes from a discovered config THE SYSTEM SHALL bound the total validation work and error memory of each file: at most 50,000,000 subschema applications, and for a file that does not match the schema at most 2,000,000 applications and an estimated 1 GiB of retained error bytes; over a bound the file gets one refusal diagnostic ([[014-schema-validation/spec]] FR-008, #832).
- New: WHEN a schema comes from a discovered config THE SYSTEM SHALL bound the total validation work and error memory: at most 50,000,000 subschema applications per file, and for a file that does not match the schema at most 2,000,000 applications per file and an estimated 1 GiB of retained error bytes per document; over a bound the file gets one refusal diagnostic ([[014-schema-validation/spec]] FR-008, #832, #839).

## REMOVED

None.

## Deviations

- Some pathological documents under a discovered schema are now refused (architect).
