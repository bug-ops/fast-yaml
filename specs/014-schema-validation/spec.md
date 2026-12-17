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
| FR-007 | Violation messages are truncated to the diagnostic echo limit and no more of a message than that is kept; the message of a `const` violation is formatted once per expected value and check (#846). Findings obey inline directives and the diagnostic cap. |
| FR-008 | For a schema of a **discovered** config THE SYSTEM SHALL check each file before listing errors, in this order, and report a refusal as one `schema` error at 1:1 (`schema validation refused: <reason> (discovered config); pass --config or --schema`): (a) more than 50,000,000 applications summed over the documents of the file, refused without validating; (b) more than 2,000,000 applications summed over the documents, or (c) a retained-bytes estimate above 1 GiB for any one document, both refused only if a document does not match (checked without building errors), with `the file does not match the schema, and listing why needs more than N schema applications` or `N bytes of errors`. A stream with no document is not validated. `--schema` and `--config` schemas are never refused (#832, #839). | must |

Budget arithmetic:

- Each value is charged with the cost of the subschemas that can apply at its path, every combinator and `if` branch included; a value no subschema applies to costs 1. Values are each document, sequence item, mapping value and set member; a mapping key or set member is charged too only when `propertyNames` applies to it, and the costs of several `propertyNames` schemas are summed.
- The cost of a set of subschemas is its weighted number of applications: a subschema weighs 1 plus its `required`, `dependentRequired` and `dependencies` names plus the node count of a non-string `enum` or `const`.
- Applications are time and sum over the documents of the file. Bytes are memory and are taken per document (the largest), because errors are dropped once a document is reported.
- Bytes of one document = sum over its values of `(64 + key bytes + text bytes) x (cost of the value and of its ancestors) + (512 + path bytes + longest) x cost of the value`, plus `(512 + 64 + key bytes + path bytes + longest) x cost of the key` under `propertyNames`. 512 is about what one error itself retains; text bytes are the string, canonical big-integer or float spelling length, otherwise 0; path bytes add `2 x key + 1` per mapping or set step and 21 per sequence step; `longest` is the longest `pattern` or property name of an applied subschema.
- The estimate is an upper bound on what the errors of one document retain (it assumes every application fails), not on the memory of the process. The 512-byte constant was measured with `jsonschema` 0.65 and needs re-measuring on a bump of that dependency.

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
| Applications are summed over the file while bytes are the largest document (the plan of #839 took the largest document for both) | architect |
| About 512 bytes per error are charged, so some pathological documents that were listed before are now refused | architect |
| `const` messages are cached for the duration of one check (#846) | architect |
| Costs of several `propertyNames` schemas on one key are summed instead of taking the largest, so such a schema can cost more than before | architect |

## 5. Open items

Explicit schemas have no budget.
