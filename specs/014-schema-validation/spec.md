---
aliases:
  - Schema validation
tags:
  - sdd
  - spec
  - lint
created: 2026-12-13
status: implemented
related:
  - "[[constitution]]"
  - "[[003-lint/spec]]"
---

# Feature: JSON Schema validation

> [!info] Basis
> Issue #766. Code: linter `rules/schema.rs` and `rules/schema/cost.rs` (cargo feature `schema`), CLI `--schema`.

## 1. Goal and non-goals

Report where a YAML document breaks a local JSON Schema, with a source position, without letting an untrusted project read other files or stall the linter.

Non-goals: fetching schemas over the network, Kubernetes or OpenAPI awareness, a binding API (`schema` is not offered by Python or Node.js).

## 2. Functional requirements

| ID | Requirement |
|----|-------------|
| FR-001 | WHEN `--schema FILE` or the config key `rules.schema.path` (exactly that one option; relative to the declaring file; inherited through `extends`; the flag wins) is set THE SYSTEM SHALL validate every document and report each violation as an `error` with code `schema`, placed at the offending node or its nearest ancestor with a position. |
| FR-002 | The rule SHALL NOT be one of the 25 built-ins and reports nothing without a schema. |
| FR-003 | Schema files (root and each `$ref` target) SHALL be regular files of at most 4 MiB; `$ref` SHALL resolve only to files inside the schema's directory after symlinks, every other scheme is refused. This applies to all schemas. |
| FR-004 | A schema that cannot be read, is not JSON, does not compile or is refused SHALL fail the command (exit 1) before linting. |
| FR-005 | A schema named by a **discovered** config SHALL also be inside that config's directory, use only patterns of the linear-time `regex` engine (no look-around or backreferences; 1 MiB compiled size each), contain no `$dynamicRef` or `$recursiveRef`, and apply at most 10 000 subschemas to one value and 1 000 000 during the static check (`SchemaError::{Outside, Costly, Compile}`). |
| FR-006 | A schema named by `--schema` or `--config` is trusted: any location, backtracking regex bounded per match (1 000 000 steps), no cost check, so CPU time is not bounded. |
| FR-007 | Violation messages are truncated to the diagnostic echo limit; findings obey inline directives and the diagnostic cap. |
| FR-008 | For a schema of a **discovered** config THE SYSTEM SHALL check each file before listing errors, in this order, and report a refusal as one `schema` error at 1:1 (`schema validation refused: <reason> (discovered config); pass --config or --schema`): (a) more than 50,000,000 applications, refused without validating; (b) more than 2,000,000 applications, or (c) a retained-bytes estimate above 1 GiB, both refused only if a document does not match (checked without building errors), with `the file does not match the schema, and listing why needs more than N schema applications` or `N bytes of errors`. `--schema` and `--config` schemas are never refused (#832). | must |

Budget arithmetic:

- Applications = values x per-value cost. Values are each document, sequence item, mapping value and set member; mapping keys and set members count twice only when an applied subschema has `propertyNames`.
- Per-value cost is the widest weighted number of subschema applications to one value. A subschema weighs 1 plus its `required`, `dependentRequired` and `dependencies` names plus the node count of a non-string `enum` or `const`.
- Bytes = per-value cost x the sum over all values of `(64 + key bytes + text bytes) x depth + path bytes + longest`. A document root has depth 1; text bytes are the string, canonical big-integer or float spelling length, otherwise 0; path bytes add `2 x key + 1` per mapping or set step and 21 per sequence step; `longest` is the longest `pattern`, `required` name or `properties`/`patternProperties`/`dependentRequired`/`dependencies` key of an applied subschema (annotations and `enum`/`const` contents are excluded). Each term is doubled under `propertyNames`.
- The estimate is pessimistic: on real schemas it can be tens of times the true peak and refuse an invalid file that would fit (OpenAPI 3.0 from about 16k lines, #839).

## 3. Contracts

| Item | Preconditions | Postconditions | Errors |
|------|---------------|----------------|--------|
| `Schema::load(path)` / `SchemaFile::confined_to(dir).load()` | path of a JSON Schema | a compiled schema for `LintConfig::with_schema` | `SchemaError::{Read, Outside, Costly, Json, Compile}` |

## 4. Deviations from the plan

| Deviation | Approval |
|-----------|----------|
| Discovered schemas are confined to the config directory | team lead |
| Discovered schemas are refused for `$dynamicRef`, `$recursiveRef`, more than 10 000 applications per value, or patterns needing backtracking; this rejects some valid JSON Schemas | user |
| New direct dependency `referencing` | no separate approval recorded |
| A second refusal threshold (2,000,000 applications) and the retained-bytes bound, both for invalid files only, so such a file gets no schema diagnostics beyond the refusal | 2M: team lead; bytes bound: architect |

## 5. Open items

The retained-bytes estimate of FR-008 refuses some invalid files that would fit in memory (#839). Explicit schemas have no budget.
