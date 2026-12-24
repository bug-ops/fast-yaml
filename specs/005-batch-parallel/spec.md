---
aliases:
  - Batch and parallel processing
  - fast-yaml-parallel
tags:
  - sdd
  - spec
  - batch
  - parallel
created: 2026-10-01
status: reverse-specified
related:
  - "[[constitution]]"
  - "[[plan]]"
  - "[[006-cli-contract/spec|CLI contract]]"
---

# Feature: Batch and parallel processing

> [!info] Metadata
> **Scope**: crate `fast-yaml-parallel` (document-level and file-level parallelism) and the CLI batch layer (`fast-yaml-cli`: `discovery`, `invocation`, `format_batch`, `lint_batch`, `reporter`).
> **Baseline**: v0.9.0. Reverse-specified from v0.6.6 (e5e6cfb), kept in sync through v0.7.0 and the v0.8.0 changes (#671, #674, #684, #686, #713, #715: private `BatchResult`, `check_format`, `FileId` binding, `AtomicWriteError`, symlink-safe globs), including #581/#532 (`-j`, shared pool), #531 (no mmap), #366 and #587 (`write_atomic`), #577 (scan-ahead lane), #574 (document limit), #569 (`lint -o`) and #610 (typed `Workers`/`WorkerCount`), then #764, #826, #821 and the later v0.9.0 changes (through #944). Behaviour below was observed with `target/debug/fy` built from HEAD.

## 1. Purpose and value

Large repositories hold thousands of YAML files, and log or data dumps hold huge multi-document streams. This feature makes `fy format` and `fy lint` scale across cores and gives library users the same engine:

- **File level**: discover many files, process them concurrently, return per-file results and an aggregate.
- **Document level** (library only): split a multi-document stream at document boundaries and parse chunks concurrently, with output identical to sequential parsing.
- **Safety**: every file is bounded by the input-size limit, rewrites are atomic, and results are deterministic regardless of thread count.

### Out of scope (non-goals)

- Lint fixing in this layer beyond the shared in-place write path (`fy lint --fix`, [[013-lint-autofix/spec]]); `fy lint -i` is rejected.
- Parallel `fy parse` / `fy convert` (they take one input).
- Following symlinked directories during a walk, or path sandboxing in the CLI (callers own path trust; the library offers `BaseDir` for in-place targets, FR-014).
- Cross-process or distributed processing; watch mode; incremental caching.
- Preserving the Windows owner, SACL, integrity label and alternate data streams of rewritten files (extended attributes are preserved on Unix, ACLs on macOS and DACLs on Windows, see FR-008 and item 15).
- Serializing two concurrent `format_in_place` calls over overlapping files: the same-file grouping of FR-009 is per call.

## 2. User stories

### US-001: Preview formatting of a whole tree (P1)
AS A maintainer I WANT to see what `fy format` would change across a directory SO THAT I can gate CI without touching files.

```
GIVEN d/ holds a.yaml ("b:   1\na: 2\n"), sub/b.yml (clean), bad.yaml ("k: [1\n"), c.yaml ("# c\nz: 1\n"), t.txt
WHEN  I run `fy format -n d`
THEN  stderr shows "Completed: 4 files in <t>ms" then "1 unchanged", "2 would change", "1 failed"
AND   one `error: <abs path>/bad.yaml: YAML syntax error: ...` line follows
AND   no file is modified and the exit code is 1 (a failure outranks "would change")
```

```
GIVEN the same tree without bad.yaml
WHEN  I run `fy format -n d`
THEN  nothing is written, the summary lists "would change", exit code is 5
```

### US-002: Rewrite a tree in place (P1)
AS A developer I WANT `fy format -i dir` SO THAT all files are normalised at once.

```
GIVEN d2/ as above
WHEN  I run `fy format -i --strip-comments d2`
THEN  stderr shows "2 formatted", "1 unchanged", "1 failed"; a.yaml now reads "b: 1\na: 2\n"
AND   key order is preserved, failed files are left untouched, exit code is 1
```

```
WHEN  I run `fy format d` (no -i, no -n)
THEN  stderr is "error: use -i to format files in-place or --dry-run to preview changes" and exit code is 1
```

### US-003: Lint many files with ordered output (P1)
AS A CI author I WANT deterministic lint output for a batch SO THAT diffs between runs are meaningful.

```
GIVEN w.yaml (truthy + colons warnings), ok.yaml (clean), dup.yaml ("a: 1\na: 2\n")
WHEN  I run `fy lint -j 2 --format parsable w.yaml ok.yaml dup.yaml`
THEN  stdout lists dup.yaml before w.yaml (sorted by path), each line "<path>:<line>:<col>: [level] message (rule)"
AND   running again with -j 1 or -j 8 produces byte-identical stdout
AND   exit code is 2 because a diagnostic of severity error exists
```

### US-004: Select inputs flexibly (P2)
AS A user I WANT directories, globs, explicit files and stdin lists SO THAT I can target exactly what changed.

```
WHEN  I run `fy format -n 'd/*.yaml' --strip-comments`
THEN  the three matching files are processed (the unquoted glob also works when the shell expands it)
WHEN  I run `printf '# list\nok.yaml\n\nclean.yaml\n' | fy format -n --stdin-files`
THEN  both files are processed ("2 unchanged"); blank and `#` lines are ignored
WHEN  I run `fy format -n 'zz/*.yaml'`
THEN  error "glob pattern matched no files: 'zz/*.yaml'", exit 1
WHEN  I run `fy format -n d/a.yaml d/t.txt`
THEN  error "not matched by the include patterns (default: *.yaml, *.yml; see --include): 'd/t.txt'", exit 1
```

### US-005: Parse a huge multi-document stream in parallel from Rust (P2)
AS A library user I WANT `parse_parallel(text)` SO THAT large streams parse faster with the same result as `Parser::parse_all`.

```
GIVEN "---\nfoo: 1\n---\nbar: 2\n---\nbaz: 3"
WHEN  parse_parallel is called
THEN  it returns 3 documents in input order
```

### US-006: Build custom batch operations (P3)
AS A tool author I WANT `FileProcessor::process(paths, f)` SO THAT I can run my own per-file closure with the same reading, limits and result bookkeeping.

## 3. Functional requirements

### 3.1 File-level processing (library)

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-001 | WHEN `FileProcessor::parse_files`, `format_in_place` or `process` receives paths, THE SYSTEM SHALL return one `BatchResult` built from private counts (`unchanged`, `changed`, `duration`, `errors`; built only by `from_results` or `Default`, which gives the empty result) whose getters derive `succeeded() = unchanged + changed`, `failed() = errors().len()` and `total() = succeeded() + failed()`, so the invariants hold by construction (#697, breaking; `BatchResult::from_results` counts `Success` as unchanged); `FileProcessor::check_format` SHALL return the same `BatchResult` for a dry-run format (nothing written, `changed()` counts files whose output differs, real per-file durations) and `process` SHALL take `Fn(&Path, &str) -> Result<()>`; `format_files` SHALL instead return `Vec<(PathBuf, Result<FormatOutput>)>` in input order. | must |
| FR-002 | WHEN a file fails (I/O, decode, size, syntax, comment that cannot be placed, write), THE SYSTEM SHALL record it as `FileOutcome::Error` and continue with the other files. | must |
| FR-003 | WHEN reading a file (`read_file`), THE SYSTEM SHALL reject non-regular files (directory, FIFO, device) before opening and again on the opened file, check size against `Config::max_input_bytes` before reading, and cap the read at `max + 1` bytes so a growing file is still rejected. | must |
| FR-004 | THE SYSTEM SHALL read every file fully into an owned `String` (a snapshot; later changes are not observed). There is no memory map, no `mmap_threshold` and no `unsafe` outside the Windows-only `atomic::win_acl` module (`forbid(unsafe_code)` elsewhere). | must |
| FR-005 | WHEN a file starts with a UTF-16/UTF-32 BOM or is not valid UTF-8, THE SYSTEM SHALL fail it with `Error::Decode`. A UTF-8 BOM is accepted. | must |
| FR-006 | WHEN `format_files` / `format_in_place` is called with `CommentPolicy::Keep` (the default, a `fast-yaml-core` type) THE SYSTEM SHALL write comments back and fail a file whose comment has no place (error kind `Comments`), leaving it untouched; with `CommentPolicy::Strip` it SHALL drop comments. `Error::CommentsWouldBeStripped` and `Error::CommentScan` no longer exist. | must |
| FR-007 | WHEN `format_in_place` produces output identical to the file's content, THE SYSTEM SHALL NOT write the file and SHALL classify it `Unchanged`; WHEN different, it SHALL write via `write_atomic_bound`, bound to the `FileId` of the file that was read (a swapped file fails with `TargetChanged`, see [[009-limits-security/spec]] FR-032), and classify `Changed`. | must |
| FR-008 | WHEN `write_atomic` (or the streaming `AtomicFile`) replaces a file, THE SYSTEM SHALL write an `O_EXCL` temp file in the same directory, `fsync` it, give it the old owner and group (on `EPERM` keep the caller's and drop group/other bits so it is never more readable), copy the extended attributes of the replaced file on Unix (read from a handle bound to the inode resolved at create, opened `O_NOFOLLOW`, `O_NONBLOCK` and `O_NOCTTY`, applied after `fchown` and before the mode; an attribute is skipped when the file system does not support it, when setting it is denied for `com.apple.*` or `security.selinux`, or when the temp file already carries the same value) copy the ACL on macOS (replacing entries inherited from its directory), and give it the old permission bits, refuse a target without the owner write bit (on Windows, with the read-only attribute) with `AtomicWriteError::ReadOnly`, checked when the writer is created, leaving the file untouched (#772), rename it over the target and `fsync` the directory, resolve a symlink target to its real file, refuse dangling links and non-regular targets, leave no temp file on failure (once the copy steps have started, any failure goes through one cleanup that clears the temp file's ACL on macOS and removes it; when the removal itself fails the error is `AtomicWriteError::TempFileLeft`, carrying the original cause and the temp path, #705), emit a `tracing` debug event with path and error for every tolerated skip (#699), and on Windows open the old file with `FILE_FLAG_OPEN_REPARSE_POINT` and `FILE_FLAG_BACKUP_SEMANTICS` (a directory or symlink found there fails with `TargetChanged`), take its permissions, DACL and `Zone.Identifier` stream (at most 64 KiB) from that handle or its identity-checked path and apply the DACL to the replacement through a handle (`ReOpenFile` with `WRITE_DAC`, `SetSecurityInfo`). WHEN the target has several hard links, the caller owns it and the policy is `HardLinkPolicy::WriteInPlace`, `write_atomic` SHALL write it in place (opened `O_NOFOLLOW`, `O_NONBLOCK` and `O_NOCTTY`, inode identity re-checked, `O_NONBLOCK` cleared afterwards) so every link sees the content; with `HardLinkPolicy::Refuse` it SHALL fail with a `HardLinkRefused` payload and write nothing; every `io::Error` the writer builds itself SHALL carry a variant of the public `#[non_exhaustive] AtomicWriteError` (`TargetChanged`, `HardLinkRefused`, `NotRegular`, `DanglingSymlink`, `TempFile`, `ZoneIdentifierTooLarge`, `TempFileLeft`, `ReadOnly`) as its payload, reached through `io::Error::get_ref`; both concurrent-change paths (the check at resolve time and the re-check before the rename, bound or unbound) report `TargetChanged`, whose text is `<path> is not the file that was read; run the command again` (#695); `AtomicFile`, and a hard-linked target of another owner, SHALL use the rename, which breaks the link. A read-only file in a batch is counted as failed (#772). | must |
| FR-009 | WHEN the batch is small (fewer than 4 files, or under 1,000,000 bytes total and fewer than 10 files), THE SYSTEM SHALL process sequentially; otherwise it SHALL use rayon `par_iter`. WHEN `format_in_place` takes the parallel path, targets that name one file (same `FileId` on every platform, taken by `FileId::of_path`, which follows symlinks and so groups a link with its target; a target that cannot be identified stands alone; the ReFS index is not guaranteed unique, which can only cause serialization or a refusal, never data loss) SHALL run one after another on one worker, in input order, so two writers never race on one inode; the second name then usually finds the file `Unchanged`. The sequential decision for `process` and `parse_files` is unchanged: no file-system call for fewer than 4 files or `Workers::Sequential`. In `format_in_place` (#685): fewer than 4 targets run sequentially with no stat; 4 to 9 targets are stat-ed serially on the caller (one stat gives size and `FileId`) and run sequentially without a pool when the total is under 1,000,000 bytes, else on the pool; 10 or more targets skip the size probe and identify files inside the pool. | should |
| FR-010 | THE SYSTEM SHALL return per-file results in input order independent of worker count. | must |
| FR-011 | THE SYSTEM SHALL apply `Config::sequential_threshold` to `parse_parallel` only; the file-level APIs and the binding batch functions use the fixed cut-offs of FR-009 (fewer than `MIN_PARALLEL_ITEMS` = 4 files, or under 1,000,000 bytes and fewer than 10 files) and the bindings' `BatchConfig` has no `sequential_threshold` (#696). | must |
| FR-012 | THE SYSTEM SHALL let each `InPlaceTarget` state a `SymlinkPolicy` (`with_symlinks`): `Follow` (library default) reads and rewrites the link's target; `Refuse` fails a path that is itself a symlink (`Error::ReadSymlinkRefused` or `WriteSymlinkRefused`; the single-file `io::Error` carries `SymlinkRefused` as its payload), without reading or writing what it names (`O_NOFOLLOW` on Unix, best effort elsewhere, re-checked before the write). Symlinked parent directories are followed under both (#812). | must |
| FR-013 | The binding in-place writers (`format_files_in_place`, `formatFilesInPlace`) SHALL default to refusing hard-linked files (detected on Unix only) and symlinks, each with an explicit opt-in, and to keeping comments ([[007-python-api/spec]] FR-018, [[008-nodejs-api/spec]] FR-012) (#812, #764). | must |
| FR-014 | WHEN an `InPlaceTarget` has a `BaseDir` (`with_base_dir`; bindings `base_dir` / `baseDir`) THE SYSTEM SHALL refuse, before the read and again before the write, a path with a `..` component, a path outside the directory component by component (lexical, no case folding or link resolution: base `/tmp/x` refuses `/private/tmp/x/a.yaml`), a symlinked directory below it, and a followed final symlink that resolves outside it (`BaseDirRefused`). The directory and its ancestors may be links. The checks are stat-based, so a concurrent directory swap is not stopped. `BaseDir::new` fails for a missing path or a non-directory (#826). | must |
| FR-015 | `InPlaceTarget::rewrite` SHALL be the one in-place write path (read under the symlink policy and `BaseDir`, transform, atomic identity-bound write), used by `format -i` and `fy lint --fix`. | must |

### 3.2 Document-level parsing (library)

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-020 | WHEN `parse_parallel(_with_config)` receives text, THE SYSTEM SHALL normalise it (BOM, line endings), split at document boundaries (`---`, `...`, directives, block-scalar and quoting state aware), parse chunks concurrently and return documents in source order. | must |
| FR-021 | WHEN the input has one chunk, is small (`< sequential_threshold`, default 4096 bytes, and fewer than `MIN_PARALLEL_ITEMS` (4) chunks) or `workers == Workers::Sequential`, THE SYSTEM SHALL parse sequentially. | must |
| FR-022 | WHEN the input exceeds `Config::max_input_bytes` (default 100 MiB), THE SYSTEM SHALL return `Error::InputTooLarge`; WHEN it holds more than `ParseLimits::max_documents` (default 100,000; set through `Config::with_parse_limits`) documents, `Error::Parse` carrying `LimitKind::Documents`, positioned at the start of the first rejected document and checked before parsing. `Config::max_documents` and `Error::TooManyDocuments` no longer exist. File-level `parse_files` applies the same limit per file. | must |
| FR-023 | WHEN several chunks fail, THE SYSTEM SHALL report the error of the lowest-index chunk, with line marks relocated to the whole input and the document index in the message. | must |
| FR-024 | WHEN `workers = Workers::Fixed(n)` THE SYSTEM SHALL run on the process-wide cached pool (`shared_pool(n)`; `WorkerCount` is 1..=128, so a larger count cannot be built), building it on first use and replacing it only when a different count is requested (the old pool lives until its last user drops it); `Workers::Auto` SHALL use the global rayon pool, or a 128-thread shared pool when the global pool is larger, and `Workers::threads()` (also the scan-ahead lane share) SHALL report the count that actually runs. | should |
| FR-025 | THE SYSTEM SHALL produce the same values as `Parser::parse_all`, except for the documented divergences (block scalar at column 0 cut by `---`, error text/position for unterminated quoted/flow scalars). | must |
| FR-026 | WHEN the input holds no document (empty, only a BOM, only white space, comments or `...`) THE SYSTEM SHALL return zero documents ([[001-parse-validate/spec]] FR-057). | should |
| FR-027 | `parse_parallel_tapes(input, config)` SHALL chunk and limit the stream like `parse_parallel`, record the parser events of each chunk (recursive aliases linked, [[001-parse-validate/spec]] FR-038) and leave value building to the caller, which replays them with `TapeReader` and `load_documents`. WHEN any chunk fails THE SYSTEM SHALL record the whole stream again as one tape, so values, alias identity, error messages and positions equal a sequential load; the chunk-error rule of FR-023 and the divergences of FR-025 apply to the `Value` API only (#830). Consecutive chunks of at most 4 KiB together share one tape (`EventTape::append`), as in FR-028, and `TapeReader` reads any tape source (#948). A tape stores its events as a byte code (a head byte with kind and role, then variable-length line steps, columns and payload, typically about 5 bytes an event; anchors and tags are kept apart) and the scalar texts in a buffer, in bounded segments (a segment closes at 16 KiB of records or of text, and gives back its unused capacity), so a large document does not need one growing buffer (#840, #889, #948). Lines and columns are kept in 32 bits. `TapeRecorder` (`fast_yaml_core::events`) records one chunk slice by slice: `new(input, budget, lines)` takes the line breaks before the chunk and the stream's shared budget, `next_slice(bytes: NonZeroUsize)` returns a non-empty tape that exceeds `bytes` by at most one event, and `None` after the end or an error; the slices replayed in order equal `EventTape::record` of the chunk, including anchors, aliases and the document index of errors. A slice that continues a chunk keeps the chunk's document count. Parse errors stay in the tapes; input size, document count, disallowed characters and thread-pool failures are returned at once. | must |
| FR-028 | `load_parallel(input, config, direct, blocking, replay)` SHALL let a binding build host values on the calling thread while later chunks are still being recorded (#876, #854). It SHALL return `ParallelLoad::Direct`, recording nothing, only with `DirectLoad::Allowed` when nothing would run in parallel and the input has a chunk; `Loaded(T)` with what `replay` built; or `Failed(tapes)` when a chunk fails: the partial result is dropped (side effects of `replay` stay) and the whole stream is recorded again. `replay` SHALL be called at most once. Recording SHALL be bounded: at most `clamp(2 * workers, 8, 32)` batches and 256 KiB of input recorded and not yet replayed (a larger batch holds back later ones), a batch being consecutive chunks of at most 4 KiB together or one larger chunk. A batch of at most 256 KiB is recorded into one tape; a chunk larger than 256 KiB is recorded in slices of about 640 KiB of tape, so the replay of a large document starts while its rest is still being recorded (#948), both by inline replay (#889) and ahead of it on the pool, one slice ahead of the one being replayed, keeping its place and byte charge until its recorder ends (#898). No recording task blocks. `replay` MAY see the events end inside a document when a later part of the chunk fails to parse; its result is then dropped. A sequential load, or a caller already on a rayon worker, records inline. Waiting runs inside `Blocking::run`; a recorder panic resumes on the caller and no task outlives the call. Python `parse_parallel` passes `DirectLoad::Allowed` for inputs up to 64 KiB and releases the GIL while parsing or waiting; synchronous Node.js `parseParallel` allows it for any size; `parseParallelAsync` still records every tape first. `plan_parallel_load` and `ParallelPlan` do not exist. | should |
| FR-029 | With the `markdown` cargo feature (enabled by the CLI only), `Config::with_markdown(MarkdownFiles::Embedded)` SHALL make file formatting treat `.md`/`.markdown` files block by block; failures carry `Error::Markdown` ([[016-markdown-embedded-yaml/spec]], #769). | should |

### 3.3 Discovery and input selection (CLI)

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-040 | WHEN `format` or `lint` gets exactly one existing non-directory path and no batch flag (`--include`, `--exclude`, `-j N` with N>0, `--stdin-files`), THE SYSTEM SHALL run in single-file mode; WHEN no path is given, in stdin mode; otherwise in batch mode. | must |
| FR-041 | WHEN batch flags are given without any input, THE SYSTEM SHALL fail with a message naming `--jobs`, `--include`, `--exclude`. | must |
| FR-042 | WHEN a directory is walked, THE SYSTEM SHALL skip hidden entries (except `.yamllint` for `fy lint`, which also matches it by default; `fy format` never does), honour `.gitignore`/global/exclude files inside git work trees, NOT follow symlinks, recurse to depth 100 (depth 1 with `--no-recursive`) and match file names against `*.yaml`/`*.yml` case-insensitively; `--include` SHALL replace these defaults and match on the file name. | must |
| FR-043 | WHEN `--exclude` globs are given, THE SYSTEM SHALL match them (case-insensitive) against the path as given, with a leading `./` stripped; matching files SHALL be dropped silently. | must |
| FR-044 | WHEN an explicit file path is given in batch mode, THE SYSTEM SHALL require a regular file matching the include patterns, and SHALL follow a symlink to a regular file. | must |
| FR-045 | WHEN a path does not exist and contains `*` or `?`, THE SYSTEM SHALL expand it as a glob (max 100,000 matches, then a `Warning:` and truncation); zero matches SHALL fail with `glob pattern matched no files`. `[` alone is literal. Expansion walks from the pattern's literal base directory and, as FR-042 for a directory walk, SHALL NOT follow symlinks below the base: a symlink entry is never a match and is not descended into, at most 1,000,000 entries are visited (then a `Warning:` and truncation), so a symlink loop terminates and a link cannot expose a file outside the tree (#692). A base, or a directory argument, that goes through a symlink is refused ([[009-limits-security/spec]] FR-033, #803); a missing base ends as no match with no extra warning. `--no-recursive` does not limit glob expansion (the depth is the number of pattern components, or 100 with `**`). Intentional behavior change of the symlink-safe walk: a `..` component after a wildcard (`repo/*/../*.yaml`) matched before and never matches now, because the walk only descends and the relative path is matched component-wise. The relative path is built in one buffer reused across visited entries, so matching does not allocate per entry (#712). | must |
| FR-046 | WHEN `--stdin-files` is used, THE SYSTEM SHALL read one path per line, trim it, skip blank and `#` lines, and fail on a line over 4096 bytes, over 100,000 lines, a directory, a non-YAML file or a missing file, naming the line number. An empty list SHALL be a successful no-op. It SHALL conflict with positional paths (usage error, exit 2). | must |
| FR-047 | WHEN discovery finishes, THE SYSTEM SHALL de-duplicate by canonical path and report canonical absolute paths. | must |
| FR-048 | WHEN discovery yields no files, THE SYSTEM SHALL fail with `no YAML files found: every input was empty or filtered out by include/exclude patterns`, unless a config `ignore` removed files (lint) or the stdin list was empty. | must |
| FR-049a | WHEN a directory walk or glob expansion finds a file it cannot canonicalize or stat, THE SYSTEM SHALL skip it, print `Warning: skipped: <error>` on stderr (path escaped) and emit a debug event, and SHALL NOT change the exit code (#629). | must |
| FR-049 | WHEN a path is missing, a broken symlink, unreadable or invalid, THE SYSTEM SHALL fail with `path does not exist`, `broken symbolic link`, `permission denied` or `failed to read` naming the path, exit 1. | must |

### 3.4 CLI batch execution

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-060 | WHEN `format` runs in batch mode without `-i` or `-n`, THE SYSTEM SHALL fail before reading files (exit 1). `-n` SHALL win over `-i`; `-n` conflicts with `-o` (usage error, exit 2). | must |
| FR-061 | WHEN a `format` batch ends, THE SYSTEM SHALL print to stderr a blank line, `Completed: N file(s) in X.XXms` (the elapsed time of the run, also with `-n`), then one line each for non-zero counters among `formatted`, `unchanged`, `would change`, `failed`, then one `error: <path>: <message>` per failed file. `-q` SHALL suppress everything unless a file failed. | must |
| FR-062 | THE SYSTEM SHALL exit a `format` batch with 1 if any file failed, else 5 if `-n` and any file would change, else 0. | must |
| FR-063 | WHEN `lint` or `format` runs in batch mode, THE SYSTEM SHALL honour `-j N` by running on the shared pool with exactly N threads (`0` or unset is `Workers::Auto`: all cores, capped at 128; `N > 128` is a usage error), so at most N files are processed at once (the bindings read `0` as `Sequential`, the CLI as auto; outputs are identical), and `lint` SHALL render the report sorted by file path so output does not depend on scheduling. | must |
| FR-064 | WHEN a file cannot be read or has a syntax error in a lint batch, THE SYSTEM SHALL print `error: '<path>': <message>` to stderr, keep linting the rest and exit 2. | must |
| FR-065 | WHEN lint config contains `ignore` or `yaml-files`, THE SYSTEM SHALL apply them during lint discovery (explicitly named files that match `ignore` are skipped silently). | should |
| FR-066 | THE SYSTEM SHALL apply `--max-input-bytes`, `--max-scan-ahead` and `--max-documents` to every file of a batch. Without an explicit `--max-scan-ahead` (or config key) each file is parsed under the scaled limit and retried alone at the full one when rejected, as in [[009-limits-security/spec]] FR-019; the outcome of every file equals the single-file run. | must |
| FR-067 | WHEN `fy lint` writes to `-o FILE` THE SYSTEM SHALL stream the report into a temp file and replace FILE atomically, and SHALL refuse a FILE that is one of the inputs ([[003-lint/spec]] FR-050); a closed stdout or stderr SHALL NOT panic or change the exit code. | must |

## 4. Key entities and types

| Entity | Description |
|--------|-------------|
| `Config` (parallel) | Builder: `workers: Workers` (`Auto`, `Sequential`, `Fixed(WorkerCount)` with `WorkerCount` 1..=128), `max_input_bytes: MaxInputBytes`, `sequential_threshold` (4096; `parse_parallel` only), `parse_limits: ParseLimits` (document limit included), `scan_ahead: ScanAheadPolicy`, `key_domain: KeyDomain`. |
| `FileProcessor` | Owns `Config`; entry points `parse_files`, `format_files`, `format_in_place`, `check_format`, `process`. |
| `read_file`, `shared_pool`, `AtomicFile` | Bounded file read into a `String`; the process-wide rayon pool; streaming atomic writer behind `write_atomic`. |
| `ScanAheadPolicy`, `ScanAheadLane` | `Fixed(limit)` or `Scaled`; the lane gives the first-attempt limit and serializes full-limit retries. |
| `FileResult`, `FileOutcome` | `Success`, `Changed`, `Unchanged`, `Error` with per-file duration. |
| `FileId`, `TargetChanged`, `HardLinkPolicy`, `InPlaceTarget` | File identity (`FileId::of_path`, `read_file_identified`), the swap error, and the per-file hard-link policy and in-place target taken by `write_atomic` / `format_in_place`; `write_atomic_bound` binds a write to the identity read. |
| `SymlinkPolicy`, `SymlinkRefused` | Per-target symlink policy of in-place formatting and its refusal payload (FR-012) |
| `BatchResult` | Private counts with derived `total()`, `succeeded()`, `failed()`; getters `changed()`, `unchanged()`, `duration()`, `errors()`; built by `from_results(results, duration)` or `Default` (`new()` is removed). |
| `AtomicWriteError` | Public `#[non_exhaustive]` payload enum of every `io::Error` built by the atomic writer. |
| `FileId::of_path` | Single identity source for grouping and the output guard; follows symlinks. |
| `CommentPolicy` | `Keep` (default) or `Strip` (from `fast-yaml-core`). |
| `BaseDir`, `BaseDirRefused`, `BaseDirError` | Confinement of in-place targets to a directory (FR-014) |
| `FormatOutput` | `{ formatted: String, changed: bool }`. |
| `Error` | Exhaustive enum: `Parse`, `Io`, `Decode`, `Format`, `Markdown` (feature `markdown`), `EmptyDocument`, `Write`, `ReadSymlinkRefused`, `WriteSymlinkRefused`, `HardLinkRefused` (refusals are not `Io`/`Write`; `kind()` and messages are unchanged, #868), `InputTooLarge`, `ThreadPool` (a document-limit failure is `Parse` with `LimitKind::Documents`). A downstream `match` must follow the enabled features. |
| `DiscoveryConfig`, `FileDiscovery`, `Target` (CLI) | Include/exclude, depth, hidden, gitignore, symlink policy; input resolution into stdin / file / batch. |

## 5. Edge cases and error handling

| Scenario | Expected behaviour |
|----------|--------------------|
| `fy format -n -j 2 ok.yaml` | `-j` forces batch mode: summary printed, "1 unchanged", exit 0. |
| Directory of only non-YAML files or empty dir | `no YAML files found: ...`, exit 1. |
| Symlinked directory inside a walked tree | Not followed; if nothing else matches, `no YAML files found`. |
| Explicit symlink to a regular file | Processed. |
| Explicit broken symlink | `broken symbolic link: 'sl/broken.yaml'`, exit 1. |
| Same file passed twice | De-duplicated in the CLI; the library does not de-duplicate (callers must). |
| Empty file via `parse_files` | A zero-byte file is `Error::EmptyDocument`; a file that is only white space, comments, `...` or a BOM is a success. |
| File grows between size check and read | Rejected as too large: the read is capped at `max + 1` bytes. |
| `fy lint DIR 2>&1 \| head -1` | No panic, no message; exit code follows the diagnostics (2). |
| `fy format -i .` in a directory with `.yamllint` | `.yamllint` is not visited by format (it is a lint-only default target). |
| `fy lint -o a.yaml a.yaml` | Refused (exit 1), also through a symlink or hard link. |
| `fy format -i` on a hard-linked file the caller owns, named as a path argument or listed on stdin | Both names see the new content, link count unchanged; a hard link owned by another user is broken by the rename. |
| `fy format -i dir/` or a glob reaching a hard-linked file | That file is refused (`refused to write through N hard links`, with a hint to name the file as a path argument), left intact, and the run fails; other files are still formatted. |
| `fy format -i dir/ dir/linked.yaml` (either order) | The explicit sighting wins, so the file is written through its links. Files are de-duplicated by canonical path, not inode: with `dir/a.yaml` and `../other/link.yaml` as two links of one inode, `fy format -i dir/ ../other/link.yaml` writes the named link through and refuses the walked sibling, so the run fails. |
| Panic in a worker (lint batch) | Re-raised after the pool scope joins; no partial report is printed. |
| Mixed failures and would-change | Exit 1. |
| `--exclude 'sub/**'` for argument `d` | Matches nothing (path-as-given semantics); use `**/sub/**`. |

## 6. Success criteria

| ID | Metric | Target |
|----|--------|--------|
| SC-001 | Output of `fy lint` over a fixed corpus is byte-identical for `-j 1`, `-j 2`, `-j 8` | 100% |
| SC-002 | `parse_parallel` equals `Parser::parse_all` on the corpus in `tests/parse_all_parity.rs` (modulo FR-025 divergences) | 100% |
| SC-003 | A failed file never prevents other files from being processed or reported | 100% |
| SC-004 | `format -i` never leaves a partially written or temp file on failure | 0 leftovers |
| SC-005 | Files over `--max-input-bytes` are rejected without reading more than limit + 1 bytes | always |
| SC-006 | Batch exit code follows FR-062 / FR-064 in every mode | 100% |

## 7. Agent boundaries

### Always (without asking)
- Run `cargo nextest run -p fast-yaml-parallel -p fast-yaml-cli` after changes; keep result ordering deterministic.
- Route every file write through `write_atomic`.

### Ask first
- Changing discovery defaults (hidden files, gitignore, symlink policy, exclude semantics).
- Changing exit codes or the summary layout (scripts parse them).
- Adding a dependency to `fast-yaml-parallel`.

### Never
- Write files directly (non-atomic) or follow symlinked directories silently.
- Weaken the input-size or document-count checks.
- Print machine-readable output to stderr or progress to stdout.

## 8. Open questions / Known deviations

| # | Topic | Observed (verified) | Question |
|---|-------|--------------------|----------|
| 3 | `key_domain` not applied by `FileProcessor` (P3, GAP-PARALLEL-003) | File-level APIs only validate files, so `Config::with_key_domain` has no effect on them; the document limit is applied (via `ParseLimits`, and via the `EmitterConfig` limits for `format_*`). | Document as document-level only. |
| 4 | CLI never uses `parse_parallel` (P3, GAP-PARALLEL-006) | A single huge multi-document file is processed on one thread by `fy`. | Intentional? Bindings do use it. |
| 5 | `--exclude` semantics (P3, GAP-CLI-016) | Matched against the path as given, not relative to the walk root; directories are not matched by name. | [NEEDS CLARIFICATION] Switch to gitignore-style matching relative to each root? |
| 6 | `format` ignores config `ignore`/`yaml-files` (P4, GAP-CLI-027) | Only lint applies them. | Should format honour `.fast-yaml.yaml`? |
| 7 | Empty-file semantics differ (P4, GAP-PARALLEL-005) | `parse_parallel` gives 0 documents for every stream without a document (#844); `parse_files` still rejects a zero-byte file with `EmptyDocument` and accepts the others. | Unify or document as intentional. |
| 9 | Aggregate memory (P3) | Memory is roughly threads x file size x parse budget; no global budget. | [NEEDS CLARIFICATION] Cap concurrent bytes in flight? |
| 18 | Tape memory of parallel parsing (P3) | Resolved in part by #889 (compact tape, sliced inline replay) and #898 (a chunk above 256 KiB is recorded ahead in slices; on macOS arm64 a large document among four small ones went from 2.69x to 1.04x of a sequential load). Measured on macOS arm64 against a sequential load of the same build, on record-shaped inputs: Python `parse_parallel` 1.06-1.18x (before #897), Node.js `parseParallelAsync` about 1.5-1.8x since #897 (2-2.4x before; 1.49x for one document of 150,000 records, 1.78x for 90,000 small documents); Linux was not measured and no multiple is a guarantee. The rare excess over 2x of many small documents on loaded macOS did not reproduce (#899: 230 pairs, max 1.16x); the test now takes the minimum of 3 runs. `parseParallelAsync` still records every tape before replay. #897 packed a tape record into 32 bytes; #948 replaced it with a byte code and records small documents in shared tapes, which lowered peak RSS growth over `safeLoadAll` on macOS arm64 from 1.55x to 1.17x (one document of 150,000 records), from 1.93x to 1.21x (1,500 documents of 100 records) and from 2.02x to 1.34x (90,000 small documents). #961 frees the input copy before replay. Measured before and after with one method (release addon, peak RSS growth around the call, fresh process per run, median of 7 interleaved runs, input built with `join` or read from a file; not comparable with the figures above): Linux arm64 1.08-1.36x to 1.05-1.35x, macOS arm64 1.09-1.39x to 1.10-1.38x; worst for 1,500 documents of 100 records built with `join`. #970 lowered what every Node.js loader holds while it builds objects ([[008-nodejs-api/spec]] FR-036), not the tapes: for 1,500 documents of 100 records the median peak of `parseParallelAsync` went from 254 to 213 MB on macOS arm64 (peak footprint, 31 interleaved runs per build; single runs vary by about 25 MB, medians of other series by about 7 MB) and its median growth over the input from 147 to 98 MB on Linux arm64 (15 interleaved runs). Every tape is still recorded before replay; this remainder of #970 is tracked in #982. | #889, #897, #898, #899, #948, #961, #970 closed; remainder #982 |
| 10 | `-o` with batch `-i` (P3, GAP-CLI-007) | Resolved: `fy format -i -o x.yaml ...` is a usage error (exit 2) and writes nothing. | closed |
| 11 | Fuzz/proptest gap (P3, GAP-PARALLEL-009) | Chunker parity is example-based; no differential fuzz target. | Add `parse_parallel(x) == parse_all(x)` fuzzing. |
| 12 | Batch exit codes (P1, GAP-CLI-017) | A lint syntax error in a batch exits 2, the same file alone exits 1; codes 3/4 are never produced | [NEEDS CLARIFICATION: one uniform table, see CLI contract] **Proposed:** distinct codes for findings, syntax error and usage/IO, applied uniformly, one integration test per code. |
| 13 | Support policy | CI has Windows legs; `SECURITY.md` supports the latest minor only (0.9.x); speed claims have no benchmark | [NEEDS CLARIFICATION: contractual performance targets] **Proposed:** add a reproducible benchmark before keeping speed claims. |
| 14 | Scan-ahead floor and batch footprint | `Scaled` never goes below 1 MiB per worker, so above 4 workers the first-attempt total grows with the worker count; the retry lane is per run. Footprint of a sequential batch still grows with the file count (lint keeps `WINDOW_PER_WORKER` results per worker). | [NEEDS CLARIFICATION: cap total in-flight bytes?] see [[009-limits-security/spec]] item 12 |
| 15 | `write_atomic` limits | Xattrs are preserved on Unix (#587) and the ACL on macOS (#598; read by path and set on the replacement, replacing entries inherited from its directory; when the path no longer names the inode recorded at `create` nothing is copied from it and the write still succeeds; a swap undone before the check is not seen; only an unsupported-ACL file system is skipped silently); the Windows DACL is copied (the old file is opened at `create` without following a reparse point and its permissions and DACL both come from that handle; the DACL is applied to the replacement through a `WRITE_DAC` handle on it, not by name; a DACL that only holds inherited entries is not copied; an unprotected DACL needs `READ_CONTROL` on the parent) while the owner (so an inherited creator-owner entry resolves to the writer), SACL, integrity label and alternate data streams are not (alternate data streams: follow-up), and a deny-delete ACL makes the write fail without leaving the temp file (`TempFileLeft` when it cannot be removed, #705); an oversized attribute (a large `com.apple.ResourceFork`) is read whole; a caller-owned hard-linked target is written in place (non-atomic); `restore_owner` falls back to the caller's owner on `EPERM`. | accept; see [[009-limits-security/spec]] item 13 |
| 16 | Resolved by #826: binding in-place formatting can be confined with `base_dir` / `baseDir` (FR-014); without it symlinked parent directories are followed. | closed |
| 17 | Resolved by #821: after a top-level block scalar header with an indentation indicator (`|2`) and only empty lines, a column-0 `---` stays in the chunk, so parallel parsing rejects what sequential parsing rejects; `parse_parallel` is back in the fuzz matrix. | closed |
| 16 | `shared_pool` public type | `shared_pool` returns `Arc<rayon::ThreadPool>`, so a rayon major upgrade is a breaking change of this function; `ScanAheadLane` and the 1 MiB floor are public. | narrow the public surface before 1.0 |

Resolved in this batch and removed: item 1 (`format -j N` is honoured, #581), item 2 (dry-run duration, #581), the `max_documents` half of item 3 (#574) and item 8 (mmap removed, #531). Items 18 (#641), 19 (#627) and 20 (#633) are resolved and removed.

## 9. See also

- [[plan]] - technical plan for this feature
- [[006-cli-contract/spec|CLI contract]] - exit codes, flags, channels
- [[constitution]] - principles and spec map
