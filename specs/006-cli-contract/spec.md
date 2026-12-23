---
aliases:
  - CLI contract
  - fy CLI
tags:
  - sdd
  - spec
  - cli
created: 2026-10-01
status: reverse-specified
related:
  - "[[constitution]]"
  - "[[005-batch-parallel/spec|Batch and parallel]]"
---

# Feature: `fy` CLI contract

> [!info] Metadata
> **Scope**: crate `fast-yaml-cli`, binary `fy`, cross-command behaviour (flags, input and output conventions, exit codes, channels, feature flags). Per-command semantics live in the parse, format, convert and lint specs; batch discovery lives in [[005-batch-parallel/spec|005]].
> **Baseline**: v0.9.0; verified with `target/debug/fy` builds as the changes landed. Reverse-specified from v0.6.6 (e5e6cfb), kept in sync through v0.7.0 and the v0.8.0 CLI changes (#632 `--no-pretty`, #629 skipped-file warnings, #624 escaped debug events, #692 glob symlinks, #703 `convert -i` binding), including #569/#575 (`lint -o`, closed pipes), #571 (`.yamllint`), #574 (`--max-documents`), #581 (`-j`), #611 (flag scoping), #628 (exit-code enum), #610 (`-j` range 0..=128) and the #821/#792/#822/#374/#764/#768/#789/#771/#805/#804/#765/#766/#767/#826/#786/#785 batch (and #831), then the later v0.9.0 changes (through #944).

## 1. Purpose and value

`fy` is the scriptable face of fast-yaml. Its value is a **predictable contract**: the same flag means the same thing everywhere, results go to stdout, diagnostics go to stderr, and exit codes let CI and shell scripts branch without parsing text. This spec fixes that contract so the subcommands (`parse`, `format`, `convert`, `lint`, `lsp`) behave as one tool.

### Out of scope (non-goals)

- Interactive prompts, a TUI, shell completion generation or a background daemon (`fy lsp` is a foreground stdio server, [[015-language-server/spec]]).
- Environment-variable configuration other than `NO_COLOR` and `RUST_LOG` (no `FY_*`).
- A `validate` subcommand (the validation command is `parse`).
- `fy lint -i` (rejected; rewriting is `fy lint --fix`, [[013-lint-autofix/spec]]).

## 2. User stories

### US-001: Validate YAML from a script (P1)
AS A script author I WANT a stable exit code and quiet success SO THAT I can branch on it.

```
GIVEN ok.yaml contains "a: 1"
WHEN  I run `fy parse ok.yaml`
THEN  stdout is "✓ YAML is valid" and the exit code is 0

GIVEN bad.yaml contains "k: [1"
WHEN  I run `fy parse bad.yaml`
THEN  stderr is
      error: Failed to parse YAML
        caused by[0] YAML syntax error: while parsing a flow sequence, expected ',' or ']' at line 2, column 1
AND   stdout is empty and the exit code is 1
```

### US-002: Pipe through stdin and stdout (P1)
AS A user I WANT filters to compose SO THAT `fy` fits in pipelines.

```
WHEN  I run `printf 'b:   1\n' | fy format`
THEN  stdout is "b: 1" and the exit code is 0
WHEN  I run `printf 'a:   1\n' | fy`        (no subcommand)
THEN  the input is formatted to stdout exactly as `fy format` does
WHEN  I run `echo '{"b":1,"a":[1,2]}' | fy convert yaml`
THEN  stdout is "a:\n  - 1\n  - 2\nb: 1"
```

### US-003: Gate CI on formatting (P1)
AS A CI author I WANT a distinct exit code for "would change" SO THAT a formatting check is not confused with a crash.

```
GIVEN d/a.yaml contains "b:   1\na: 2"
WHEN  I run `fy format -n d/a.yaml`
THEN  stderr shows "Completed: 1 file in <t>ms" and "  1 would change", and the exit code is 5
WHEN  the file is already formatted
THEN  the exit code is 0
```

### US-004: Lint with a severity-aware exit code (P1)
AS A CI author I WANT lint to fail only on errors SO THAT warnings do not break the build.

```
GIVEN w.yaml contains "a: yes\nb:  1" (two warnings: truthy, colons)
WHEN  I run `fy lint w.yaml`
THEN  stdout ends with "0 errors, 2 warnings" and the exit code is 0

GIVEN dup.yaml contains "a: 1\na: 2"
WHEN  I run `fy lint dup.yaml`
THEN  stdout shows "error[duplicate-key]: duplicate key 'a' (first defined at line 1)" and "1 errors, 0 warnings"
AND   the exit code is 2
WHEN  I add -q
THEN  warnings are hidden, errors are still printed, exit code unchanged
```

### US-005: Rewrite a file safely in place (P2)
AS A developer I WANT `-i` to replace a file atomically SO THAT a crash never leaves a half-written file.

```
GIVEN m.yaml contains "a:   1"
WHEN  I run `fy format -i m.yaml`
THEN  nothing is printed, m.yaml now reads "a: 1", exit code 0
WHEN  I run `echo 'a: 1' | fy format -i`
THEN  stderr is "error: --in-place (-i) requires a file argument", exit code 1
WHEN  I run `fy lint -i w.yaml`
THEN  clap rejects the unknown flag (`lint` has no `-i`; use `--fix`), exit code 2
```

### US-006: Bound resources from the command line (P2)
AS AN operator I WANT size flags SO THAT untrusted input cannot exhaust memory.

```
WHEN  I run `fy --max-input-bytes 3 parse ok.yaml`
THEN  stderr is
      error: Failed to read file: ok.yaml
        caused by[0] input size 5 bytes exceeds maximum allowed 3 bytes
        hint: raise with --max-input-bytes or the max-input-bytes config key
AND   the exit code is 1
WHEN  I run `fy parse --max-input-bytes 1.5MiB ok.yaml`
THEN  clap rejects the value (integer sizes only), exit code 2
```

### US-007: Machine-readable lint output (P2)
AS A CI author I WANT `--format github|sarif|parsable|json` SO THAT results integrate with annotations and code scanning (details in the lint spec).

```
WHEN  I run `fy lint --format github w.yaml`
THEN  stdout has `::warning file=<abs>/w.yaml,line=1,col=4,endLine=1,endColumn=7,title=truthy::found non-standard truthy value 'yes' (use true or false)`
```

## 3. Functional requirements

### 3.1 Invocation

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-001 | THE SYSTEM SHALL accept `fy [GLOBAL-OPTIONS] [SUBCOMMAND [OPTIONS] [ARGS]]` with subcommands `parse`, `format`, `convert`, `lint`, `lsp` (`lint` and `lsp` only with feature `linter`), plus clap's `help`. | must |
| FR-002 | WHEN no subcommand is given, THE SYSTEM SHALL format stdin to stdout with `CommentPolicy::Keep` and the default style (no config file is read). | must |
| FR-003 | WHEN an unknown subcommand is given (including `validate`), THE SYSTEM SHALL exit 2 with clap's message and a similar-subcommand tip. | must |
| FR-004 | THE SYSTEM SHALL print `fy <version>` for `-V/--version` and help for `-h/--help` and `fy help <sub>`, exit 0. | must |
| FR-005 | THE SYSTEM SHALL accept `--no-color`, `-q`, `-v`, `--max-input-bytes`, `--max-scan-ahead` before or after the subcommand (global flags). | must |
| FR-007 | THE SYSTEM SHALL accept the write flags `-o` (`format`, `convert`, `lint`) and `-i` (`format`, `convert`) only after the subcommand that declares them; anywhere else (`fy -o x`, `fy -o x lint`, `fy parse -o x`, `fy lint -i`) they are a usage error (exit 2), and `fy convert -i -o` conflicts. | must |
| FR-006 | WHEN both `--quiet` and `--verbose` are present anywhere in argv, THE SYSTEM SHALL exit 2 with `the argument '--quiet' cannot be used with '--verbose'`. | must |

### 3.2 Which flag applies to which command

| Flag | parse | format | convert | lint |
|------|-------|--------|---------|------|
| `-i/--in-place` | not accepted | rewrite (needs a file; atomic) | rewrite file | not accepted |
| `-o/--output FILE` | not accepted | single input or stdin: write there; conflicts with `-n` | write there | write the report there, atomically; refused when FILE is an input |
| `-q` | no output on success | hides summary unless a file failed | no effect | only error-severity diagnostics shown |
| `-v` | timing line on stderr | `using config file:` when one is discovered | no effect | `File:` and `Lint time:` on stderr (not with `--format json`) |
| `--no-color` | yes | yes | yes | yes |
| `--max-input-bytes` | yes | yes | yes | yes (overrides config key) |
| `--max-scan-ahead` | yes | yes | YAML input only | yes (overrides config key) |

The former top-level `-f/--format` is removed (usage error, exit 2). `-o` and `-i` belong to the subcommands that write.

### 3.3 Input and output conventions

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-010 | WHEN a command accepts a file and none is given, THE SYSTEM SHALL read stdin; invalid UTF-8 SHALL fail with `input is not valid UTF-8` (exit 1). | must |
| FR-011 | WHEN `-o` is `-`, `/dev/stdout` or `/dev/fd/1`, THE SYSTEM SHALL write to stdout; `/dev/stderr` or `/dev/fd/2` to stderr; `/dev/null` (`NUL` on Windows) SHALL discard the output without creating or replacing a file; any other value SHALL be written atomically via `write_atomic`. | must |
| FR-012 | WHEN `-i` is given without a single file argument (stdin input), THE SYSTEM SHALL fail with `--in-place (-i) requires a file argument` (exit 1). | must |
| FR-013 | WHEN `format -i` produces content identical to the file, THE SYSTEM SHALL NOT rewrite the file. | must |
| FR-014 | THE SYSTEM SHALL write command results (formatted YAML/JSON, `✓ YAML is valid`, `--stats`, lint reports) to stdout and errors, summaries, timing, discovery warnings and the `using config file:` notice (with `-v` only) to stderr. | must |
| FR-017 | WHEN `RUST_LOG` holds a valid `tracing` filter, THE SYSTEM SHALL print debug events (discovery skips, config file chosen, worker count, pool building, scan-ahead retry, sequential-vs-parallel choice) to stderr; WITHOUT `RUST_LOG` it SHALL print none, and an invalid filter SHALL print one warning and log nothing. Stdout is never affected. | should |
| FR-015 | WHEN `fy convert` runs, THE SYSTEM SHALL require `<TO>` = `yaml` or `json` (missing: exit 2) and SHALL accept `--pretty` (default) and `--no-pretty` for compact JSON, the last one given winning, and SHALL reject a value such as `--pretty=false` (#632); YAML input with several documents SHALL become a JSON array. | must |
| FR-016 | WHEN color is enabled (stderr is a TTY, `NO_COLOR` is unset, `--no-color` absent, feature `colors` on), THE SYSTEM SHALL color errors and lint output; the `NO_COLOR` variable with any value (even empty) SHALL disable it. | must |

### 3.4 Exit codes

| Code | Meaning | Produced by |
|------|---------|-------------|
| 0 | Success; nothing to change; lint found no error-severity diagnostic; empty `--stdin-files` list | all |
| 1 | Runtime failure: parse/format/convert failure, I/O (including a report or `parse` output that cannot be written), decode, size or conversion limit, config or schema load, discovery error, refused symlinked root or read-only target, `-i` misuse, single-file or stdin lint syntax or budget error, any failed file in a `format` batch, `lint --diff` with a change or failure, `lint --fix` with an unwritten file, `lsp` without `shutdown` | all |
| 2 | clap usage error (bad flag/value, conflicts, missing `<TO>`) **or** lint found at least one error-severity diagnostic **or** a lint batch (`--fix` included) had any unreadable/syntax-failing file | clap, lint |
| 5 | `format -n` and at least one file would change and none failed | format |

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-020 | THE SYSTEM SHALL use exit codes exactly as the table above states. | must |
| FR-021 | WHEN a batch contains failures and would-change files, THE SYSTEM SHALL prefer 1 over 5. | must |
| FR-022 | THE SYSTEM SHALL emit errors as `error: <message>` followed by `  caused by[i] <cause>` lines and, when the failing limit can be raised, `  hint: raise with <flag>`. Hints exist for `--max-depth`, `--max-alias-bytes`, `--max-documents`, `--max-input-bytes` (or config key) and `--max-scan-ahead` (or config key). A cause whose text is already contained in an earlier message SHALL be left out, in this format, in report diagnostics and in one-line stderr errors (#880). Errors are the exhaustive `fast_yaml_cli::error::CliError` (no `anyhow`); library functions return it and `format_error` and `RaiseHint::of` take `&CliError` (#868). A failed file SHALL be named once: `fast_yaml_cli::error::names_its_path` decides whether the message of a parallel error already names the file, and the path or the `Failed to read file:` headline is added only when it does not. A read I/O error (missing, unreadable or directory input) therefore prints `failed to read '<path>': ...` with no headline (#887). The hint also applies to batch `format` (appended as ` (hint)`) and to limit errors inside a Markdown block; a limit already at its maximum gives none (#886). Batch `lint --diff` (appended as ` (hint)`) and `lint --markdown` (appended to the `syntax` diagnostic of the block, in every report format) name it too (#901). WHEN a batch `lint --fix` cannot read a file THE SYSTEM SHALL report it once, from the lint pass, and exit 2 as plain `lint` does; a single file still exits 1 (#900). | must |
| FR-023 | WHEN stdout or stderr is closed by the reader THE SYSTEM SHALL NOT panic: `fy lint` stops writing silently and keeps the exit code of its diagnostics, and the final error printer ignores a closed stderr (exit 1 stays). | must |

### 3.5 Limit flags

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-030 | THE SYSTEM SHALL parse `--max-input-bytes` (1 to 1 GiB, default 100 MiB) and `--max-scan-ahead` (1 to 1 GiB, default 4 MiB) as `<digits>[KiB|MiB|GiB]` (case-sensitive suffix, integers only) into typed newtypes (`MaxInputBytes`, `MaxScanAhead`); out-of-range, fractional, negative or overflowing values SHALL be usage errors (exit 2). | must |
| FR-031 | THE SYSTEM SHALL also expose `--max-depth` (1 to 512, default 256) on parse, format, convert and lint, `--max-alias-bytes` (1 to 1 GiB, default 64 MiB) on parse, convert and lint, and `--max-documents` (1 to 10 000 000, default 100 000, plain integer) on parse, format, convert and lint. | must |
| FR-032 | WHEN a limit flag and a lint config key both set a limit, THE SYSTEM SHALL let the flag win. | must |

### 3.6 Cargo features

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-040 | THE SYSTEM SHALL ship features `colors` (default; without it output is never colored), `linter` (default; adds `lint`, config files and report formats), `arena` (default; core arena backend) and `all`. | must |
| FR-041 | THE SYSTEM SHALL compile with `--no-default-features` (a `parse`/`format`/`convert`-only binary); CI checks it with `cargo hack check --feature-powerset` so manifest lints are covered (#776, [[010-ci-tooling/spec]] FR-041). | should |
| FR-042 | THE SYSTEM SHALL render every file name it prints in human-readable output (text, `parsable` and `github` reports, batch error lines, `format` failure lines, `--verbose` headers, path errors, discovery warnings, `RUST_LOG` debug events and glob pattern errors, which use `EscapedText`) through `DisplayPath`, which escapes control characters (`\u{1b}`) without truncating, so a hostile file name cannot move the cursor, retitle the window or forge lines; JSON and SARIF keep the real name, which they escape as JSON strings and percent-encoded URIs. | must |
| FR-043 | WHEN `-o FILE` names the same file as an input (by canonical path, hard link or symlink) and `-i` is not set, THE SYSTEM SHALL refuse with `--output '...' is also an input file` and exit 1 for `lint`, `format` and `convert`, leaving the file intact, also for a Windows hard link (identity is `FileId` on every platform, #694); `-i` rewrites the input on purpose and `fy convert -i` SHALL be bound to the `FileId` of the file it read, so a file swapped in meanwhile fails with `TargetChanged` and stays untouched (#703). | must |
| FR-044 | THE SYSTEM SHALL accept `fy lint --max-diagnostics N` (positive integer; `0` and non-integers are a usage error) to cap the diagnostics shown per file, as [[003-lint/spec]] FR-076 defines; the help text says it is output only and the exit code is unaffected. | should |
| FR-045 | WHEN `format -i` writes a file with several hard links on Unix, THE SYSTEM SHALL refuse a file found by a directory walk or glob expansion (exit 1, `refused to write through N hard links` plus a hint to name the file as a path argument) and write through the links of a file given as a path argument or listed on stdin; a file that is both found and named is written through, whatever the argument order. Decision (#678): names given as arguments or on stdin (`--stdin-files`) count as explicit and keep writing through hard links, because the caller names each file and refusing would break piping a file list into `format -i --stdin-files`; the binding calls refuse hard links by default and have their own option ([[005-batch-parallel/spec]] FR-013, #812); write-through applies only to files the caller owns. Two explicit names of one file are written one after the other, not concurrently ([[005-batch-parallel/spec]] FR-009): on Unix names with the same `(device, inode)` (hard links, symlinks, spelling variants), on Windows names with the same `FileId` (hard links, symlinks, spelling variants; #694). Because the second name then finds the file formatted, a hard-link set reports one `Changed` and one `Unchanged` with `-i` but two files that would change with `-n`; the difference is accepted. | must |
| FR-046 | THE SYSTEM SHALL NOT remove a flag that takes no value from the position of a path: `--pretty`, `--no-pretty`, `--allow-duplicate-keys` and `--no-allow-duplicate-keys` are plain switches (clap `overrides_with` pairs; the last of a pair wins) and never consume the next argument as a value (#632); `fy format` has no `--width` (usage error, exit 2; output never wraps, #639). | must |
| FR-047 | WHEN `format -i`, `convert -i` or `-o` targets a read-only file (no owner write bit; Windows read-only attribute) THE SYSTEM SHALL report `refused: <path> is read-only`, leave it untouched and exit 1 (batch: the file counts as failed) (#772). | must |
| FR-048 | WHEN a directory argument or the literal base of a glob goes through a symlink THE SYSTEM SHALL fail with `refusing to search '<root>': '<link>' is a symbolic link; pass the directory it points to`, exit 1; there is no flag to opt out ([[009-limits-security/spec]] FR-033, #803). | must |
| FR-049 | WHEN `fy format` or bare `fy format` runs THE SYSTEM SHALL accept `--config FILE` / `--no-config` and otherwise discover `.fast-yaml.yaml` for the `format:` section; a config that fails to load exits 1 ([[002-format/spec]] FR-026). | must |
| FR-050 | THE SYSTEM SHALL accept `fy lint --fix` and `--diff` (mutually exclusive), `--schema FILE` and `--max-lint-nodes N` (positive integer). `--fix` with stdin input is a usage error (exit 2). | must |
| FR-051 | `fy lint --diff` SHALL write nothing to the inputs, print a unified diff and exit 1 if anything would change or a file failed or was refused, else 0; `--fix` SHALL exit with the code of the report that follows (0 or 2), or 1 if a file could not be written. | must |
| FR-052 | `fy lsp` SHALL exit 0 after `shutdown` then `exit`, and 1 on `exit` without `shutdown`, a closed input or a configuration that fails to load. | must |
| FR-053 | `fy lint` and `fy format` SHALL accept `--markdown` ([[016-markdown-embedded-yaml/spec]]); on `lint` it conflicts with `--fix` and `--diff` (usage error, exit 2). | should |

## 4. Key entities and types

| Entity | Description |
|--------|-------------|
| `Cli`, `Command`, `ResolvedCli` | clap derive structs; global flags live on `Cli`, and `Cli::validate` resolves them into `ResolvedCli` (verbosity decided), the only form commands see. |
| `ConfigSource` | `Explicit(path)`, `Disabled`, `Discover` for `fy lint` and `fy format`; `--config` and `--no-config` conflict in clap. |
| `ExitCode` | `Success=0`, `Failure=1` (any run-time failure: invalid YAML, I/O, configuration, discovery), `LintErrors=2`, `WouldChange=5`; codes 3 and 4 do not exist. |
| `Verbosity` | `Quiet`, `Normal`, `Verbose`, resolved from `-q/-v` after parsing. |
| `Target` | `Stdin`, `File`, `Batch` resolved from paths and flags. |
| `OutputTarget`, `WriteTarget`, `EditIntent`, `WriteMode` | Encode the `-o`/`-i` destination and the `-n` precedence for format as types, not booleans; `-n` wins over `-i` in `EditIntent::resolve`. |
| `InputSource`, `OutputWriter` | File or stdin input; stdout/stderr/atomic-file output. |
| `MaxInputBytes`, `MaxScanAhead`, `MaxDepth`, `MaxAliasBytes`, `Indent` | Range-checked newtypes from `fast-yaml-core::limits`. |
| `CliError`, `Doing`, `UsageError` | The one error type of the CLI, the step that failed and the unrunnable-command errors; some variants exist only with the `linter` feature. |
| `PathError`, `RaiseHint` | Discovery errors and limit hints rendered by `format_error`. |

## 5. Edge cases

| Scenario | Expected behaviour |
|----------|--------------------|
| `fy parse -` | `-` is a file name, not stdin: `failed to read '-': No such file or directory`, exit 1. |
| `fy parse -i ok.yaml` | Usage error (`unexpected argument '-i'`), exit 2. |
| `fy parse -o out.txt ok.yaml` | Usage error, exit 2; no file is created. |
| `fy -o out.txt lint w.yaml` | Usage error, exit 2: `-o` follows the subcommand. |
| `fy lint -o out.txt w.yaml` | Report written to `out.txt` (atomically), nothing on stdout (verified). |
| `fy lint -o w.yaml w.yaml` | `error: --output 'w.yaml' is also an input file; refusing to overwrite it`, exit 1, file untouched (verified). |
| `fy parse --max-documents 2 three.yaml` (3 documents) | `YAML resource limit exceeded at line 4, column 1: document count exceeds 2 (document 3)` + `hint: raise with --max-documents`, exit 1 (verified; same for format, convert, lint). |
| `fy lint DIR 2>&1 \| head -1` | No panic; exit code of the diagnostics. |
| `fy format -n -o x f.yaml` | Usage error: `--dry-run` cannot be used with `--output`, exit 2. |
| `fy format -i -n m.yaml` | `-n` wins; nothing written. |
| `fy convert json -i f.yaml` | Replaces `f.yaml` with JSON under the same name. |
| `fy convert json -i -o x f.yaml` | Usage error: `--in-place` cannot be used with `--output`, exit 2. |
| `fy format d/a.yaml` where a comment cannot be placed | `cannot preserve the comment at ...`, exit 1. |
| `fy lint --config nope.yml ok.yaml` | `failed to load config file 'nope.yml'`, exit 1. |
| `fy lint --max-line-length 0` | Usage error, exit 2: `must be between 1 and 4294967295, got 0`, the range the Node.js binding accepts. |
| `fy lint bad.yaml` (syntax error, single file) | `error: Failed to lint YAML ...`, exit 1; nothing on stdout, even with `--format json`. |
| Empty, comment-only, `...`-only or BOM-only input | `parse` succeeds (printing only the validity line) and `--stats` adds no statistics; `convert` fails with `Empty YAML document`, exit 1 ([[001-parse-validate/spec]] FR-057). |
| `~` or a lone `---` | One `null` document. |
| Config `ignore` matches the single linted file | File is not read, empty report, exit 0. |
| Discovered `.fast-yaml.yaml` | `using config file: <path>` printed to stderr only with `-v`; a `discovered config file` debug event under `RUST_LOG`. |

## 6. Success criteria

| ID | Metric | Target |
|----|--------|--------|
| SC-001 | Each exit code in 3.4 has an integration test | 100% of codes produced |
| SC-002 | Machine-readable stdout is never mixed with progress or summary text | 0 violations |
| SC-003 | Any rewrite leaves either the old or the new content, never a partial file | 100% |
| SC-004 | Every value-taking limit flag rejects out-of-range input at parse time | 100% |
| SC-005 | `fy --help` and `fy <sub> --help` describe every accepted flag and its effect | 100% |

## 7. Agent boundaries

### Always (without asking)
- Add or update an integration test in `crates/fast-yaml-cli/tests/` for every CLI behaviour change; update help text.
- Keep stdout for results and stderr for diagnostics.

### Ask first
- Any change to exit codes, flag names, defaults or the summary layout.
- Adding a global flag or an environment variable.

### Never
- Print results to stderr or progress to stdout.
- Write a target file non-atomically.
- Introduce booleans for mutually exclusive modes where an enum fits.

## 8. Open questions / Known deviations

| # | Topic | Observed (verified) | Question |
|---|-------|--------------------|----------|
| 1 | Lint syntax-error exit code (P1, GAP-CLI-017) | Single file/stdin: exit 1. The same file in a batch: exit 2. | [NEEDS CLARIFICATION] One code for all lint syntax errors (2, matching findings) or a separate code? **Proposed:** distinct codes for findings, syntax error and usage/IO, applied uniformly, one integration test per code. |
| 2 | Unused codes 3 and 4 (P2, GAP-CLI-018) | Resolved: the never-produced `IoError` and `InvalidArgs` are removed and `ParseError` is renamed `Failure` (#628); 2 is still shared by usage errors and lint findings. | closed |
| 3 | Top-level `-f/--format` (P2, GAP-CLI-001) | Resolved: removed. | closed |
| 4 | `-o` and `-i` ignored by `parse` (P2, GAP-CLI-005) | Resolved: write flags exist only on the subcommands that write; `-n` still beats `-i` in `format`. | closed |
| 5 | `-` is not stdin (P3, GAP-CLI-008) | `fy parse -` fails with ENOENT although `-o -` means stdout. | Accept `-` as stdin? |
| 6 | `--format json` lint hides syntax failures (P2, GAP-CLI-011) | Resolved: `json` prints a `syntax` diagnostic on stdout ([[003-lint/spec]] FR-035). | closed |
| 7 | `using config file:` always on stderr (P3, GAP-CLI-020) | Resolved: only with `-v`. | closed |
| 8 | Single-file text lint labels location `input:L:C` (P3, GAP-CLI-015) | Batch prints `<path>:` header; single file does not show the path. | Show the file name in single mode? **Proposed:** paths as given on the command line; file name in every format. |
| 9 | `-v` has no effect on `format`, README says it lists files (P3, GAP-CLI-004) | Verified: only the standard summary. | Implement per-file lines or fix docs. |
| 10 | Broken pipe (GAP-CLI-013, resolved by #591) | `fy lint`, `format`, `convert` and `parse` are quiet on a closed stdout or stderr (piped to `head -1`, or `>&-`) and keep the exit code the result implies (lint 2, `format --dry-run` 5); a real write error such as `-o /nonexistent/x` still exits 1. | closed |
| 11 | Cause chain repeats text (P4, GAP-CLI-014) | Resolved by #880 and #887 (FR-022): a failed file is named once and each cause once. Batch `lint --fix` reports an unreadable file once (#900). | closed |
| 20 | Missing raise hints (P4) | Resolved by #886 for batch and Markdown `format`. Batch `lint --diff` and `lint --markdown` print it since #901. | closed |
| 12 | Doc drift (P3, GAP-CLI-002/003/006/021) | Crate README synopsis, `skills/fast-yaml-cli/SKILL.md` (key sorting, `--indent` range, `convert -i` renaming, lint formats) disagree with behaviour. | Refresh docs from this spec. |
| 13 | Single explicit non-YAML file accepted (P4, GAP-CLI-026) | `fy format -n a.txt` works; in a batch it errors on include patterns. | Make consistent? |
| 15 | `.yamllint` target (P4) | `.yamllint` is a default target of `fy lint` only (also for hidden-file skipping); `fy format` skips it. It is linted as YAML, never read as configuration. | accept |
| 18 | Debug events print paths raw (P4, #624) | Resolved: discovery debug events and glob errors render paths and patterns through `DisplayPath` / `EscapedText`, so a newline in a name cannot forge a log line (FR-042). | closed |
| 19 | CLI config plumbing (P3, #643) | `lint` carries a dead formatter-indent branch, every subcommand carries a `FormatterConfig`, and several constructors take positional bools. | Remove the dead branch; scope the config to `format`; replace bools with enums (Principle 1). |

## 9. See also

- [[005-batch-parallel/spec|Batch and parallel processing]] - discovery, `-j`, summaries
- [[012-comment-preservation/spec]], [[013-lint-autofix/spec]], [[014-schema-validation/spec]], [[015-language-server/spec]]
- [[constitution]] - principles and spec map
