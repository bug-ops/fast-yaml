---
aliases:
  - Comment preservation
tags:
  - sdd
  - spec
  - format
created: 2026-12-13
status: implemented
related:
  - "[[constitution]]"
  - "[[002-format/spec]]"
---

# Feature: Comment preservation and format style

> [!info] Basis
> Issues #764 and #768. Code: `fast-yaml-core` `streaming/{trivia,style}.rs` and `streaming/formatter/placement.rs`, linter `config/format_section.rs`. Extends [[002-format/spec]] on every surface that formats text (CLI, Rust, `format_files*`, `formatFiles*`).

## 1. Goal and non-goals

Formatting keeps what a maintainer wrote: comments, grouping blank lines and, on request, one quoting style, without ever losing a comment or changing data.

Non-goals: preserving flow style (except in `format-ignore` entries), column alignment of comments, comment support in `safe_dump` / `safeDump` (they emit data).

## 2. Functional requirements

| ID | Requirement |
|----|-------------|
| FR-001 | WHEN comment policy is `Keep` (default) THE SYSTEM SHALL write every comment of the input into the output: own-line comments before the node or at the end of the collection they belong to by column, trailing comments at the end of their line, a block scalar header comment on the header, directive comments on the directive line. |
| FR-002 | Comments inside a flow collection SHALL be placed next to the block entries it becomes; a second comment landing on one line goes on its own line. |
| FR-003 | WHEN a comment has no place THE SYSTEM SHALL fail with `EmitError::UnsupportedComment` (`cannot preserve the comment at <position>: <reason>`) and write nothing: inside a collection used as a mapping key, such as `? [a, b] # c` (`ExplicitKey`), inside the own text (block scalar header, or between properties and value) of a scalar key longer than 1024 characters (`LongKey`), around a `format-ignore` entry that cannot be kept (`FormatIgnore`), or any other case where a comment cannot be placed (`Unplaced`). |
| FR-004 | THE SYSTEM SHALL verify its own result: the number of comments written equals the number read, and when a comment or ignored entry was written the output parses to the same events (resolved scalars, anchors, tags) as the input; a mismatch is refused. |
| FR-005 | Formatting SHALL stay idempotent; shapes whose comments can move on a second pass are re-formatted until stable (at most three passes) and refused if still unstable. |
| FR-006 | WHEN policy is `Strip` (`--strip-comments`, `comments="strip"`) THE SYSTEM SHALL drop every comment. |
| FR-007 | Blank lines: `Single` (default) collapses each run to one, `Preserve` keeps runs, `Strip` removes them. No blank line is written at the start of a document or collection. |
| FR-008 | Quote style: `Preserve` (default), `Single`, `Double`. It changes only scalars that are already quoted; plain scalars are never quoted; a value that single quotes cannot hold stays double-quoted. |
| FR-009 | WHEN `# fy: format-ignore` is an own-line comment before a block entry (mapping entry or sequence item) or the document root THE SYSTEM SHALL copy that entry from the source, re-indented to its output column. |
| FR-010 | A `format-ignore` comment in any other place (trailing on a line, for example after `- `) SHALL be an ordinary comment with no warning. An own-line one inside a flow collection or a collection used as a key, or one whose entry cannot be copied without changing the data, SHALL fail with the `FormatIgnore` reason. |
| FR-011 | The config key `format` SHALL be a mapping with `quote-style` (`preserve`, `single`, `double`) and `blank-lines` (`0`, `1`, `preserve`); it is inherited through `extends` key by key; any other key or value fails the load (exit 1). |
| FR-012 | `fy format` SHALL take the `format` section from `--config`, or from the discovered config, and use defaults with `--no-config`; bare `fy` and the bindings use the default style (bindings expose only the comment policy). |

A comment next to a scalar explicit key is kept, not refused: `? a # c` is written as `a: # c`.

Known limitation: an own-line comment before an implicit-null explicit key (`?` with no key) moves below the key and the blank line before it is lost; data and comment are kept and the output is stable (#835).

## 3. Contracts

| Item | Preconditions | Postconditions | Errors |
|------|---------------|----------------|--------|
| `Emitter::format*` with `EmitterConfig` (`comments`, `style`) | valid YAML within limits | output has the same data and, with `Keep`, the same comments | `Parse`, `UnsupportedComment`; no partial output |

## 4. Deviations from the plan

| Deviation | Approval |
|-----------|----------|
| Directive comments stay on their directive line (the plan moved them before the block) | required by the acceptance test; no separate approval recorded |
| `format-ignore` applies only as described in FR-009/FR-010 (review suggestion G2 to report misplaced ones declined) | plan contract; accepted by the reviewer |
| A config that fails to load exits 1, not 2 (spec 003 FR-037) | pinned by acceptance tests |
| Node.js `formatFiles` got a third argument `FormatFilesOptions { comments }` | team lead |

## 5. Performance

Input without `#` and blank lines builds no reader and is not slower. Input with comments or blank lines was measured about 18-24% slower than the same input without them.
