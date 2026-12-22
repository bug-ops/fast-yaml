---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[006-cli-contract/spec]]"
---

# Delta: p2-p3-issue-batch (#879 #878 #881 #868 #880 #875 #856 #869 #876 #854)

## ADDED

None.

## MODIFIED

### FR-022

- Old: | FR-022 | THE SYSTEM SHALL emit errors as `error: <message>` followed by `  caused by[i] <cause>` lines and, when the failing limit can be raised, `  hint: raise with <flag>`. Hints exist for `--max-depth`, `--max-alias-bytes`, `--max-documents`, `--max-input-bytes` (or config key) and `--max-scan-ahead` (or config key). | must |
- New: | FR-022 | THE SYSTEM SHALL emit errors as `error: <message>` followed by `  caused by[i] <cause>` lines and, when the failing limit can be raised, `  hint: raise with <flag>`. Hints exist for `--max-depth`, `--max-alias-bytes`, `--max-documents`, `--max-input-bytes` (or config key) and `--max-scan-ahead` (or config key). A cause whose text is already contained in an earlier message SHALL be left out, in this format, in report diagnostics and in one-line stderr errors (#880). Errors are the exhaustive `fast_yaml_cli::error::CliError` (no `anyhow`); library functions return it and `format_error` and `RaiseHint::of` take `&CliError` (#868). | must |

### Entities

- Old: | `PathError`, `RaiseHint` | Discovery errors and limit hints rendered by `format_error`. |
- New: | `CliError`, `Doing`, `UsageError` | The one error type of the CLI, the step that failed and the unrunnable-command errors; some variants exist only with the `linter` feature. |
| `PathError`, `RaiseHint` | Discovery errors and limit hints rendered by `format_error`. |

### Known deviations, items 11 and 20

- Old: | 11 | Cause chain repeats text (P4, GAP-CLI-014) | `caused by[0]` and `[1]` are identical for I/O errors. | Dedupe in `format_error`. |
- New: | 11 | Cause chain repeats text (P4, GAP-CLI-014) | Resolved by #880 (FR-022): a single-file error names each cause once. Batch `format -i` write refusals and single-file read failures can still name the path twice (#887). | closed; #887 open |
| 20 | Missing raise hints (P4) | Batch `format` and limit errors inside a Markdown block print no `hint: raise with`. | open, #886 |

## REMOVED

None.

## Deviations

- A lost LSP `send` cause: "the client is gone" has no `caused by` line (`CliError::ClientGone`), as the plan states.
