---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[009-limits-security/spec]]"
---

# Delta: p2-p4-issue-batch (#893 #894 #896 #858 #898 #899 #901 #900 #871)

## ADDED

None.

## MODIFIED

### FR-007

- Old: | FR-007 | WHEN a schema comes from a discovered config THE SYSTEM SHALL bound the total validation work and error memory: at most 50,000,000 subschema applications per file, and for a file that does not match the schema at most 2,000,000 applications per file and an estimated 1 GiB of retained error bytes per document, and at most 512 MiB scanned by patterns, formats and other length-dependent checks (256 MiB for a file that does not match); over a bound the file gets one refusal diagnostic ([[014-schema-validation/spec]] FR-008, #832, #839). The charge bounds counted applications and marking visits, not time, and only for validity checks and valid documents (#893, #894; [[014-schema-validation/spec]] Budget arithmetic). | must |
- New: | FR-007 | WHEN a schema comes from a discovered config THE SYSTEM SHALL bound the total validation work and error memory: at most 50,000,000 subschema applications per file, and for a file that does not match the schema at most 2,000,000 applications per file, at most 25,000,000 applications and 256 MiB of scanned bytes to list its errors once, and an estimated 1 GiB of retained error bytes per document, and at most 512 MiB scanned by patterns, formats, other length-dependent checks and member-name lookups; over a bound the file gets one refusal diagnostic ([[014-schema-validation/spec]] FR-008, #832, #839). The file budgets also count composing `allOf` member names, once per file. The charge bounds counted work, not time (#893, #894; [[014-schema-validation/spec]] Budget arithmetic). | must |

## REMOVED

None.

## Deviations

None.
