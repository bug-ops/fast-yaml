---
aliases:
  - fy lsp
tags:
  - sdd
  - spec
  - lsp
created: 2026-12-13
status: implemented
related:
  - "[[constitution]]"
  - "[[003-lint/spec]]"
---

# Feature: Language server (`fy lsp`)

> [!info] Basis
> Issue #767. Code: CLI `commands/lsp.rs` (feature `linter`).

## 1. Goal and non-goals

Show `fy lint` diagnostics in an editor over the Language Server Protocol on stdio.

Non-goals: code actions, formatting, hover, completion, incremental sync, per-document config discovery.

## 2. Functional requirements

| ID | Requirement |
|----|-------------|
| FR-001 | THE SYSTEM SHALL announce full text document sync only and publish diagnostics (with the document version, source `fy`, the rule code) on open and change; closing a document publishes an empty list. |
| FR-002 | `file:` documents of this machine (empty or `localhost` authority) SHALL use the config found from the server's working directory, as `fy lint` does, including config `ignore`, per-rule `ignore` for saved paths and the schema; other documents use default settings with the default limits. A discovered schema is subject to the per-file budget ([[014-schema-validation/spec]] FR-008). |
| FR-003 | Positions SHALL be zero-based lines and UTF-16 columns, a byte order mark counted; lines end at `\n`, `\r\n` or `\r`. |
| FR-004 | A syntax error is one diagnostic; a buffer over `max-input-bytes`, an unusable reloaded schema or a panic while linting is one diagnostic at 0:0 for that document, and the server keeps running. |
| FR-005 | A schema file whose size or modification time changed SHALL be reloaded before the next publish; config files are read only at start. |
| FR-006 | Messages already sent SHALL be handled before publishing (10 ms drain, at most 256 messages), and pending diagnostics published before a request is answered. |
| FR-007 | Requests other than `shutdown` get `MethodNotFound`; requests after `shutdown` get `InvalidRequest`. |
| FR-008 | Exit 0 after `shutdown` and `exit`; 1 for `exit` without `shutdown`, closed input or a configuration that fails to load at start. |

## 3. Contracts

| Item | Preconditions | Postconditions | Errors |
|------|---------------|----------------|--------|
| `fy lsp` | a client that launches the server and speaks LSP over stdin/stdout; no flags of its own | one `publishDiagnostics` per changed document per batch | protocol or stream failure exits non-zero |

## 4. Deviations from the plan

The plan was silent on two points, now fixed behaviour: one config for all `file:` documents, taken from the working directory, and the 10 ms drain.
