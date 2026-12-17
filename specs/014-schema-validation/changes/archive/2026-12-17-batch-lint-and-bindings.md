---
tags:
  - sdd
  - delta
created: 2026-12-17
status: merged
related:
  - "[[014-schema-validation/spec]]"
---

# Delta: batch-lint-and-bindings (#839 #846)

## ADDED

None.

## MODIFIED

### FR-007

- Old: Violation messages are truncated to the diagnostic echo limit; findings obey inline directives and the diagnostic cap.
- New: Violation messages are truncated to the diagnostic echo limit and no more of a message than that is kept; the message of a `const` violation is formatted once per expected value and check (#846). Findings obey inline directives and the diagnostic cap.

### FR-008

- Old: For a schema of a **discovered** config THE SYSTEM SHALL check each file before listing errors, in this order, and report a refusal as one `schema` error at 1:1 (`schema validation refused: <reason> (discovered config); pass --config or --schema`): (a) more than 50,000,000 applications, refused without validating; (b) more than 2,000,000 applications, or (c) a retained-bytes estimate above 1 GiB, both refused only if a document does not match (checked without building errors), with `the file does not match the schema, and listing why needs more than N schema applications` or `N bytes of errors`. `--schema` and `--config` schemas are never refused (#832).
- New: For a schema of a **discovered** config THE SYSTEM SHALL check each file before listing errors, in this order, and report a refusal as one `schema` error at 1:1 (`schema validation refused: <reason> (discovered config); pass --config or --schema`): (a) more than 50,000,000 applications summed over the documents of the file, refused without validating; (b) more than 2,000,000 applications summed over the documents, or (c) a retained-bytes estimate above 1 GiB for any one document, both refused only if a document does not match (checked without building errors), with `the file does not match the schema, and listing why needs more than N schema applications` or `N bytes of errors`. A stream with no document is not validated. `--schema` and `--config` schemas are never refused (#832, #839).

## REMOVED

None.

## Deviations

- Applications sum over the file, bytes are the per-document maximum (architect).
- About 512 bytes per error are charged; some pathological documents are now refused (architect).
- `const` messages are cached per check (architect).
- Costs of several `propertyNames` schemas are summed (architect).
