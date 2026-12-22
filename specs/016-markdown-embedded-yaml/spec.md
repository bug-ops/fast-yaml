---
aliases:
  - Markdown embedded YAML
tags:
  - sdd
  - spec
  - cli
  - markdown
created: 2026-12-14
status: implemented
related:
  - "[[constitution]]"
  - "[[002-format/spec]]"
  - "[[003-lint/spec]]"
---

# Feature: YAML embedded in Markdown

> [!info] Basis
> Issue #769. Code: `fast-yaml-parallel/src/markdown.rs` (cargo feature `markdown`, `pulldown-cmark`), `fast-yaml-cli/src/markdown.rs`.

## 1. Goal and non-goals

Lint and format the YAML front matter and fenced YAML blocks of Markdown files, with positions of the Markdown file and every byte outside the blocks unchanged.

Non-goals: `--fix`/`--diff` on Markdown, the schema rule on blocks (user decision), blockquoted fences, a binding API.

## 2. Functional requirements

| ID | Requirement |
|----|-------------|
| FR-001 | WHEN `fy lint` or `fy format` gets `--markdown` THE SYSTEM SHALL read `.md` and `.markdown` files (any ASCII case), and stdin, as Markdown. Without the flag nothing changes. |
| FR-002 | With `--markdown`, discovery SHALL select Markdown files besides the YAML patterns. `--include` replaces the whole automatic selection; `--exclude` matches the path as for YAML files. |
| FR-003 | Front matter SHALL be a metadata block that starts at byte 0 (after a BOM), closed by `---` or `...`. A later `---` pair is a thematic break plus prose. |
| FR-004 | A fence SHALL be a block when its first info word is `yaml` or `yml` (ASCII case-insensitive), it has a real closing fence, and its opening line is prefixed by spaces only. Blockquoted or tab-prefixed fences, unclosed fences, empty blocks and empty front matter are skipped. CommonMark decides what is a fence (so one in an HTML comment is not, one in `<details>` after a blank line is). |
| FR-005 | Block text SHALL be cut from the source lines between the delimiters, removing up to the fence's indent from each line; `\n`, `\r\n` and `\r` are kept as written. |
| FR-006 | Lint SHALL treat each block as its own source with `document-start`, `document-end` and `schema` off; a `# yamllint disable-file` reaches only its block; a syntax error becomes a `syntax` diagnostic of that block and the other blocks are still linted; the diagnostic of a block over a raisable parser limit names the option that raises it ([[006-cli-contract/spec]] FR-022, #901). |
| FR-007 | Diagnostics, suggestions and line numbers inside messages SHALL be file positions: file line, column plus the stripped indent, and byte offset in the file with a BOM counted (unlike a YAML file, whose offsets exclude it) and CR counted. Rules see the de-indented text, so `line-length` does not count the block indent. |
| FR-008 | `max-diagnostics` SHALL cap the whole Markdown file, followed by one `diagnostic-limit` summary without per-severity counts. A syntax error in a block makes `fy lint` exit 2. |
| FR-009 | Format SHALL format each block with the formatter settings, re-indent it by the fence indent (blank lines stay empty) with the line ending of the opening line, and keep every other byte, the BOM included. A block already formatted, or formatted to nothing (for example comment-only), keeps its bytes. |
| FR-010 | WHEN a block cannot be parsed or written THE SYSTEM SHALL fail the whole file and write nothing: `in the YAML block at line N: ...`, with file positions. For a block with a line indented less than its fence, lines are file lines and columns refer to the unindented text. |
| FR-011 | Format SHALL re-read its output and refuse it (`formatting the YAML block at line N would change the Markdown structure`) unless it has the same blocks, holding exactly the formatted text, with byte-identical text between them. |
| FR-012 | A Markdown file without a block is clean and unchanged. |

## 3. Contracts

| Item | Preconditions | Postconditions | Errors |
|------|---------------|----------------|--------|
| `embedded_yaml(markdown)` | none | blocks in file order with `file_position` mapping | none |
| `format_embedded(markdown, format)` | `format` formats one YAML stream | only block contents change | `MarkdownError::{Block, Unstable}` |
| `lint_blocks(markdown, limit, lint_block)` (CLI library) | `lint_block` lints one source | diagnostics in file positions, at most `limit` plus one summary | non-parse `LintError` |
| `LintSource::starting_at_line(line)` | file line of the source's first line | messages that name lines use file lines | none |

## 4. Deviations from the plan

| Deviation | Approval |
|-----------|----------|
| `LintSource::starting_at_line` is new public linter API | team lead |
| `fast_yaml_parallel::Error::Markdown` is a new public variant | team lead |

## 5. See also

- [[006-cli-contract/spec]] - flag conflicts
- [[005-batch-parallel/spec]] - batch formatting
