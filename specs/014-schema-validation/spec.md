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

## 5. Open items

The cost bound is per value, so validation time still grows linearly with input size ([[cross-feature-open-questions]] X-23, #832).
