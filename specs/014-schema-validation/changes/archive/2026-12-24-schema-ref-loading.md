---
tags:
  - sdd
  - delta
created: 2026-12-24
status: merged
related:
  - "[[014-schema-validation/spec]]"
---

# Delta: schema-ref-loading (#962 #963 #964 #965)

## ADDED

- FR-003: a `$ref` in a `then` or `else` without `if` is not followed by the builds and the cost check (#965).
- FR-005: the pattern refusal of a schema that does not compile is the same on every run (#963).
- FR-011: unknown meta-schemas are ordered by file (#964); a malformed reference in a `then` or `else` without `if` that nothing selects is not the one reported (#965).
- FR-011: after a failed second build the files the resolver is missing are read and registered, up to 4 MiB and 16 rounds, so that several pointers into one file do not fail a valid schema (#962); the cost check of a discovered schema is retried with the files of the build.
- Scenario for FR-011: two pointers into one file.
- Section 5 known limits: pointer schemas over 4 MiB, a meta-schema behind a second pointer, a `then` or `else` without `if` after a failed first build, the failure named, an `$anchor` or `$id` behind a pointer (#971).

## REMOVED

- Section 5 item on two JSON pointers into one file, replaced by the narrower limits above and by #972.
