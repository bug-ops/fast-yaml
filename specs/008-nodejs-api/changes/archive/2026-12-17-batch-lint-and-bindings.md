---
tags:
  - sdd
  - delta
created: 2026-12-17
status: merged
related:
  - "[[008-nodejs-api/spec]]"
---

# Delta: batch-lint-and-bindings (#840 #842 #843 #844)

## ADDED

- **FR-030**: `safeDump*` SHALL write a `Date` (recognised by brand, also across realms) as its ISO 8601 string, charged to the dump budget; it loads back as a string. An invalid `Date` throws (#843).
- **FR-031**: WHEN a stream holds no document (empty, or only white space, comments, `...` markers or a byte order mark) THE SYSTEM SHALL return `[]` from `safeLoadAll`, `loadAll`, `parseParallel` and `parseParallelAsync` and `null` from `safeLoad` and `load`; a lone `---` is one `null` document (#844).
- **FR-032**: A loader error SHALL carry the same message on the synchronous and asynchronous paths, with no napi status prefix (#842).

## MODIFIED

### FR-008

- Old: WHEN a value cannot be represented (function, `Buffer`, typed array, `DataView`, `ArrayBuffer`, `SharedArrayBuffer`, `RegExp`, `Error`, `WeakMap`, `WeakSet`, `Promise`, boxed `Symbol`, an async generator or iterator (#824), a cycle through a mapping key or set member, depth over 256 without a cycle), THE SYSTEM SHALL throw rather than emit lossy YAML (`a JavaScript <kind> has no YAML representation`, recognized by built-in brand) (#798).
- New: WHEN a value cannot be represented (function, `Buffer`, typed array, `DataView`, `ArrayBuffer`, `SharedArrayBuffer`, `RegExp`, `Error`, `WeakMap`, `WeakSet`, `WeakRef`, `Promise`, boxed `Symbol`, an async generator, iterator or other async iterable without `Symbol.iterator` (#824, #843), an invalid `Date`, a cycle through a mapping key or set member, depth over 256 without a cycle), THE SYSTEM SHALL throw rather than emit lossy YAML (`a JavaScript <kind> has no YAML representation`, recognized by built-in brand) (#798).

### FR-011

- Old: `parseParallel`/`parseParallelAsync` SHALL preserve document order, run on the shared per-process pool, honor `ParallelConfig` (`threadCount`: omitted is auto, `0` sequential, `1..=128` a fixed pool; `minChunkSize`, `maxInputBytes`, `maxDocuments`, limits) and fall back to sequential parsing for single documents. They SHALL equal `safeLoadAll` in values, alias identity and errors (messages carry no `failed to parse YAML: ` prefix); a stream of only space, tab, CR and LF gives `[]`, and a document holding other whitespace (NBSP, U+3000) is kept (#830).
- New: `parseParallel`/`parseParallelAsync` SHALL preserve document order, run on the shared per-process pool, honor `ParallelConfig` (`threadCount`: omitted is auto, `0` sequential, `1..=128` a fixed pool; `minChunkSize`, `maxInputBytes`, `maxDocuments`, limits) and fall back to sequential parsing for single documents. They SHALL equal `safeLoadAll` in values, alias identity and errors (messages carry no `failed to parse YAML: ` prefix); a stream with no document gives `[]` (FR-031), and a document holding other whitespace (NBSP, U+3000) is kept (#830).

## REMOVED

None.

## Deviations

- `Date`, `WeakRef` and async iterables: ISO string or throw (approved by the user).
- #840 load-time targets for `safeLoadAll` and `parseParallel` are partly missed; tracked in #854.
