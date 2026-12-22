---
aliases:
  - Python API
  - fast_yaml Python bindings
tags:
  - sdd
  - spec
  - python
  - bindings
created: 2026-10-01
status: reverse-specified
related:
  - "[[constitution]]"
  - "[[008-nodejs-api/spec]]"
---

# Feature: Python API (`fast_yaml`)

> [!info] Metadata
> **Package**: PyPI `fastyaml-rs`, import name `fast_yaml` (PyO3 0.30, `abi3` for Python >= 3.12, a version-specific free-threaded 3.14t wheel and `abi3.abi3t` for 3.15+, version 0.8.0)
> **Sources of truth**: `python/src/*.rs`, `python/fast_yaml/*.py`, `python/fast_yaml/_core.pyi`, `python/tests/`
> **Baseline**: v0.7.0 at `dbe1f2b` (`release/v0.7.0`), reverse-specified from v0.6.6 (`e5e6cfb`) and kept in sync through #637 and the #821/#792/#822/#374/#764/#768/#789/#771/#805/#804/#765/#766/#767/#826/#786/#785 batch (and #831), then #904 and #905.
> **Verified**: examples below were run against the extension built from HEAD (`safe_load`, `ParallelConfig`, `Location`, `LintConfig` checks repeated at v0.7.0). `python/fast_yaml/_core*.so` is an untracked build output; always rebuild (`maturin develop` in a scratch venv) before testing.

## 1. Purpose and value

Give Python users a drop-in replacement for PyYAML's `safe_*` family, plus lint, batch file processing and multi-document parallel parsing, all backed by the same Rust core as the `fy` CLI. Value: PyYAML-shaped call sites keep working, YAML 1.2.2 semantics and resource limits are identical to the CLI, and untrusted input is safe by construction (no arbitrary object construction).

Public surface:

| Module | Contents |
|--------|----------|
| `fast_yaml` | `safe_load`, `safe_load_all`, `safe_dump`, `safe_dump_all`, `safe_dump_to`, `load`, `load_all`, `dump`, `dump_all`, loader/dumper classes, exception classes, `Mark`, `__version__` |
| `fast_yaml.lint` | `lint()`, `format_diagnostics()`, `Linter`, `LintConfig`, `Diagnostic`, `Severity`, `Location`, `Span`, `ContextLine`, `DiagnosticContext`, `Suggestion`, `TextFormatter`, `JsonFormatter` |
| `fast_yaml.parallel` | `parse_parallel()`, `dump_parallel()`, `ParallelConfig` (#833) |
| `fast_yaml.batch` | Public re-export of `fast_yaml._core.batch`: `process_files()`, `format_files()`, `format_files_in_place()`, `BatchConfig`, `BatchResult`, `FormatResult`, `FileError`, `FileErrorKind` |

## 2. User stories

### US-001 (P1): Load YAML safely like `yaml.safe_load`
AS A Python developer I WANT `safe_load(text_or_bytes_or_stream)` SO THAT I can replace PyYAML without rewriting call sites.

```
GIVEN  "name: test\nitems: [1, 2.5, true, null]"
WHEN   fast_yaml.safe_load(...) is called
THEN   it returns {'name': 'test', 'items': [1, 2.5, True, None]}

GIVEN  the same document as bytes, io.StringIO, or io.BytesIO
WHEN   safe_load is called
THEN   the result is identical

GIVEN  "a: 1\nb: 2\na: 3"
WHEN   safe_load is called
THEN   {'a': 3, 'b': 2}  (first key position, last value; same as the CLI)

GIVEN  "[yes, 0o7, 0x1f, 1e3, .inf, ~, 2001-01-01]"
WHEN   safe_load is called
THEN   ['yes', 7, 31, 1000.0, inf, None, '2001-01-01']   (YAML 1.2.2 core schema: yes is a string; timestamps stay strings)

GIVEN  "a: &a {x: 1}\nb:\n  <<: *a\n  y: 2"
WHEN   safe_load is called
THEN   {'a': {'x': 1}, 'b': {'x': 1, 'y': 2}}
```

### US-002 (P1): Dump Python data to YAML
AS A Python developer I WANT `safe_dump` / `safe_dump_all` / `safe_dump_to` SO THAT I can emit configs deterministically.

```
GIVEN  {"b": 1, "a": [1, 2], "c": {"d": None}}
WHEN   safe_dump(data)
THEN   'b: 1\na:\n  - 1\n  - 2\nc:\n  d: ~\n'      (insertion order preserved, null as ~, sequences indented)

GIVEN  {"b": 1, "a": 2}
WHEN   safe_dump(data, sort_keys=True)
THEN   'a: 2\nb: 1\n'

GIVEN  {"a": [1, 2]}
WHEN   safe_dump(data, default_flow_style=True)
THEN   '{a: [1, 2]}\n'

GIVEN  two documents
WHEN   safe_dump_all([{"a": 1}, {"b": 2}])
THEN   'a: 1\n---\nb: 2\n'

GIVEN  a text stream
WHEN   safe_dump(data, stream)
THEN   the YAML is written to the stream and None is returned
```

### US-003 (P1): Predictable errors and limits
AS A service author I WANT hostile input to fail with a catchable error and bounded resources SO THAT a request cannot crash or exhaust the process.

```
GIVEN  "a: [1,2"
WHEN   safe_load
THEN   ValueError: "YAML parse error: YAML syntax error: while parsing a flow sequence, expected ',' or ']' at line 2, column 1"

GIVEN  "[[[[1]]]]"
WHEN   safe_load(..., max_depth=2)
THEN   ValueError "... nesting depth exceeds 2"

GIVEN  max_depth=0, or max_depth=-1
THEN   ValueError "max_depth must be between 1 and 512, got 0"

GIVEN  max_depth=True or "x"
THEN   TypeError "max_depth must be an int, not bool"

GIVEN  ParallelConfig(thread_count=129)
THEN   ValueError "thread_count must be between 0 and 128, got 129"

GIVEN  lint.Location(0, 1, 0)
THEN   ValueError "line and column are counted from 1, got 0"
```

### US-004 (P2): Lint from Python
AS A tool author I WANT `lint.lint(source, config)` returning typed diagnostics SO THAT I can embed fast-yaml's rules in my own tooling.

```
GIVEN  "key: value\nkey: dup\n"
WHEN   lint.lint(source)
THEN   one Diagnostic: code 'duplicate-key', severity.as_str() == 'error',
       message "duplicate key 'key' (first defined at line 1)", span.start.line == 2

GIVEN  LintConfig(rules={"line-length": {"max": 5}}) and a longer line
THEN   a 'line-length' diagnostic is returned

GIVEN  LintConfig(disabled_rules=["colons"]) and "a:   1\n"
THEN   no 'colons' diagnostic

GIVEN  diagnostics for "a:   1\n"
WHEN   format_diagnostics(diags, use_colors=False)
THEN   text beginning 'warning[colons]: too many spaces after colon (expected at most 1, found 3)\n  --> input:1:3 ...' ending '0 errors, 1 warnings'

GIVEN  unparseable YAML
WHEN   lint.lint(source)
THEN   ValueError "Linting failed: YAML syntax error: ..."
```

### US-005 (P2): Parallel multi-document parsing
```
GIVEN  "---\na: 1\n---\nb: 2\n"
WHEN   parallel.parse_parallel(source)
THEN   [{'a': 1}, {'b': 2}]   (document order preserved)

GIVEN  ParallelConfig(max_documents=1) and 2 documents
THEN   ValueError "... document count exceeds 1 ..."

GIVEN  safe_load_all("---\na\n" * 5, max_documents=3)
THEN   ValueError "... document count exceeds 3 (document 4)"   (the default is 100 000 on every loader)
```

### US-006 (P2): Batch file processing
```
GIVEN  an existing valid file and a file containing "a: [1,2"
WHEN   batch.process_files([ok, bad])
THEN   result.total == 2, success == 1, failed == 1; result.errors() lists (path, message) for the bad file
       (the call itself does not raise for per-file errors)

GIVEN  an unreadable/nonexistent path
THEN   it is reported in errors(), not raised

GIVEN  a file "b:   1\na: 2\n"
WHEN   batch.format_files([path])
THEN   [(path, 'b: 1\na: 2\n', None)]   (tuple: path, content, error)
```

### US-007 (P3): Typing support
AS A typed-Python user I WANT the package to ship `py.typed` and stubs SO THAT mypy/pyright validate calls.

## 3. Functional requirements

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-001 | WHEN `safe_load`/`safe_load_all`/`load`/`load_all` receive `str`, `bytes` (UTF-8) or an object with `.read()` returning `str` or bytes-like data, THE SYSTEM SHALL decode and parse it identically. A sized `read` is called in chunks until it returns empty; a `read` that takes no size is called once. WHEN `read()` returns anything else, including the `None` of a non-blocking stream, or the argument is neither text, bytes nor readable, THE SYSTEM SHALL raise `TypeError`. | must |
| FR-002 | WHEN the input holds several documents, THE SYSTEM SHALL return them, in order, as an iterator (currently a `list_iterator`, fully parsed up front) from `safe_load_all`/`load_all` in order. | must |
| FR-003 | THE SYSTEM SHALL map YAML to Python types: map to `dict`, seq to `list`, `!!set` to `set`, str/int/float/bool/None; ints beyond i64 SHALL load as exact Python `int`; `.inf`/`.nan` as floats. | must |
| FR-004 | THE SYSTEM SHALL follow the same YAML 1.2.2 core-schema scalar resolution, merge-key handling, duplicate-key rule and error positions as the CLI/core. | must |
| FR-005 | WHEN two YAML keys are distinct in YAML but equal as Python `dict` keys (e.g. `1` and `1.0`), THE SYSTEM SHALL fail with `ValueError` ("float key 1.0 is distinct in YAML but equal as a Python dict key ...") rather than drop data silently; `1` and `'1'` stay distinct keys. | must |
| FR-006 | WHEN YAML uses complex keys (sequence or mapping as key), THE SYSTEM SHALL raise `ValueError` ("not supported as Python dict keys"). | must |
| FR-007 | WHEN unknown or `!!python/*` tags appear, THE SYSTEM SHALL NOT construct objects or execute code; the node loads as its underlying scalar/collection. | must |
| FR-008 | WHEN a limit keyword (`max_depth` 1..=512 default 256; `max_alias_bytes` 1..=1 GiB default 64 MiB; `max_scan_ahead` 1..=1 GiB default 4 MiB; `max_documents` 1..=10 000 000 default 100 000) is out of range, THE SYSTEM SHALL raise `ValueError`; WHEN it is not an `int` (including `bool`), `TypeError`. `max_documents` is accepted by `safe_load`, `safe_load_all`, `load`, `load_all`, `LintConfig`, `ParallelConfig` and `BatchConfig` (a stream over the limit raises `ValueError` with the core text `document count exceeds N`, plus ` (document K)` for the rejected document); `dump*` functions take none. | must |
| FR-009 | THE SYSTEM SHALL cap single-input size at 100 MiB (UTF-8 bytes) for loaders and SHALL stop reading a file-like object at the cap, raising `ValueError` (#808). | must |
| FR-010 | `safe_dump`/`safe_dump_all` SHALL accept `stream`, `sort_keys`, `indent` (1..=9, default 2), `explicit_start`, `default_flow_style` (`True` writes flow collections, `None`/`False` block); `width` and `allow_unicode` are not accepted (`TypeError`); invalid values raise `ValueError`/`TypeError`. `sort_keys` orders keys and set members in core (`Value::sort_keys`): by kind, numbers by value, strings by code point. | must |
| FR-011 | WHEN dumping strings that YAML 1.1 or 1.2 parsers could read as non-strings (`yes`, `null`, `1`, `a: b`, leading `- `/`#`), THE SYSTEM SHALL quote them; plain `y`, `n` and non-ASCII text (`é`) stay plain. | must |
| FR-012 | WHEN dumped data nests deeper than 256 THE SYSTEM SHALL raise `ValueError` instead of recursing. WHEN a list or dict contains itself THE SYSTEM SHALL write anchors and aliases (`&anchor1` / `*anchor1`, FR-029) instead of raising (#374). | must |
| FR-013 | WHEN dumping an unsupported type (`datetime.date`, arbitrary objects, and `bytes`, `bytearray` or `memoryview`, which are not turned into integer lists) THE SYSTEM SHALL raise `TypeError` (#810). WHEN two entries of a mapping become the same YAML key THE SYSTEM SHALL raise `ValueError` (`two mapping keys are the same YAML key`) instead of dropping one (#811). | must |
| FR-014 | `lint.lint` SHALL return diagnostics sorted by location, using all default rules when `config` is `None`; `LintConfig` SHALL apply the `rules` patch first, then the keyword arguments you set (`max_line_length`: omitted keeps 80, `None` removes the limit, `bool` is a `TypeError`; `indent_size`: omitted leaves the width `consistent`, the same as `config=None` (the `indent_size` property is then `None`), and a `rules` patch can set a fixed width; the boolean options act only when `True`), then `disabled_rules`, and SHALL accept `max_line_length`, `indent_size`, `require_document_start/end`, `allow_duplicate_keys`, `disabled_rules`, `rules` (per-rule patch, same schema as the CLI config file; yamllint rule names such as `trailing-spaces` are accepted there and in `disabled_rules`; per-rule `ignore`, also via `with_rule_config`, needs the `path` argument and is relative to the process working directory), and the four limits (`max_depth`, `max_alias_bytes`, `max_input_bytes`, `max_scan_ahead`). `lint.lint(source, config=None, *, path=None)` and `Linter.lint(source, path=None)` take an optional `str` or `os.PathLike` naming the file, which per-rule `ignore` is matched against; the path is resolved only when a rule has `ignore` (a path that does not exist is resolved through its parent, an unresolvable parent raises `ValueError`); otherwise the file system is not consulted. `Diagnostic.context` is filled from the BOM-free source. | must |
| FR-015 | `lint.Linter(config).lint(source)` SHALL give the same diagnostics as `lint.lint(source, config)`. | must |
| FR-016 | `format_diagnostics(diagnostics, format='text', *, use_colors=True)` SHALL support `format="text"` and `"json"` (any other value raises `ValueError`); neither it nor the formatter classes take the source, and `use_colors` is keyword-only (#787, #794). | must |
| FR-017 | `parse_parallel` SHALL preserve document order, honor `ParallelConfig` (`thread_count`: `None` auto, `0` sequential, `1..=128` a fixed pool on the shared per-process pool, out of range `ValueError` with `thread_count must be between 0 and 128, got N`; `min_chunk_size`, `max_input_bytes`, `max_documents`, limits; `max_chunk_size` and `auto_tune` no longer exist and raise `TypeError` as unknown keywords) and release the GIL while parsing or waiting for recorded events; documents are built while later chunks are still being recorded, with a bounded look-ahead (inputs up to 64 KiB that need no parallelism are loaded directly, [[005-batch-parallel/spec]] FR-028, #876). It SHALL equal `safe_load_all` in values, alias identity, error messages and positions; its parse errors carry no `failed to parse YAML: ` prefix (#830). | must |
| FR-018 | `process_files`, `format_files` (which also takes keyword-only `comments`) and `format_files_in_place` SHALL release the GIL, never raise for a per-file failure (including `document count exceeds N`), and report it per file; `format_files_in_place` writes atomically, refuses read-only files, and takes keyword-only `hard_links='refuse'|'write'` (default `refuse`, Unix only), `follow_symlinks=False` `comments='keep'|'strip'` (default `keep`) and `base_dir` (str or path-like, [[005-batch-parallel/spec]] FR-014); a refused file is listed in the result's errors and any other choice value raises `ValueError` (#812). Files are read into memory; there is no `mmap_threshold` option and no `sequential_threshold` option (passing it raises `TypeError`; the batch cut-offs are fixed, [[005-batch-parallel/spec]] FR-011, #696). An explicit `max_scan_ahead` in `BatchConfig` is final (no scaling, no retry); `BatchConfig.workers` takes the same `None`/`0`/`1..=128` range as `thread_count`. `format_files_in_place` writes each distinct target once, in turn, even when several targets (hard link, symlink) name one file; with `hard_links='write'` a hard-linked file is written through, and an atomic-write failure is reported as a `Write` `FileError` (`test_two_names_of_one_file`). | must |
| FR-019 | `BatchConfig` SHALL validate `indent` (1..=9) and the limits at construction; its builder methods (`with_workers`, `with_indent`, `with_max_depth`, `with_max_alias_bytes`, `with_max_scan_ahead`, `with_max_documents`) SHALL return a new/updated config. It has no `width` or `sort_keys`: batch formatting is the comment-preserving text formatter and never reorders keys. | should |
| FR-020 | THE SYSTEM SHALL ship `py.typed` and a `_core.pyi` whose signatures match the runtime. `safe_dump*` and `dump*` SHALL be typed to return `str` without a stream and `None` with one, and SHALL accept any iterable of documents and `Loader`/`Dumper` classes or instances; strict mypy over `fast_yaml` and `scripts` blocks CI, tests included (#788). | should |
| FR-021 | THE release SHALL ship three wheel ABIs: `cp312-abi3` (every GIL-enabled CPython >= 3.12), `cp314-cp314t` (free-threaded 3.14 only) and `cp315-abi3.abi3t` (CPython >= 3.15, GIL-enabled and free-threaded, PEP 803; installers prefer it on 3.15+), so no later free-threaded release needs a wheel of its own. Linux (glibc and musl, x86_64 and aarch64) and macOS (x86_64 and aarch64) get all three; Windows x64 gets `cp312-abi3` and `cp315-abi3.abi3t` (no free-threaded 3.14 wheel). The module SHALL declare `gil_used = false` so importing it does not re-enable the GIL (#789, #771, #904). `[unverified in real CI]`: the release builds have not run; only macOS arm64 wheels were built locally. | must |
| FR-022 | WHEN a key collision or merge error occurs in the Nth document (N >= 2) of a stream THE SYSTEM SHALL end the `ValueError` message with ` (document N)`; an error in the first document carries no suffix. | must |
| FR-024 | `lint.Location(line, column, offset)` SHALL raise `ValueError` when `line` or `column` is 0 (positions are one-based), and every location a diagnostic returns SHALL hold line and column >= 1. `lint.ContextLine(line_number, ...)` rejects `line_number` 0 the same way; negative `offset`, `column_offset` or `highlights` columns raise `ValueError` (never `OverflowError`) and `bool` raises `TypeError`, all through the shared `extract_in_range` message. | must |
| FR-025 | Option validation messages SHALL share one shape, `<option> must be between N and M, got V` (`ValueError`), for limits, `indent`, worker counts, `min_chunk_size` and `chunk_size`; a negative or oversized int is a range error (never `OverflowError`), `bool` and non-integers are `TypeError`. | should |
| FR-026 | `BatchConfig(workers=None, max_input_bytes=None, *, indent=None, max_depth=None, max_alias_bytes=None, max_scan_ahead=None, max_documents=None)` SHALL take `indent` and the limits after `max_input_bytes` by keyword only (a positional value raises `TypeError`); `batch.format_files`/`process_files` and `BatchConfig` SHALL NOT accept `width`, `sort_keys` or `sequential_threshold` (`TypeError`). | must |
| FR-027 | `safe_dump*` SHALL consume input within the dump node budget, charging while iterating, so an endless iterable raises instead of exhausting memory; in `safe_dump_all` / `dump_all` the first document is free ([[009-limits-security/spec]] FR-005, #809). WHEN one one-shot iterator is reached twice (also across the documents of one `dump_all`) THE SYSTEM SHALL raise `ValueError` (`an iterator is referenced twice and can be read only once`, core `DumpError::ConsumedIterator`) instead of writing an empty sequence; exact `tuple`, `set` and `frozenset` are exempt (#834). String text is charged while items are collected. | must |
| FR-028 | WHEN two members of a `set` are the same YAML value (two `float("nan")`) THE SYSTEM SHALL raise `ValueError` (`two set members are the same YAML value`) (#822). | must |
| FR-029 | Python and Node.js SHALL share one host-graph walker in core (`walk_host`): acyclic input pays nothing for cycle detection; when the depth, node or output-byte limit is hit, open containers are compared by identity and the walk is cut back at the first repetition, which becomes an anchor and an alias, without reading any host object twice (a cycle behind a consumed iterator keeps its items, #831). A cycle through a mapping key or set member raises `ValueError`; without a repeat the original limit error is raised. Loading such output is covered by FR-032 (#374, #792, #830). | must |
| FR-030 | Loaders and `parse_parallel` SHALL be typed to return `YamlValue` (exported with `YamlScalar` from `fast_yaml`), and lint rule configuration SHALL be typed with `RulesConfig`, `RuleName` and `SeverityName` (`fast_yaml.lint`); a test fails when they drift from the linter registry (#785, #786). | should |
| FR-035 | WHEN `typing.get_type_hints` is called on any public Python function or overload of `fast_yaml`, `fast_yaml.lint` or `fast_yaml.parallel` THE SYSTEM SHALL resolve every annotation without raising. `YamlScalar`, `YamlValue` and the `RulesConfig` value aliases are PEP 695 `type` statements, so they are `TypeAliasType` objects (read `.__value__` to introspect them); `RuleName` and `SeverityName` stay plain assignments, so `typing.get_args` returns their names (#905). | must |
| FR-031 | `LintConfig` SHALL accept `max_diagnostics` (positive int, default 10000, also `with_max_diagnostics`); lint input over the 16 Mi lint-unit budget raises `ValueError` ([[003-lint/spec]] FR-093). The `schema` rule is not offered by the bindings. | must |
| FR-032 | `safe_load*`, `load*` and `parse_parallel` SHALL share one object between an anchor and its aliases and SHALL load an alias to a collection still being defined as a cycle (`x = safe_load('&a [*a]')` gives `x[0] is x`). `<<` on such an alias and a `!!set` member value SHALL fail, a key SHALL fail as a complex key ([[001-parse-validate/spec]] FR-038). Every non-recursive alias is still charged its expanded size against `max_alias_bytes` and its height against `max_depth`; the anchor-copy refusal no longer applies (#830). | must |
| FR-033 | WHEN a stream holds no document (empty, or only white space, comments, `...` markers or a byte order mark) THE SYSTEM SHALL return `None` from `safe_load` and `load` and no documents from `safe_load_all`, `load_all` and `parse_parallel`; a lone `---` is one `None` document (#844). | must |
| FR-034 | THE SYSTEM SHALL expose batch processing as the public module `fast_yaml.batch`, so documented examples import only public names (#841). | must |
| FR-023 | `safe_dump*` SHALL escape U+0085, U+2028 and U+2029 in double-quoted output (`"a\x85b"`), write a flow-style key longer than 1024 characters as `? key`, quote a scalar containing `?` in flow context (`{a: ["x?y", "?"]}`) and dump `-0.0` as `-0.0`; the output SHALL load back to the same data. | must |

## 4. Key entities

| Entity | Notes |
|--------|-------|
| `SafeLoader`, `FullLoader`, `Loader` | Marker classes accepted by `load`/`load_all`; all behave as `SafeLoader` (no object construction). |
| `SafeDumper`, `Dumper` | Marker classes accepted by `dump`/`dump_all`; both behave as `SafeDumper`. |
| `YAMLError` > `MarkedYAMLError` > `ScannerError`/`ParserError`/`ComposerError`/`ConstructorError`; `EmitterError`; `Mark` | PyYAML-named classes exported for import compatibility; see open questions on whether they are raised. |
| `LintConfig`, `Linter`, `Diagnostic{code, severity, message, span, context, suggestions}`, `Severity` (error/warning/info/hint), `Location{line,column,offset}`, `Span{start,end}` | Lint model, mirrors the CLI JSON output. |
| `ParallelConfig` | Thread count (`Workers`: auto, sequential, fixed 1..=128), `min_chunk_size`, doc/size limits; no `max_chunk_size` or `auto_tune`. `Workers.Auto` auto-tunes in `dump_parallel` only; `parse_parallel` uses all cores. |
| `BatchConfig`, `BatchResult{total, success, changed, failed, duration_ms; is_success(), files_per_second(), errors()}` (attribute names unchanged; read from the core getters, #697), `FormatResult`, `FileError`, `FileErrorKind` | Batch model; `errors()` is a method returning `list[tuple[path, FileError]]`; `format_files` returns `list[FormatResult]`, a complex enum `Formatted(path, content)` / `Failed(path, error)`; `FileError{kind, message}` with `kind` one of `Io`, `Decode`, `Parse`, `Limit`, `Format`, `EmptyDocument`, `Comments`, `Write`, `ThreadPool` (classified by the inner cause, so any limit is `Limit`). Paths are accepted as `str` or `os.PathLike` and returned as `str` (`os.fsdecode` encoding, lossless). |

Python version policy: `requires-python >=3.12`, classifiers 3.12 to 3.15 (#904; the released v0.8.0 allows 3.10, so the next release raises the floor from 3.10 to 3.12; the supported-versions policy is open, see X-15); large-int conversion respects `sys.get_int_max_str_digits()`.

## 5. Edge cases

| Scenario | Expected behavior |
|----------|-------------------|
| Empty string | `safe_load("")` returns `None`; `safe_load_all("")` yields nothing |
| Comment-only source | `safe_load("# c")` returns `None`; `safe_load_all("# c")` yields nothing |
| UTF-8 BOM in text | stripped before parsing |
| NUL character | `ValueError` (not valid YAML) |
| `bytes` input in UTF-16/32 | `UnicodeDecodeError` (wrapper decodes UTF-8 only) |
| Alias bomb | `ValueError` once `max_alias_bytes` is exceeded |
| Hex/octal integer literal wider than 14284 bits | loads as `str` (documented) |
| Decimal integer with more digits than `sys.get_int_max_str_digits()` | `ValueError` |
| `safe_dump(b"x")` | `TypeError` |
| `lint.lint` on source over `max_input_bytes` | `ValueError` "input size N bytes exceeds maximum allowed M bytes" |
| `format_files` on a nonexistent path | tuple with `error` set, no raise |
| A list containing itself | dumps as `&anchor1` / `*anchor1`; `safe_load` of that text fails (#830) |
| `Location` objects | compare equal by value; currently unhashable |
| `safe_dump_to(..., chunk_size=0)` or above 1048576 | `ValueError` "chunk_size must be between 1024 and 1048576, got N" |

## 6. Success criteria

| ID | Metric | Target |
|----|--------|--------|
| SC-001 | `pytest python/tests` on a freshly built wheel | 100% pass; includes yaml-test-suite and YAML 1.2.2 compliance tests |
| SC-002 | Same document parsed by `safe_load` and by `fy convert json` | identical data for all cases in the shared fixtures |
| SC-003 | Lint diagnostics (code, line, column, severity) vs `fy lint --format json` | identical on shared fixtures |
| SC-004 | Any input within limits | never aborts the interpreter (errors surface as exceptions) |
| SC-005 | Parse throughput vs PyYAML | measured claim only; no contractual figure until a reproducible benchmark exists (see open questions) |

## 7. Non-goals

- PyYAML extension API: `add_constructor`, `add_representer`, custom `Loader` subclasses, `yaml_tag` classes, `!!python/*` object construction.
- Round-trip object editing (comments survive text formatting only, [[012-comment-preservation/spec]]).
- Streaming/event API (`yaml.parse`, `yaml.scan`, `compose`).
- Windows/musl guarantees beyond what CI wheels cover.

## 8. Agent boundaries

### Always
- Rebuild the extension (`maturin develop` in a scratch venv / `CARGO_TARGET_DIR`) before verifying behavior; never trust the checked-in `.so`.
- Keep `_core.pyi`, `fast_yaml/*.py` wrappers and Rust signatures in sync; run mypy on the package.
- Reuse core limit types; Python-side validation is only type/range translation.

### Ask first
- Changing which exceptions are raised (PyYAML classes vs `ValueError`).
- Exposing batch as a public module.
- Adding runtime dependencies.

### Never
- Construct arbitrary Python objects from YAML tags.
- Weaken a limit default for convenience.
- Add silent no-op parameters.

## 9. Open questions / Known deviations

| Topic | Current behavior (verified) | Question |
|-------|------------------------------|----------|
| Exception types (GAP-PY-002) | Every parse/dump error is a plain `ValueError`; `YAMLError` and subclasses exist but are never raised; `Mark` never attached; `isinstance(ValueError(), YAMLError)` is False; stub documents `problem_mark` etc. | [NEEDS CLARIFICATION] Raise typed PyYAML-compatible errors with marks (and make them `ValueError` subclasses for backward compat), or declare `ValueError` the contract and trim stubs/tests? (X-13) **Proposed:** raise typed exceptions with marks; one error-code table for Node. |
| `default_flow_style=None` (#639) | `None` and `False` both write block style; PyYAML's `None` writes leaf collections in flow style | accepted deviation |
| Comment loss in `format_files` (GAP-PY-014) | Resolved by #764: `format_files` and `format_files_in_place` keep comments by default; `comments="strip"` drops them | closed |
| Datetimes on dump (GAP-PY-003) | `date`/`datetime` raise `TypeError`, as do bytes-like values (FR-013); PyYAML emits timestamps and `!!binary` | [NEEDS CLARIFICATION] Emit `!!binary` and timestamps? |
| Loader size cap (GAP-PY-021) | `safe_load*` and `load*` have no `max_input_bytes`; fixed 100 MiB | Add keyword? |
| `max_documents` on dump paths | `dump`, `dump_all`, `safe_dump*` take no `max_documents`; `dump_parallel` honors `ParallelConfig.max_documents` ("cannot serialize to YAML: document count exceeds N") | [NEEDS CLARIFICATION: add to the dump functions?] |
| `dump`/`dump_all` wrappers (GAP-PY-005) | Lack `default_flow_style`; stub positional order disagrees with native signature | Fix wrappers and add stubtest |
| Lint formats (GAP-PY-013) | Only `text`/`json`; CLI also has github, sarif, parsable | Expose the CI formats? |
| Unhashable value types (GAP-PY-010) | `Location`/`Span` define `__eq__` without `__hash__` | Make hashable/frozen |
| Duplicate keys and `%YAML` (GAP-core-parse-004/005) | `safe_load` accepts duplicate keys (first position, last value) and `%YAML 2.0` silently | [NEEDS CLARIFICATION: strict option for loaders?] **Proposed:** opt-in strict loader; keep lint as the default reporter. |
| Non-UTF-8 bytes (GAP-PY-012) | UTF-16 bytes raise `UnicodeDecodeError` | Document or sniff BOM |
| Performance claims (GAP-PY-016) | README claims 5-10x (loader) and 3-6x (parallel); no Python benchmark in repo | Which claims are contractual? (X-15) **Proposed:** add a reproducible benchmark before keeping speed claims. |
| Docstring drift (GAP-PY-018) | `help(_core.safe_load)` still says repeated `<<` keeps the last value; actual behavior is an error | Fix docstrings |
| Python versions | CI exercises 3.12, 3.15 (Linux, macOS, Windows), 3.15t and 3.14t (Linux) (#904); the release smoke test adds GIL-enabled 3.14. The new CI legs have not run in CI yet | 3.13 is covered only by the `abi3` wheel and GIL-enabled 3.14 by no CI leg (X-15) |
| `max_line_length` range | `LintConfig(max_line_length=...)` accepts any positive int, while the CLI and Node.js cap it at 4294967295 | Align the upper bound with the other surfaces |
| Constructor keyword-only scope (#639, #713) | Only `BatchConfig` makes `indent` and the limits keyword-only; `LintConfig` and `ParallelConfig` still take every limit positionally | [NEEDS CLARIFICATION] Make `LintConfig`/`ParallelConfig` limits keyword-only too? |
| Stub order drift | `LintConfig.__init__` stub lists `max_scan_ahead` before `max_input_bytes`; runtime signature is the reverse | Fix the stub and add stubtest |
| Symlinked parents in batch | Resolved by #826: pass `base_dir` to confine; without it parents are followed | closed |
| Set members equal as YAML values | Resolved by #822 (FR-028) | closed |
| Prebuilt artifact | `python/fast_yaml/_core*.so` is an untracked build output and may predate HEAD | Rebuild before any parity check |

## 10. Parity with CLI / core

| Capability | CLI | Core | Python |
|------------|-----|------|--------|
| Parse, YAML 1.2.2, dup keys first-position/last-value | `fy parse` | yes | `safe_load*` yes |
| Parse limits (depth, alias bytes, scan-ahead, documents) | flags, config (`--max-documents` is a flag only) | `ParseLimits` | keywords on loaders, configs; input cap fixed |
| Format | `fy format` (keeps comments by default) | emitter | `safe_dump` formats data (not text); `format_files` and `format_files_in_place` keep comments by default |
| Lint formats | text, json, github, sarif, parsable | n/a | text, json |
| Lint config | `.fast-yaml.yaml` | `LintConfig` | `LintConfig` object (no file discovery) |
| Parallel/batch | `-j`, globs, discovery | `fast-yaml-parallel` | explicit path lists, no discovery |
| Convert YAML<->JSON | `fy convert` | n/a | use `json` stdlib on loaded data |
| Exit codes | yes | n/a | exceptions |

## Deviations recorded with the #374 / #792 walker

| Deviation | Approval |
|-----------|----------|
| The walk cuts back at the first repeated container instead of the planned restart in graph mode; this also resolves #831 (closed by this batch, approved by the user) | team lead |
| The cut restores the budget snapshot taken before the repeated container, so `safe_dump_all` stays within one budget; output-byte limits trigger it too | no separate approval recorded |
| `fast_yaml.YamlValue`, `YamlScalar` and the lint type aliases are public exports | team lead |

## 11. See also

- [[constitution]] — principles (type safety, limits, surface parity)
- [[008-nodejs-api/spec]] — sibling binding
- `python/README.md`, `python/tests/` — behavior fixtures
