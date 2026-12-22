---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[006-cli-contract/spec]]"
---

# Delta: p2-p4-issue-batch (#893 #894 #896 #858 #898 #899 #901 #900 #871)

## ADDED

None.

## MODIFIED

### Exit code 2

- Old: | 2 | clap usage error (bad flag/value, conflicts, missing `<TO>`) **or** lint found at least one error-severity diagnostic **or** a lint batch had any unreadable/syntax-failing file | clap, lint |
- New: | 2 | clap usage error (bad flag/value, conflicts, missing `<TO>`) **or** lint found at least one error-severity diagnostic **or** a lint batch (`--fix` included) had any unreadable/syntax-failing file | clap, lint |

### FR-022

- Old: | FR-022 | THE SYSTEM SHALL emit errors as `error: <message>` followed by `  caused by[i] <cause>` lines and, when the failing limit can be raised, `  hint: raise with <flag>`. Hints exist for `--max-depth`, `--max-alias-bytes`, `--max-documents`, `--max-input-bytes` (or config key) and `--max-scan-ahead` (or config key). A cause whose text is already contained in an earlier message SHALL be left out, in this format, in report diagnostics and in one-line stderr errors (#880). Errors are the exhaustive `fast_yaml_cli::error::CliError` (no `anyhow`); library functions return it and `format_error` and `RaiseHint::of` take `&CliError` (#868). A failed file SHALL be named once: `fast_yaml_cli::error::names_its_path` decides whether the message of a parallel error already names the file, and the path or the `Failed to read file:` headline is added only when it does not. A read I/O error (missing, unreadable or directory input) therefore prints `failed to read '<path>': ...` with no headline (#887). The hint also applies to batch `format` (appended as ` (hint)`) and to limit errors inside a Markdown block; a limit already at its maximum gives none (#886). Batch `lint --diff` and `lint --markdown` still omit it (#901). | must |
- New: | FR-022 | THE SYSTEM SHALL emit errors as `error: <message>` followed by `  caused by[i] <cause>` lines and, when the failing limit can be raised, `  hint: raise with <flag>`. Hints exist for `--max-depth`, `--max-alias-bytes`, `--max-documents`, `--max-input-bytes` (or config key) and `--max-scan-ahead` (or config key). A cause whose text is already contained in an earlier message SHALL be left out, in this format, in report diagnostics and in one-line stderr errors (#880). Errors are the exhaustive `fast_yaml_cli::error::CliError` (no `anyhow`); library functions return it and `format_error` and `RaiseHint::of` take `&CliError` (#868). A failed file SHALL be named once: `fast_yaml_cli::error::names_its_path` decides whether the message of a parallel error already names the file, and the path or the `Failed to read file:` headline is added only when it does not. A read I/O error (missing, unreadable or directory input) therefore prints `failed to read '<path>': ...` with no headline (#887). The hint also applies to batch `format` (appended as ` (hint)`) and to limit errors inside a Markdown block; a limit already at its maximum gives none (#886). Batch `lint --diff` (appended as ` (hint)`) and `lint --markdown` (appended to the `syntax` diagnostic of the block, in every report format) name it too (#901). WHEN a batch `lint --fix` cannot read a file THE SYSTEM SHALL report it once, from the lint pass, and exit 2 as plain `lint` does; a single file still exits 1 (#900). | must |

### Open item 11

- Old: | 11 | Cause chain repeats text (P4, GAP-CLI-014) | Resolved by #880 and #887 (FR-022): a failed file is named once and each cause once. Batch `lint --fix` still prints the whole read error of an unreadable file twice (#900). | closed; open, #900 |
- New: | 11 | Cause chain repeats text (P4, GAP-CLI-014) | Resolved by #880 and #887 (FR-022): a failed file is named once and each cause once. Batch `lint --fix` reports an unreadable file once (#900). | closed |

### Open item 20

- Old: | 20 | Missing raise hints (P4) | Resolved by #886 for batch and Markdown `format`. Batch `lint --diff` and `lint --markdown` print none (#901). | closed; open, #901 |
- New: | 20 | Missing raise hints (P4) | Resolved by #886 for batch and Markdown `format`. Batch `lint --diff` and `lint --markdown` print it since #901. | closed |

## REMOVED

None.

## Deviations

- Batch `lint --fix` with an unreadable file now exits 2, not 1 (#900).
