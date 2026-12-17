---
aliases:
  - fy lint --fix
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

# Feature: Lint autofix (`fy lint --fix` and `--diff`)

> [!info] Basis
> Issue #765. Code: linter `fix.rs`, CLI `commands/{fix,diff}.rs`.

## 1. Goal and non-goals

Apply the layout-only fixes the linter already knows, without changing any document's data.

Non-goals: fixes that change data or meaning, fixing through bindings or `fy lsp` (no code actions), re-formatting.

## 2. Functional requirements

| ID | Requirement |
|----|-------------|
| FR-001 | THE SYSTEM SHALL apply only suggestions marked `Applicability::Safe`. Rules that offer them: `trailing-whitespace`, `new-line-at-end-of-file`, `new-lines`, `empty-lines`, `document-start`, `document-end`, `comments`, and the spacing rules `braces`, `brackets`, `colons`, `commas`, `hyphens`. A header comment (column 1 of line 1, or of line 2 after such a line, e.g. `#cloud-config`) is reported but never fixed. |
| FR-002 | A pass SHALL be kept only if every document has the same value as before and no (code, severity) has more findings than before less those fixed; otherwise its rules are tried one at a time and the refused ones are reported (`warning: '<path>': fix rejected for <rule>`). Refused rules are retried once when no fix is left and something was applied since. |
| FR-003 | One run SHALL apply every safe fix it can, with no per-pass cap on their number, in time linear in the input (#851). Fixing SHALL stop after 10 passes and, when safe fixes are left, report `safe fixes remain; run --fix again`. `max-diagnostics` does not limit what is fixed. |
| FR-004 | `--fix` SHALL rewrite each file atomically under the hard-link policy of `format -i`, honouring `max-input-bytes`, inline directives, per-rule `ignore` and config `ignore`, then run the normal lint report on what is left. |
| FR-005 | `--fix` and `--diff` SHALL refuse a symlink named as an argument or listed on stdin (unlike `format -i`, which writes through it), report it and continue with the other files. |
| FR-006 | Both SHALL refuse an `-o` that names an input before anything is written. |
| FR-007 | `--diff` SHALL write no input and print a unified diff (3 context lines) to stdout or `-o`; it accepts stdin. `--fix` with stdin is a usage error (exit 2). The two flags conflict. |
| FR-008 | Exit codes: `--diff` 1 when anything would change or a file failed, else 0; `--fix` the report's code (0 or 2), 1 when a file could not be written ([[006-cli-contract/spec]] FR-051). |
| FR-009 | Inserted line breaks SHALL follow a CRLF file unless `new-lines` is converting them. |
| FR-010 | WHEN `--fix` or `--diff` gets several files THE SYSTEM SHALL process them in parallel (`-j`), with stdout, stderr, exit code and file contents equal to `-j 1`, hard links included. A file too large for a worker's share of `--max-lint-nodes`, a file reachable under several names in the run and a file that cannot be identified SHALL be processed one at a time, in order; other files may run alongside (#852). |
| FR-011 | A non-empty file that holds no document SHALL count as one `null` in the data check of FR-002, so no fix pass empties a blank or comment-only file (#844). |

## 3. Contracts

| Item | Preconditions | Postconditions | Errors |
|------|---------------|----------------|--------|
| `fix_source(linter, source, path)` | source within `max_input_bytes` | `Unchanged`, `Fixed { text, applied, changes, rejected_rules, incomplete }` or `Rejected`; the data is unchanged | `LintError` when the source cannot be linted |
| `apply_fixes(source, diagnostics)` | diagnostics reported for this source | text edits only, first of overlapping edits wins; no data check | `LintError` for invalid input |

## 4. Deviations from the plan

| Deviation | Approval |
|-----------|----------|
| Symlinks are refused, unlike `format -i` (the plan said parity) | required by a protected acceptance test |
| `Change`, `Edited`, `Fixed`, `DiagnosticSink` are public (the plan said crate-private; public rule traits require it); `fix_source` also takes the path | no separate approval recorded |
| `LintConfig` gained `min_severity` | architect |
| `check` replaced by `check_into` with `DiagnosticSink`; `MaxDiagnostics::truncate` removed | plan #804/#805 |
| Removing the per-pass cap may raise peak memory up to about 1.5x on some inputs (#851) | user |

## 5. Open items

Batch `--fix` and `--diff` do not name a non-UTF-8 file in their error, and `--diff` repeats the message (#857).
