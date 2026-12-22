---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[009-limits-security/spec]]"
---

# Delta: p2-p3-issue-batch (#879 #878 #881 #868 #880 #875 #856 #869 #876 #854)

## ADDED

None.

## MODIFIED

### FR-007

- Old: | FR-007 | WHEN a schema comes from a discovered config THE SYSTEM SHALL bound the total validation work and error memory: at most 50,000,000 subschema applications per file, and for a file that does not match the schema at most 2,000,000 applications per file and an estimated 1 GiB of retained error bytes per document; over a bound the file gets one refusal diagnostic ([[014-schema-validation/spec]] FR-008, #832, #839). | must |
- New: | FR-007 | WHEN a schema comes from a discovered config THE SYSTEM SHALL bound the total validation work and error memory: at most 50,000,000 subschema applications per file, and for a file that does not match the schema at most 2,000,000 applications per file and an estimated 1 GiB of retained error bytes per document, and at most 512 MiB scanned by patterns, formats and other length-dependent checks (256 MiB for a file that does not match); over a bound the file gets one refusal diagnostic ([[014-schema-validation/spec]] FR-008, #832, #839). | must |

## REMOVED

None.

## Deviations

None.
