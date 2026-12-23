---
tags:
  - sdd
  - delta
created: 2026-12-23
status: merged
related:
  - "[[014-schema-validation/spec]]"
---

# Delta: p3-p4-issue-batch (#921 #922 #923 #925)

## ADDED

- | FR-009 | WHEN two different files of a schema (the root and its `$ref` targets) declare one resolved id (`$id`, or `id` in draft 4) for schemas that differ in content or effective draft THE SYSTEM SHALL refuse to load it (`SchemaError::Compile`, `id '<id>' is declared by both '<file>' and '<file>' with different schemas`, naming the smallest such id), for every schema, trusted or discovered, and before any other compile error. Ids are read under subschema keywords and where a `$ref` JSON pointer leads; the retrieval URI of a file counts as declared by it. Identical copies under one draft SHALL load, and one file served under several URIs is not a duplicate. IF the build fails and the files read again for this check exceed 4 MiB in total THEN THE SYSTEM SHALL report the build error without the check (#923). | must |
- Scenario for FR-009.
- Section 5 known limit: Copies of one id that differ only in key order are accepted as identical (FR-009): the pass or fail result is the same, but the text of messages that print the schema may differ between runs.
- Section 4 row: | Identical copies of a schema under one id and draft are accepted; only differing declarations are refused (#923) | user |

## MODIFIED

### Budget arithmetic: per-error constant

- Old: - The estimate is an upper bound on what the errors of one document retain (it assumes every application fails), not on the memory of the process. The 512-byte constant was measured with `jsonschema` 0.65 and has NOT been re-measured on 0.66.1 (needs re-measuring; `[NEEDS CLARIFICATION: re-measure the per-error constant on jsonschema 0.66.1]`). The pattern limits (512 MiB total, 256 MiB for an invalid file, 256 KiB dense DFA, word-boundary weight of at least 64) were calibrated on the OpenAPI fixture and about 13 real-schema patterns with regex 1.13 and jsonschema 0.66; re-run `budget_tests` on a bump of `regex`, `regex-automata` or `jsonschema`. The keyword weights of FR-008a were measured on `jsonschema` 0.66.1 (`tests/schema_scan_cost.rs`); re-measure on a bump.
- New: - The estimate is an upper bound on what the errors of one document retain (it assumes every application fails), not on the memory of the process. The 512-byte constant was measured on `jsonschema` 0.66.1: about 390 bytes of peak per kept error, up to 490 through a chain of 8 `$ref`s or under `unevaluated*` (a longer chain takes more, which the budget covers because each `$ref` is charged as an application); `tests/schema_error_memory.rs` fails when an error needs more (#921). The pattern limits (512 MiB total, 256 MiB for an invalid file, 256 KiB dense DFA, word-boundary weight of at least 64) were calibrated on the OpenAPI fixture and about 13 real-schema patterns with regex 1.13 and jsonschema 0.66; re-run `budget_tests` on a bump of `regex`, `regex-automata` or `jsonschema`. The keyword weights of FR-008a were measured on `jsonschema` 0.66.1 (`tests/schema_scan_cost.rs`); re-measure on a bump.

### Open items: unverified constant, version range, duplicate id

- Old: - The per-error memory constant (#921) is not re-measured on jsonschema 0.66.1, and the manifest accepts any 0.66.x although the budget models 0.66.1 (#922).
- New: - The manifest accepts any 0.66.x although the budget models 0.66.1: a lib test fails when the locked `jsonschema`, `jsonschema-regex`, `jsonschema-value` or `referencing` is another release (#922), but consumers of the published crate may still resolve a newer one.

### Open items: varying result

- Old: - The result of validation can vary between runs when two referenced files declare one id (#923).
- New: removed

### cross-feature-open-questions X-23

- Old: | X-23 | Work budget for discovered schemas | CLI, LSP | **Open.** #832 and #839 bound applications per file and retained bytes per document; #872/#873 add a total compiled-pattern memory bound (512 MiB) and a scan budget, which #879/#878/#881 extend to formats, length-dependent keywords, `unevaluated*` rescans and large word-boundary patterns ([[014-schema-validation/spec]] FR-005, FR-008a). Residual: bounded-backtracker memory is not statically bounded; #888 adds the visits, stack depth and member reads of marking walks, so the charge bounds counted work, not time; #893 and #894 add a charge for listing the errors of failing `anyOf`/`oneOf` and for member-name lookups, and the file budgets also count composing `allOf` member names, once per file; deep recursive unions are still refused (#895); limits calibrated on few schemas (regex 1.13, jsonschema 0.66); per-error 512-byte constant not re-measured on 0.66.1 (#921); the manifest accepts any 0.66.x (#922); two referenced files with one id give a varying result (#923); the scan cost test slows under load (#925). | #895, #921, #922, #923, #925; re-measure on dependency bumps. |
- New: | X-23 | Work budget for discovered schemas | CLI, LSP | **Open.** #832 and #839 bound applications per file and retained bytes per document; #872/#873 add a total compiled-pattern memory bound (512 MiB) and a scan budget, which #879/#878/#881 extend to formats, length-dependent keywords, `unevaluated*` rescans and large word-boundary patterns ([[014-schema-validation/spec]] FR-005, FR-008a). Residual: bounded-backtracker memory is not statically bounded; #888 adds the visits, stack depth and member reads of marking walks, so the charge bounds counted work, not time; #893 and #894 add a charge for listing the errors of failing `anyOf`/`oneOf` and for member-name lookups, and the file budgets also count composing `allOf` member names, once per file; deep recursive unions are still refused (#895); limits calibrated on few schemas (regex 1.13, jsonschema 0.66). | #895; re-measure on dependency bumps (a test pins the verified releases, [[014-schema-validation/spec]] section 5). |

## REMOVED

- The varying-result open item of section 5 (#923).

## Deviations

- Identical copies of one id under one draft are accepted (user decision, #923).
