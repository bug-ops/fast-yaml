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
| FR-005 | A schema named by a **discovered** config SHALL also be inside that config's directory, use only patterns of the linear-time `regex` engine (no look-around or backreferences; 1 MiB compiled size each), contain no `$dynamicRef` or `$recursiveRef`, and apply at most 10 000 subschemas to one value and 1 000 000 during the static check (`SchemaError::{Outside, Costly, Compile}`). Its patterns SHALL also fit a total compiled-pattern memory bound, refused as `SchemaError::Costly` at load: the estimate per pattern (the `$ref`'d files included) is 8 KiB + 2 x the regex-automata `meta::Regex` memory + 2 x the dense DFA memory, taken from the engine's own parse after the ECMA 262 translation of `jsonschema-regex` (a pattern the engine does not build costs 8 KiB; a `^X{m,n}$` over one character class builds no engine and costs the validator node only), and the sum is limited to 512 MiB. A pattern whose dense DFA exceeds 256 KiB, or whose Unicode word-boundary (`\b`, `\B`) NFA has more than 64 states, is refused as not searchable at a bounded rate; a Unicode word-boundary pattern within 64 states is accepted and its scanned bytes are weighted x64 (FR-008). |
| FR-006 | A schema named by `--schema` or `--config` is trusted: any location, backtracking regex bounded per match (1 000 000 steps), no cost check, so CPU time is not bounded. |
| FR-007 | Violation messages are truncated to the diagnostic echo limit and no more of a message than that is kept; the message of a `const` violation is formatted once per expected value and check (#846). Findings obey inline directives and the diagnostic cap. |
| FR-008 | For a schema of a **discovered** config THE SYSTEM SHALL check each file before listing errors, in this order, and report a refusal as one `schema` error at 1:1 (`schema validation refused: <reason> (discovered config); pass --config or --schema`): (a) more than 50,000,000 applications summed over the documents of the file, refused without validating; (b) more than 2,000,000 applications summed over the documents, or (c) a retained-bytes estimate above 1 GiB for any one document, both refused only if a document does not match (checked without building errors), with `the file does not match the schema, and listing why needs more than N schema applications` or `N bytes of errors`. A stream with no document is not validated. `--schema` and `--config` schemas are never refused (#832, #839). | must |
| FR-008a | The scan budget of FR-008 SHALL also charge the bytes that `pattern`, `patternProperties` and `propertyNames` patterns scan: for each string value and mapping key, its length x the weighted number of patterns applied to it (weight 1; 64 for a Unicode word-boundary pattern), summed over the file. More than 512 MiB refuses the file before validating; an invalid file is scanned a second time to list its errors, so it counts double and is refused above 256 MiB (`listing why needs more than 268435456 bytes scanned by patterns`) (#872, #873). | must |

Budget arithmetic:

- Each value is charged with the cost of the subschemas that can apply at its path, every combinator and `if` branch included; a value no subschema applies to costs 1. Values are each document, sequence item, mapping value and set member; a mapping key or set member is charged too only when `propertyNames` applies to it, and the costs of several `propertyNames` schemas are summed.
- The cost of a set of subschemas is its weighted number of applications: a subschema weighs 1 plus its `required`, `dependentRequired` and `dependencies` names plus the node count of a non-string `enum` or `const`.
- Applications are time for everything except patterns, and sum over the documents of the file; the time of patterns is bounded by the scanned-bytes budget of FR-008a, not by applications. Bytes are memory and are taken per document (the largest), because errors are dropped once a document is reported.
- Bytes of one document = sum over its values of `(64 + key bytes + text bytes) x (cost of the value and of its ancestors) + (512 + path bytes + longest) x cost of the value`, plus `(512 + 64 + key bytes + path bytes + longest) x cost of the key` under `propertyNames`. 512 is about what one error itself retains; text bytes are the string, canonical big-integer or float spelling length, otherwise 0; path bytes add `2 x key + 1` per mapping or set step and 21 per sequence step; `longest` is the longest `pattern` or property name of an applied subschema.
- The estimate is an upper bound on what the errors of one document retain (it assumes every application fails), not on the memory of the process. The 512-byte constant was measured with `jsonschema` 0.65 and has NOT been re-measured on 0.66.1 (needs re-measuring; `[NEEDS CLARIFICATION: re-measure the per-error constant on jsonschema 0.66.1]`). The pattern limits (512 MiB total, 256 MiB for an invalid file, 256 KiB dense DFA, 64 NFA states, weight 64) were calibrated on the OpenAPI fixture and about 13 real-schema patterns with regex 1.13 and jsonschema 0.66; re-run `budget_tests` on a bump of `regex`, `regex-automata` or `jsonschema`.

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
| Patterns are measured by the engine's own parse and dense DFA (new direct dependencies `regex-automata`, `jsonschema-regex`), and a pattern that is too large for a bounded-rate search is refused, so some valid schemas are rejected | user |
| Costs of several `propertyNames` schemas on one key are summed instead of taking the largest, so such a schema can cost more than before | architect |

## 5. Open items

Known limits of the pattern budget (X-23 stays open, [[cross-feature-open-questions]]):

- The memory of the bounded backtracker (visited set up to 256 KiB per pattern, proportional to the haystack) is not statically bounded; measured peaks stay under the bound in the tested families.
- `unevaluatedProperties` rescans (#878) and `format` and other length-dependent keywords (#879) are NOT charged to the scan budget.
- A Unicode word-boundary pattern whose NFA has more than 64 states (for example `^[\p{L}]+\b`) is refused whatever its real cost (#881). Length patterns such as `^.{1,256}$`, `^\S{1,255}$` and `^.{0,1024}$` are accepted: `jsonschema` checks the character count without building a regex, so they cost the 8 KiB validator node and scan at weight 1.
- The limits are calibrated on few real patterns (see Budget arithmetic); a Unicode word-boundary pattern within 64 states can still cost seconds per 256 MiB weighted.

Explicit schemas have no budget.
