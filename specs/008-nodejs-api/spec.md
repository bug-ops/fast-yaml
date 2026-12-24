---
aliases:
  - Node.js API
  - fastyaml-rs Node bindings
tags:
  - sdd
  - spec
  - nodejs
  - bindings
created: 2026-10-01
status: reverse-specified
related:
  - "[[constitution]]"
  - "[[007-python-api/spec]]"
---

# Feature: Node.js API (`fastyaml-rs`)

> [!info] Metadata
> **Package**: npm `fastyaml-rs` (napi-rs, Node >= 22, version 0.9.0), typings in `nodejs/index.d.ts` and `nodejs/lint-rules.d.ts`
> **Sources of truth**: `nodejs/src/*.rs`, `nodejs/index.d.ts`, `nodejs/__test__/*.spec.ts`
> **Baseline**: v0.7.0 at `dbe1f2b` (`release/v0.7.0`), reverse-specified from v0.6.6 (`e5e6cfb`) and kept in sync through #637 and the #821/#792/#822/#374/#764/#768/#789/#771/#805/#804/#765/#766/#767/#826/#786/#785 batch (and #831), then the later v0.9.0 changes (through #944), and #897/#902/#939/#940/#947.
> **Verified**: examples were run against the `.node` binary built from HEAD (`safeLoad`, `parseParallel`, `lint`, `processFiles` checks repeated at v0.7.0). `nodejs/*.node` is an untracked build output; always rebuild before testing. JSDoc examples that import `@fast-yaml/core` are wrong; the package name is `fastyaml-rs`.

## 1. Purpose and value

Give JavaScript/TypeScript users a js-yaml-shaped API (`safeLoad`, `safeDump`, `load`) backed by the Rust core, plus lint, multi-document parallel parsing and batch file formatting. Value: YAML 1.2.2 semantics and resource limits identical to the `fy` CLI, safe by construction (no custom types), typed options that reject out-of-range input instead of silently clamping.

Exports (runtime): `safeLoad`, `safeLoadAll`, `load`, `loadAll`, `safeDump`, `safeDumpAll`, `lint`, `Linter`, `parseParallel`, `parseParallelAsync`, `processFiles`, `formatFiles`, `formatFilesInPlace`, `Mark`, `Schema`, `Severity`, `FileErrorKind`, `version`. Test-only panic hooks are never exported by published loaders or declarations. Interfaces `InPlaceOptions`, `LoadOptions`, `DumpOptions`, `LintConfig`, `ParallelConfig`, `BatchConfig`, `BatchResult`, `FormatResult`, `FileError`, `Diagnostic`, `Span`, `Location`, `Suggestion`, `ContextLine`, `DiagnosticContext` are type-only. `lint-rules.d.ts` types the per-rule `rules` patch.

## 2. User stories

### US-001 (P1): Load YAML
AS A Node developer I WANT `safeLoad(string)` SO THAT I can replace js-yaml for plain data.

```
GIVEN  "name: test\nitems: [1, 2.5, true, null]"
WHEN   safeLoad(src)
THEN   { name: 'test', items: [1, 2.5, true, null] }

GIVEN  "a: 1\nb: 2\na: 3"
THEN   { a: 3, b: 2 }   (first key position, last value; same as CLI and Python; load/safeLoad/parseParallel agree)

GIVEN  "[yes, 0o7, 0x1f, ~, 2001-01-01]"
THEN   ['yes', 7, 31, null, '2001-01-01']   (YAML 1.2.2 core schema; timestamps stay strings)

GIVEN  "a: &x [1]\nb: *x"                 THEN  { a: [1], b: [1] }
GIVEN  "a: &a {x: 1}\nb:\n  <<: *a\n  y: 2"   THEN  b is { x: 1, y: 2 }
GIVEN  "" THEN null;  safeLoadAll("") THEN []
GIVEN  "---\na: 1\n---\nb: 2\n"; safeLoadAll THEN [{a:1},{b:2}]
```

### US-002 (P1): Dump JavaScript values
```
GIVEN  { b: 1, a: [1, 2], c: { d: null } }
WHEN   safeDump(v)
THEN   'b: 1\na:\n  - 1\n  - 2\nc:\n  d: ~\n'

GIVEN  { b: 1, a: 2 } with { sortKeys: true }       THEN 'a: 2\nb: 1\n'
GIVEN  { a: [1, 2] } with { defaultFlowStyle: true } THEN '{a: [1, 2]}\n'
GIVEN  { a: { b: 1 } } with { indent: 4 }            THEN 'a:\n    b: 1\n'
GIVEN  safeDumpAll([{a:1},{b:2}])                    THEN 'a: 1\n---\nb: 2\n'
GIVEN  ['yes','null','1','a: b','é'] THEN strings that would resolve to other types are double-quoted; 'é' stays plain
```

### US-003 (P1): Errors and limits are catchable
```
GIVEN  "a: [1,2"
WHEN   safeLoad
THEN   throws Error "YAML parse error: YAML syntax error: while parsing a flow sequence, expected ',' or ']' at line 2, column 1"

GIVEN  safeLoad('[[[[1]]]]', { maxDepth: 2 })   THEN throws "... nesting depth exceeds 2"
GIVEN  safeLoad('a: 1', { maxDepth: 0 })        THEN throws "maxDepth must be between 1 and 512, got 0"
GIVEN  safeLoad('a: 1', { maxDepth: 'x' })      THEN throws (NumberExpected, napi type error)
GIVEN  an object that references itself         THEN safeDump writes it with an anchor and an alias
GIVEN  parseParallel(src, { threadCount: 129 })  THEN throws (InvalidArg) "threadCount must be between 0 and 128, got 129"
GIVEN  lint('a: 1', { maxLineLength: 0 })        THEN throws (InvalidArg) "maxLineLength must be between 1 and 4294967295, got 0"
GIVEN  "? [a]\n: 1"                             THEN throws "complex keys ... not supported as JavaScript object keys"
GIVEN  a source containing NUL                  THEN throws "NUL (U+0000) is not allowed in YAML"
```

### US-004 (P2): Lint
```
GIVEN  "key: value\nkey: dup\n"
WHEN   lint(src)
THEN   [{ code: 'duplicate-key', severity: 'Error', message: "duplicate key 'key' (first defined at line 1)", span: { start: { line: 2, ... } }, suggestions: [], context }]

GIVEN  new Linter({ disabledRules: ['line-length'] }).lint("a:   1\n")
THEN   diagnostics contain 'colons' (Warning) and none for line-length
GIVEN  lint(src, { rules: { bogus: 'error' } })  THEN throws "unknown rule 'bogus'"
GIVEN  lint('a: 1\n', { maxInputBytes: 2 })      THEN throws "Linting failed: input size 5 bytes exceeds maximum allowed 2 bytes"
GIVEN  unparseable YAML                          THEN throws "Linting failed: YAML syntax error: ..."
```
Severity values are the strings `'Error' | 'Warning' | 'Info' | 'Hint'`.

### US-005 (P2): Parallel parsing
```
GIVEN  "---\na: 1\n---\nb: 2\n"
WHEN   parseParallel(src)  or  await parseParallelAsync(src)
THEN   [{a:1},{b:2}]  (document order preserved; async runs off the event-loop thread)

GIVEN  parseParallel(src, { maxDocuments: 1 }) with 2 documents
THEN   throws (InvalidArg) "... document count exceeds 1 ..."

GIVEN  safeLoadAll("---\n".repeat(100001))
THEN   throws "document count exceeds 100000"      (every loader has a default cap; safeLoadAll(src, { maxDocuments: 3 }) names "(document 4)")
```

### US-006 (P2): Batch files
```
GIVEN  a valid file and a file containing "a: [1,2"
WHEN   processFiles([ok, bad])
THEN   { total: 2, success: 1, changed: 0, failed: 1, durationMs, errors: [{ path: bad, error: { kind: "parse", message: "failed to parse YAML: ..." } }] }

GIVEN  processFiles([ok], { maxInputBytes: 3 })
THEN   errors[0].error.message == "input size 16 bytes exceeds maximum allowed 3 bytes"

GIVEN  formatFiles([file with "b:   1\na: 2\n"])
THEN   [{ path, content: 'b: 1\na: 2\n' }]; a failing file yields { path, error }
```

### US-007 (P3): TypeScript users get complete types
AS A TypeScript user I WANT generated typings for every export and option SO THAT misuse is a compile error.

## 3. Functional requirements

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-001 | WHEN `safeLoad`/`load`/`safeLoadAll`/`loadAll` receive a string, THE SYSTEM SHALL parse it under YAML 1.2.2 core-schema rules identical to the CLI/core; a string holding a lone surrogate throws (FR-034). | must |
| FR-002 | `load*` SHALL behave as `safeLoad*`; `LoadOptions.schema` SHALL NOT enable unsafe types (all schemas are safe). | must |
| FR-003 | WHEN YAML contains a `!!set`, THE SYSTEM SHALL return an object with `null` values; WHEN it contains a complex key, SHALL throw. | must |
| FR-004 | WHEN YAML contains unknown tags, THE SYSTEM SHALL NOT execute or construct anything; the node loads as its underlying scalar. | must |
| FR-005 | Limit options (`maxDepth` 1..=512 default 256; `maxAliasBytes` 1..=1 GiB default 64 MiB; `maxScanAhead` 1..=1 GiB default 4 MiB; `maxDocuments` 1..=10 000 000 default 100 000; `maxInputBytes` 1..=1 GiB default 100 MiB where offered) SHALL throw on out-of-range or non-integer values. `maxDocuments` is accepted by `LoadOptions` (`safeLoad*`, `load*`), `LintConfig`, `ParallelConfig` and `BatchConfig`; a stream over the limit throws `document count exceeds N` (plus ` (document K)`); `safeDump*` take none. | must |
| FR-006 | `safeDump*` SHALL reject the removed `width` and `allowUnicode` keys (`InvalidArg`), and `BatchConfig` the removed `width` and `sortKeys`; it SHALL accept `sortKeys`, `indent` (1..=9, default 2), `defaultFlowStyle` (`true` writes flow collections, anything else block), `explicitStart`; invalid values throw `InvalidArg`. `sortKeys` orders keys and set members in core (`Value::sort_keys`): by kind, numbers by value, strings by code point. | must |
| FR-007 | WHEN dumping strings that resolve to non-strings under YAML 1.1/1.2 (`yes`, `null`, `1`, `a: b`), THE SYSTEM SHALL quote them. | must |
| FR-008 | WHEN a value cannot be represented (function, `Buffer`, typed array, `DataView`, `ArrayBuffer`, `SharedArrayBuffer`, `RegExp`, `Error`, `WeakMap`, `WeakSet`, `WeakRef`, `Promise`, boxed `Symbol`, an async generator, iterator or other async iterable without `Symbol.iterator` (#824, #843), an invalid `Date`, a cycle through a mapping key or set member, depth over 256 without a cycle), THE SYSTEM SHALL throw rather than emit lossy YAML (`a JavaScript <kind> has no YAML representation`, recognized by built-in brand, also with a `null` or replaced prototype, a `WeakRef` also across realms; the exception is an iterator or iterable that inherits `Symbol.iterator` or `Symbol.asyncIterator`, which loses that method under a `null` or `Object.prototype` prototype and is then read as a plain object, so without own keys it is written as `{}`; FR-032 gives the `Object.prototype` case) (#798, #858). | must |
| FR-009 | `lint`/`Linter.lint` SHALL accept `LintConfig` (`maxLineLength` 1..=4294967295, `indentSize` within the typed indentation range; an out-of-range value throws `InvalidArg` with `<name> must be between N and M, got V`, `requireDocumentStart/End`, `allowDuplicateKeys`, `disabledRules`, `rules`, limits) and return `Diagnostic[]` sorted by location; a lone surrogate in a string argument or option throws (FR-034); unknown rule names or rule options in `rules` SHALL throw, yamllint rule names (`trailing-spaces`, `key-duplicates`, `anchors`) are accepted in `rules` and `disabledRules`, and `indentation` takes `spaces`, `indent-sequences` and `check-multi-line-strings`. `lint(source, config?, path?)` and `linter.lint(source, path?)` take an optional file path for per-rule `ignore` (relative to the process working directory; resolved only when a rule has `ignore`, through its parent when missing, and an unresolvable parent throws only then). The `rules` patch is applied first, then `maxLineLength`, `indentSize`, `requireDocument*`, `allowDuplicateKeys`, then `disabledRules`. `context` is filled from the BOM-free source. `null` as a rule option value SHALL throw, except `line-length.max`; a `null` rule entry keeps the rule's defaults (#797). | must |
| FR-010 | `Linter.withAllRules()` SHALL create a linter with the full default rule set. | should |
| FR-011 | `parseParallel`/`parseParallelAsync` SHALL preserve document order, run on the shared per-process pool, honor `ParallelConfig` (`threadCount`: omitted is auto, `0` sequential, `1..=128` a fixed pool; `minChunkSize`, `maxInputBytes`, `maxDocuments`, limits) and fall back to sequential parsing for single documents. They SHALL equal `safeLoadAll` in values, alias identity and errors (messages carry no `failed to parse YAML: ` prefix); a stream with no document gives `[]` (FR-031), and a document holding other whitespace (NBSP, U+3000) is kept (#830). `parseParallel` builds objects while later chunks are still being recorded, with a bounded look-ahead; `parseParallelAsync` rejects its promise for a lone surrogate (FR-034), records every tape first and releases its copy of the input before it builds objects ([[005-batch-parallel/spec]] FR-028, #876, #854, #961). | must |
| FR-012 | `processFiles`/`formatFiles`/`formatFilesInPlace` SHALL never throw for a per-file failure (including `document count exceeds N`); they SHALL report it in `errors` / per-file `error`. A lone surrogate in `paths[i]` or `baseDir` is not a per-file failure: the whole call throws before any file is touched (FR-034). `formatFilesInPlace` SHALL write atomically, refuse read-only files, and take a third argument `InPlaceOptions { hardLinks?: 'refuse'|'write', followSymlinks?: boolean, comments?: 'keep'|'strip', baseDir? }` whose omitted fields refuse hard links (Unix only) and symlinks and keep comments (`baseDir`: [[005-batch-parallel/spec]] FR-014); `formatFiles` takes a third argument `FormatFilesOptions { comments? }`; refused files are listed in `errors`, and another choice value throws `InvalidArg` (#812). Files are read into memory; `BatchConfig.mmapThreshold` no longer exists and `BatchConfig.sequentialThreshold` is rejected with `InvalidArg` (the batch cut-offs are fixed, [[005-batch-parallel/spec]] FR-011, #696); `workers` takes the same `0..=128` range as `threadCount`. An explicit `maxScanAhead` is final (no scaling, no retry). `formatFilesInPlace` writes each distinct target once, in turn, even when several targets (hard link, symlink) name one file; with `hardLinks: 'write'` a hard-linked file is written through, and an atomic-write failure is reported as a `'write'` `FileError` (`batch.spec.ts`, hard-link and symlink names of one file). | must |
| FR-013 | `BatchConfig`/`ParallelConfig` renamed option `maxInputSize` SHALL throw with a message pointing to `maxInputBytes`. | must |
| FR-014 | `version()` SHALL return the package version string (`"0.9.0"`). | must |
| FR-015 | The shipped `index.d.ts` SHALL describe the runtime: every option name, nullability, and return element type. Enums are regular `declare enum` (usable under `isolatedModules`, #778), `parseParallelAsync` returns `Promise<Array<unknown>>` (#779), removed options are typed `never` (#781), and lint declarations include `lint-directive` (#777) and every supported value (`quote-type: consistent`, `forbid: no`, severities and `enable`/`disable` in any letter case, #796). Rule names and option keys are drift-tested against the registry. CI type-checks and runs the README examples against the packed tarball (#820). `Diagnostic.code` is `LintDiagnosticCode`, the union of the rule names and `diagnostic-limit`; a drift test compares declared option values with the ones the runtime accepts (#827). | should |
| FR-016 | The package SHALL load a prebuilt binary only from files bundled in the package (no fallback to another npm package name, #802) and fail with a clear error where none exists: `main` is `main.js`, which on an unlisted platform throws `no prebuilt binary for <platform>-<arch>[-<libc>]; supported: ...` with the load error as `cause`; `package.json` `os` and `cpu` make npm refuse to install elsewhere (#800). | must |
| FR-017 | `safeDump*` SHALL dump a `BigInt` as a YAML integer (`5n` is `5`, `2n ** 70n` is `1180591620717411303424`), `-0` as `-0.0`, a `Set` as `!!set` with null members and a `Map` as a mapping; a `Set` or `Map` subclass SHALL be recognized by its built-in brand (also across realms), not by an overridden `Symbol.toStringTag`; an object that only claims the tag, a `Proxy` of a `Set` or `Map` included, SHALL fail with `cannot serialize to YAML: an object tagged <Set|Map> is not a <Set|Map> (incompatible receiver)` (#858). Boxed `String`, `Number`, `Boolean` and `BigInt` SHALL dump as their primitive (#834). | must |
| FR-018 | `safeLoad*` SHALL name a float mapping key like `String(number)` (`1e21` is `"1e+21"`, `.inf` is `"Infinity"`, `-0.0` is `"0"`), and key-collision errors SHALL spell it the same way. | must |
| FR-020 | WHEN a numeric option (`indent`, `workers`, `threadCount`, limits, `maxLineLength`, `indentSize`) is `NaN`, infinite, fractional, negative or out of range, THE SYSTEM SHALL throw `InvalidArg` with the shared message `<name> must be between N and M, got V` instead of wrapping or clamping; `null` throws `NumberExpected`. | must |
| FR-021 | WHEN Rust code panics inside an exported function (`safeLoad*`, `safeDump*`, `lint`, `Linter`, batch and parallel entry points), THE SYSTEM SHALL surface a catchable JavaScript error (`catch_unwind` at the N-API boundary) and not abort the process. | must |
| FR-022 | `safeDump*` SHALL bound conversion of host values by a dump budget (100 MiB of emitted text and 16 Mi nodes per call), so a shared-reference expansion throws instead of exhausting memory; dump failures throw rather than return partial text. | must |
| FR-019 | `safeDump*` SHALL escape U+0085, U+2028 and U+2029 in double-quoted output, write a flow-style key longer than 1024 characters as `? key` and quote a scalar containing `?` in flow context, and the output SHALL load back to the same data. | must |
| FR-023 | `safeDumpAll` SHALL charge the document count against the dump node budget before converting any document (the first is free), so a huge or sparse array fails without being copied ([[009-limits-security/spec]] FR-005, #813). | must |
| FR-024 | The npm package SHALL contain only the seven release binaries (linux x64 gnu and musl, linux arm64 gnu, darwin x64 and arm64, win32 x64 and arm64) and both license texts (#799, #814); a local `npm publish` SHALL fail when a bundled binary was built with test hooks. | must |
| FR-025 | WHEN an object, array, `Map` or `Set` graph contains itself THE SYSTEM SHALL write anchors and aliases through the core walker shared with Python ([[007-python-api/spec]] FR-029); a cycle through a mapping key or set member throws, and messages say "set members" or "mapping keys" (#374, #792). | must |
| FR-026 | WHEN two `Set` members are the same YAML value THE SYSTEM SHALL throw instead of dropping one (#822). | must |
| FR-027 | `LintConfig` SHALL accept `maxDiagnostics` (positive integer, default 10000); input over the 16 Mi lint-unit budget throws ([[003-lint/spec]] FR-093). The `schema` rule is not offered. | must |
| FR-028 | `safeLoad*`, `load*` and `parseParallel*` SHALL always build the object graph from the shared core host loader: an anchor and its aliases are one object (`[&a {x: 1}, *a]` gives `x[0] === x[1]`), and an alias to a collection still being defined is a cycle, so `JSON.stringify` of a result can throw. `<<` on such an alias, a `!!set` member value and a complex key SHALL fail. Non-recursive aliases are still charged against `maxAliasBytes` and `maxDepth`; the anchor-copy refusal no longer applies (#830). | must |
| FR-029 | `safeDump*` SHALL write any other iterable (generator, `map.values()`, `arguments`, `URLSearchParams`, an object with a `Symbol.iterator` method) as a sequence, dropping its own properties (#834). One node is charged per item and string text per chunk, so an endless iterator throws the size error and its `return()` is called. Items are drained in chunks of up to 4096, so an iterator MAY run up to 4095 items past the limit, and an exception it throws there reaches the caller instead of the limit error. WHEN one one-shot iterator is reached twice (also across the documents of one `safeDumpAll`) THE SYSTEM SHALL throw (`an iterator is referenced twice and can be read only once`). On Node 22.0-22.2 boxed and weak built-ins are recognised only from the same realm. | must |
| FR-030 | `safeDump*` SHALL write a `Date` (recognised by brand, also across realms and with a `null` or replaced prototype other than `Object.prototype`, #858) as its ISO 8601 string, charged to the dump budget; it loads back as a string. An invalid `Date` throws (#843). | must |
| FR-031 | WHEN a stream holds no document (empty, or only white space, comments, `...` markers or a byte order mark) THE SYSTEM SHALL return `[]` from `safeLoadAll`, `loadAll`, `parseParallel` and `parseParallelAsync` and `null` from `safeLoad` and `load`; a lone `---` is one `null` document (#844). | must |
| FR-032 | `safeDump` and `safeDumpAll` SHALL write the own enumerable string keys of an object only, in `Object.keys` order, reading each member by its key value, so a key holding NUL keeps its member and is written with an escape (#891). WHEN a key, `Map` key, `Set` member or string value holds a lone surrogate THE SYSTEM SHALL throw `cannot serialize to YAML: a string holds a lone surrogate U+XXXX at position N`, N being the UTF-16 index inside that string (#896). Each getter runs once and its exception reaches the caller unchanged. So inherited properties (a polluted `Object.prototype` included) are never written (#875). WHEN an object that is not plain has no such key THE SYSTEM SHALL throw `cannot serialize to YAML: a JavaScript <Name> instance has no own enumerable properties` instead of writing `{}` (#856); a `Proxy` answers with the prototype of its target. Plain means a `null` prototype or the `Object.prototype` of any realm. A built-in whose prototype is replaced by `Object.prototype` is read as a plain object: its own keys are written, and with none THE SYSTEM SHALL throw, except for a `WeakRef` or such an iterator or iterable (FR-008), written as `{}` (accepted deviation, #858). Arrays, iterables and the built-ins of FR-008, FR-017 and FR-030 keep their own rules. | must |
| FR-033 | A loader error SHALL carry the same message on the synchronous and asynchronous paths, with no napi status prefix (#842). | must |
| FR-034 | WHEN a string whose text the binding uses holds a lone surrogate (`yamlStr` of `safeLoad*`, `load*` and `parseParallel*`; `LoadOptions.filename` of `safeLoad*` and `load*`; `source` and `path` of `lint` and `Linter.lint`; `paths[i]` of the batch functions; `baseDir`; `disabledRules[i]`; a key or value string in `rules`; the `name` of `Mark`) THE SYSTEM SHALL throw `InvalidArg` `<name> holds a lone surrogate U+XXXX at position N` (N is the UTF-16 index; a string in `rules` is named `a string in rules`) instead of reading it as U+FFFD. `parseParallelAsync` SHALL reject its promise (a non-string `yamlStr` throws at the call), and a batch function SHALL reject the whole call before any file is touched. `safeDump*` keep FR-032 (#920). | must |
| FR-035 | WHEN `safeLoad`, `safeLoadAll`, `load` or `loadAll` throw an error about the document (syntax, keys, limits, input size) and `LoadOptions.filename` is set and not empty THE SYSTEM SHALL prefix the message with `<filename>: `. Unset or empty leaves the message unchanged, and errors about the arguments (option ranges, argument types, lone surrogates) are not prefixed (#940, breaking). | must |
| FR-036 | WHEN a loader closes a container that no `<<` can take any more ([[001-parse-validate/spec]] FR-058) THE SYSTEM SHALL drop what it keeps to merge it, and SHALL drop an inline merge source after its merge; anchored containers keep it for the whole load (#970). The handles made to set the elements, properties or members of a closed container SHALL be created in a handle scope of their own, closed with the container (#974). Values, alias identity and errors are unaffected, and no memory figure is contractual. Measured with release addons on 1,500 documents of 100 records, medians of interleaved runs of the pre-change and the changed build: macOS arm64 peak footprint, 31 runs, `parseParallelAsync` 254 to 213 MB and `parseParallel` 233 to 199 MB; Linux arm64 peak growth over the input, 15 runs, 147 to 98 MB and 133 to 73 MB. | must |

## 4. Key entities

| Entity | Notes |
|--------|-------|
| `LoadOptions` | `schema`, `allowDuplicateKeys` (accepted for compatibility, no effect), `filename` (FR-035), `maxDepth`, `maxAliasBytes`, `maxScanAhead`, `maxDocuments` |
| `DumpOptions` | `sortKeys`, `indent`, `defaultFlowStyle`, `explicitStart` |
| `BatchConfig` | `workers`, `maxInputBytes`, `indent`, `maxDepth`, `maxAliasBytes`, `maxScanAhead`, `maxDocuments` |
| `LintConfig` + `LintRulesConfig` | Rule patch typed by `lint-rules.d.ts` (kebab-case rule names and option keys, same as the CLI config file) |
| `Diagnostic` | `code`, `severity`, `message`, `span{start,end}{line,column,offset}`, `context?`, `suggestions[]` |
| `BatchConfig` / `BatchResult` / `BatchError` | Result shape `{ total, success, changed, failed, durationMs, errors[] }` (unchanged; read from the core getters, #697); `BatchError` is `{ path, error: FileError }` |
| `FormatResult`, `FileError`, `FileErrorKind` | `FormatResult` is `{ status: 'formatted', path, content } \| { status: 'failed', path, error: FileError }`; `FileError` is `{ kind, message }`, `kind` one of `'io'`, `'decode'`, `'parse'`, `'limit'`, `'format'`, `'emptyDocument'`, `'comments'`, `'write'`, `'threadPool'` (classified by the inner cause, so any limit is `'limit'`). Paths echo the UTF-8 input strings. |
| `Mark` | Constructible position holder (`new Mark(name, line, column)`, `toString()` gives `name:line:column`; a `name` with a lone surrogate throws, FR-034); not attached to any thrown error |
| Number model | JS `number` is an IEEE double: integers above 2^53 lose precision; integers beyond i64, decimal, hex or octal, load as exact decimal strings |

## 5. Edge cases

| Scenario | Expected behavior |
|----------|-------------------|
| `safeLoad('9007199254740993')` | `9007199254740992` (precision loss); see open questions |
| `safeLoad('9223372036854775808')`, `safeLoad('0x1ffffffffffffffffff')` | strings `'9223372036854775808'`, `'9444732965739290427391'` (exact) |
| `.inf`, `.nan`, `-.inf` | load as `Infinity`, `NaN`, `-Infinity` (JSON.stringify shows `null`) |
| `safeDump([Infinity, NaN, -0, undefined])` | `- .inf\n- .nan\n- -0.0\n- ~\n` |
| `safeDump(5n)`, `safeDump(2n ** 70n)` | `5\n`, `1180591620717411303424\n` |
| `safeDump(new (class extends Set { get [Symbol.toStringTag]() { return 'X' } })(['a']))` | `!!set\na: ~\n` (brand, not tag) |
| `safeLoad('# only a comment')`, `safeLoad('')` | `null`; `safeLoadAll('')` is `[]` |
| `safeDump(new Date(0))` | the string `1970-01-01T00:00:00.000Z` (loads back as a string) |
| `safeDump(new Date(NaN))`, `safeDump(new WeakRef({}))` | throws |
| `safeDump(Buffer.from('x'))` | throws "cannot serialize to YAML: a JavaScript Buffer has no YAML representation" |
| `safeLoad('a: \uD800')`, `processFiles(['\uDC00.yaml'])` | throws `InvalidArg` "yamlStr holds a lone surrogate U+D800 at position 3", "paths[0] holds ..." (FR-034) |
| UTF-8 BOM prefix | stripped |
| Options object with unknown keys | ignored (see open questions) |
| `null` for numeric options (`workers`, `indent`) | throws `NumberExpected`; omit the key instead |
| `safeDump(x, { width })`, `{ allowUnicode }`, `processFiles/formatFiles(.., { width })`, `{ sortKeys }` | throws `InvalidArg` "<name> was removed and is no longer accepted" |
| 100,001 documents via `safeLoadAll` | throws `document count exceeds 100000`; 100,000 load |

## 6. Success criteria

| ID | Metric | Target |
|----|--------|--------|
| SC-001 | `vitest` in `nodejs/` on a fresh `build:test` binary | 100% pass |
| SC-002 | Same fixtures through `safeLoad` and `fy convert json` | identical data (except the documented number model and object identity, FR-028) |
| SC-003 | Lint diagnostics vs `fy lint --format json` | identical code, line, column, severity |
| SC-004 | Inputs within limits | never abort the Node process; failures are thrown errors |
| SC-005 | Performance vs js-yaml | no contractual figure until a reproducible benchmark exists |

## 7. Non-goals

- js-yaml extension API: custom `Type`/`Schema` construction, `yaml.types`, `DEFAULT_SCHEMA`/`SAFE_SCHEMA` constants, `!!js/*` tags.
- Round-trip object editing (comments survive text formatting only, [[012-comment-preservation/spec]]); event/stream API.
- Browser/WASM target.
- Node < 22.

## 8. Agent boundaries

### Always
- Rebuild the `.node` binary (separate `CARGO_TARGET_DIR` when another build is running) before validating behavior.
- Build with `pnpm run build` (the scripts carry the loader and enum flags) and update `index.d.ts` and `lint-rules.d.ts` with every signature or rule change; keep `lint-rules.d.ts` aligned with the linter registry.
- Reuse core limit types; keep binding code limited to translation.

### Ask first
- Changing the integer representation (`bigint`/string) or error `code` contract.
- Adding async variants or new exports.

### Never
- Add a no-op option without documenting it as such.
- Execute or construct anything from YAML tags.

## 9. Open questions / Known deviations

| Topic | Current behavior (verified) | Question |
|-------|------------------------------|----------|
| Large integers (GAP-NODE-001) | Above 2^53 and within i64 silently rounded to a double; beyond i64 (any radix) returned as an exact decimal string | [NEEDS CLARIFICATION] `bigint`, string, or keep `number` with documentation? (X-14) **Proposed:** `bigint` for integers outside the safe range. |
| Comment loss in `formatFiles` (GAP-NODE-011) | Resolved by #764: both file formatters keep comments by default | closed |
| `allowDuplicateKeys`, `schema` (GAP-NODE-006) | Accepted, ignored; duplicates always collapse (first position, last value). `filename` names the input in load errors (FR-035, #940) | Throw for `allowDuplicateKeys: false` (js-yaml-like), or remove the options? (X-11) **Proposed:** opt-in strict loader; keep lint as the default reporter. |
| Error `code` and marks (GAP-NODE-005/008) | Loader/limit errors have no `code`; dump/lint use `GenericFailure`; option validation uses `InvalidArg`; `Mark` is never attached to errors | [NEEDS CLARIFICATION] Define an error contract (class, `code`, `line`, `column`) (X-13) **Proposed:** raise typed exceptions with marks; one error-code table for Node. |
| `safeDumpAll` leading marker (GAP-NODE-004) | No leading `---` (`'a: 1\n---\nb: 2\n'`); JSDoc/README show one | Fix docs or output |
| `load`/`dump` aliases (GAP-NODE-013) | No `dump`/`dumpAll` exports and the README no longer promises them (#795) | Add aliases? |
| Uneven limits (GAP-NODE-017) | `safeLoad*` has no `maxInputBytes`; `safeDump*` have no `maxDocuments` | Add the missing keywords |
| Unknown option keys (GAP-NODE-007) | Silently ignored on `LintConfig`, `BatchConfig`, `ParallelConfig` | Reject like `rules` entries? |
| Sync batch API (GAP-NODE-021) | `processFiles`/`formatFiles*` block the event loop | Provide `*Async` variants? |
| Typings drift (GAP-NODE-009) | Resolved by #827 (FR-015); `lint-rules.d.ts` stays hand-written, checked by drift tests | closed |
| Objects with hidden state on dump | A private-field-only instance throws (FR-032), as do cross-realm and proxied `WeakRef`, proxied `Date`, `Map` and `Set`. `null`-prototype `Date`, `Map` and `Set` keep their rules. A built-in re-prototyped to `Object.prototype` is read as a plain object (FR-032). A `null`-prototype object forged to pass the realm test counts as plain. On Node.js 22.0-22.2 boxed primitives, `WeakMap`, `WeakSet` and `Promise` are recognised only in the current realm with their own prototype | #856, #858 closed; accepted deviation |
| Lone surrogates in input | Every string input whose text is used throws (FR-032, FR-034); `comments`, `hardLinks` and `schema` choice values are rejected without a position. A non-string `path`, `paths[i]`, `baseDir`, `disabledRules[i]` or `Mark` `name` gives `StringExpected` with napi's `utf16 string` text | #891, #896, #920 closed |
| Lossy built-ins | Resolved by #824: boxed primitives dump as values; `WeakMap`, `WeakSet` and `Promise` throw (FR-008, FR-017) | closed |
| Test coverage (GAP-NODE-024) | Resolved by #976: `test:nodejs` runs the crate's Rust unit tests before `vitest` on every `Test NodeJS` leg ([[010-ci-tooling/spec]] FR-065); `edge-cases.spec.ts` runs again (#819) | closed |
| Memory of `parseParallelAsync` (#982) | #970 is closed; this is its remainder. Every tape is recorded before replay, so the tapes add to the peak of the replay. Rejected designs: replay in `resolve` from a bounded channel (blocks the event loop while the rayon pool is busy) and a dedicated producer outside the pool (loses `threadCount`). Untested: a producer that also records the chunks the pool has not started, and a builder that yields between callbacks. A new design keeps `threadCount` and parallel recording, and blocks the event loop no longer than today with a busy pool | open: #982 |
| Dump limit test timeout | `limits.spec.ts` dumps 100 MiB under its own 180 s timeout | #924 closed |
| Input size limit test timeout | The input size limit cases run under their own 60 s timeout instead of the default 5 s | #939 closed |
| Docs drift (GAP-NODE-018) | JSDoc package name `@fast-yaml/core`, README Node version and sample versions stale | Fix docs |
| Performance claims (GAP-NODE-025) | README 5-10x vs js-yaml has no reproducible benchmark | Which claims are contractual? (X-15) **Proposed:** latest minor only; add a reproducible benchmark before keeping speed claims. |
| ~~Core positions (#638)~~ | Resolved: core `SourcePosition` and linter `Location::new` take `OneBased`; the binding `Location` still checks with `try_new` and keeps `u32` getters | none, no binding API change |
| `unsafe_code` scope (#678, #725) | The `to_static` helper is an `unsafe fn` and, with `resolve`, carries an item-level `#[expect(unsafe_code)]` in `parallel.rs`; `rule_input.rs` keeps a module-level `#![expect(unsafe_code)]` for raw napi access, each block with a SAFETY comment; the `lint:unsafe-allow` CI task compares every occurrence with an exact allowlist | none |
| Symlinked parents in batch | Resolved by #826: pass `baseDir` to confine; without it parents are followed | closed |
| Prebuilt artifact | `nodejs/*.node` is an untracked build output and may predate HEAD | Rebuild before any parity check |
| Load time of the shared-graph loader (#840) | `parseParallel` records and builds in parallel (#854). #890 lowered `safeLoadAll` peak memory (0.41-0.61x of the pre-#840 build) and load time of mappings (flat 1.00x, nested 1.06x, within the 1.1x target). Strings of up to 22 bytes now load without an allocation (#902). Instructions per document are within 1.1x of the pre-change build for every measured shape (root scalar 1.078, root sequence 1.066, flat mapping 0.988, nested 1.005). **Known deviation:** the CPU-time target of 1.1x is not proven on an idle machine, because none was available: the ratio to `d7a8b16` was at most 1.09 at load 50-65 and up to 1.17 at load 100-236 (flow and nested sequences), while the instruction ratio stayed stable. #902 was closed with these figures and no code change. | #854, #890, #902 closed |

## 10. Parity with CLI / core

| Capability | CLI | Core | Node |
|------------|-----|------|------|
| Parse, YAML 1.2.2, dup-key rule | `fy parse` | yes | `safeLoad*` yes (integers: double) |
| Limits | flags + config (`--max-documents` is a flag only) | `ParseLimits` | options on every entry except `safeLoad*` input cap |
| Format | `fy format`, keeps comments by default | emitter | `safeDump` (data), `formatFiles` and `formatFilesInPlace` (keep comments by default) |
| Lint output | text, json, github, sarif, parsable | n/a | structured `Diagnostic[]` only (no formatter) |
| Lint config | `.fast-yaml.yaml` file | `LintConfig` | object, no discovery |
| Batch | globs, discovery, `-j` | `fast-yaml-parallel` | explicit paths, `workers` |
| Convert | `fy convert` | n/a | `JSON.stringify`/`JSON.parse` around load/dump |
| Python parity | n/a | n/a | same limits, lint model and batch shape as [[007-python-api/spec]]; differs in numbers, errors (no PyYAML classes) |

## 11. See also

- [[constitution]] — principles
- [[007-python-api/spec]] — sibling binding
- `nodejs/README.md`, `nodejs/__test__/` — fixtures
