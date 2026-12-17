---
tags:
  - sdd
  - delta
created: 2026-12-17
status: merged
related:
  - "[[007-python-api/spec]]"
---

# Delta: batch-lint-and-bindings (#840 #841 #844)

## ADDED

- **FR-033**: WHEN a stream holds no document (empty, or only white space, comments, `...` markers or a byte order mark) THE SYSTEM SHALL return `None` from `safe_load` and `load` and no documents from `safe_load_all`, `load_all` and `parse_parallel`; a lone `---` is one `None` document (#844).
- **FR-034**: THE SYSTEM SHALL expose batch processing as the public module `fast_yaml.batch`, so documented examples import only public names (#841).

## MODIFIED

No requirement rows; table entries changed:

- Old: `fast_yaml._core.batch` | `process_files()`, `format_files()`, `format_files_in_place()`, `BatchConfig`, `BatchResult`, `FormatResult`, `FileError`, `FileErrorKind` (no public wrapper module; see open questions)
- Old: Comment-only source | `safe_load("# c")` returns `None`; `safe_load_all("# c")` yields one `None`
- Old: Public batch module (GAP-PY-008) | Only reachable via `fast_yaml._core.batch` (`dump_parallel` is exported since #833) | Add `fast_yaml.batch`? (#841)
- Old: Blank stream | `parse_parallel` and `safe_load_all` give `[None]` for a whitespace-only stream; Node.js gives `[]` | open, #844
- New: `fast_yaml.batch` | Public re-export of `fast_yaml._core.batch`: `process_files()`, `format_files()`, `format_files_in_place()`, `BatchConfig`, `BatchResult`, `FormatResult`, `FileError`, `FileErrorKind`
- New: FR-033 | WHEN a stream holds no document (empty, or only white space, comments, `...` markers or a byte order mark) THE SYSTEM SHALL return `None` from `safe_load` and `load` and no documents from `safe_load_all`, `load_all` and `parse_parallel`; a lone `---` is one `None` document (#844). | must
- New: FR-034 | THE SYSTEM SHALL expose batch processing as the public module `fast_yaml.batch`, so documented examples import only public names (#841). | must
- New: Comment-only source | `safe_load("# c")` returns `None`; `safe_load_all("# c")` yields nothing

## REMOVED

None.

## Deviations

None.
