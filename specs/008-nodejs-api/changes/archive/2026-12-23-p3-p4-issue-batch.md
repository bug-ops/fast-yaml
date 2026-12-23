---
tags:
  - sdd
  - delta
created: 2026-12-23
status: merged
related:
  - "[[008-nodejs-api/spec]]"
---

# Delta: p3-p4-issue-batch (#920 #924)

## ADDED

- | FR-034 | WHEN a string whose text the binding uses holds a lone surrogate (`yamlStr` of `safeLoad*`, `load*` and `parseParallel*`; `source` and `path` of `lint` and `Linter.lint`; `paths[i]` of the batch functions; `baseDir`; `disabledRules[i]`; a key or value string in `rules`; the `name` of `Mark`) THE SYSTEM SHALL throw `InvalidArg` `<name> holds a lone surrogate U+XXXX at position N` (N is the UTF-16 index; a string in `rules` is named `a string in rules`) instead of reading it as U+FFFD. `parseParallelAsync` SHALL reject its promise (a non-string `yamlStr` throws at the call), and a batch function SHALL reject the whole call before any file is touched. `safeDump*` keep FR-032 (#920). | must |

## MODIFIED

### FR-001

- Old: | FR-001 | WHEN `safeLoad`/`load`/`safeLoadAll`/`loadAll` receive a string, THE SYSTEM SHALL parse it under YAML 1.2.2 core-schema rules identical to the CLI/core. | must |
- New: | FR-001 | WHEN `safeLoad`/`load`/`safeLoadAll`/`loadAll` receive a string, THE SYSTEM SHALL parse it under YAML 1.2.2 core-schema rules identical to the CLI/core; a string holding a lone surrogate throws (FR-034). | must |

### FR-009

- Old: | FR-009 | `lint`/`Linter.lint` SHALL accept `LintConfig` (`maxLineLength` 1..=4294967295, `indentSize` within the typed indentation range; an out-of-range value throws `InvalidArg` with `<name> must be between N and M, got V`, `requireDocumentStart/End`, `allowDuplicateKeys`, `disabledRules`, `rules`, limits) and return `Diagnostic[]` sorted by location; unknown rule names or rule options in `rules` SHALL throw, yamllint rule names (`trailing-spaces`, `key-duplicates`, `anchors`) are accepted in `rules` and `disabledRules`, and `indentation` takes `spaces`, `indent-sequences` and `check-multi-line-strings`. `lint(source, config?, path?)` and `linter.lint(source, path?)` take an optional file path for per-rule `ignore` (relative to the process working directory; resolved only when a rule has `ignore`, through its parent when missing, and an unresolvable parent throws only then). The `rules` patch is applied first, then `maxLineLength`, `indentSize`, `requireDocument*`, `allowDuplicateKeys`, then `disabledRules`. `context` is filled from the BOM-free source. `null` as a rule option value SHALL throw, except `line-length.max`; a `null` rule entry keeps the rule's defaults (#797). | must |
- New: | FR-009 | `lint`/`Linter.lint` SHALL accept `LintConfig` (`maxLineLength` 1..=4294967295, `indentSize` within the typed indentation range; an out-of-range value throws `InvalidArg` with `<name> must be between N and M, got V`, `requireDocumentStart/End`, `allowDuplicateKeys`, `disabledRules`, `rules`, limits) and return `Diagnostic[]` sorted by location; a lone surrogate in a string argument or option throws (FR-034); unknown rule names or rule options in `rules` SHALL throw, yamllint rule names (`trailing-spaces`, `key-duplicates`, `anchors`) are accepted in `rules` and `disabledRules`, and `indentation` takes `spaces`, `indent-sequences` and `check-multi-line-strings`. `lint(source, config?, path?)` and `linter.lint(source, path?)` take an optional file path for per-rule `ignore` (relative to the process working directory; resolved only when a rule has `ignore`, through its parent when missing, and an unresolvable parent throws only then). The `rules` patch is applied first, then `maxLineLength`, `indentSize`, `requireDocument*`, `allowDuplicateKeys`, then `disabledRules`. `context` is filled from the BOM-free source. `null` as a rule option value SHALL throw, except `line-length.max`; a `null` rule entry keeps the rule's defaults (#797). | must |

### FR-011

- Old: | FR-011 | `parseParallel`/`parseParallelAsync` SHALL preserve document order, run on the shared per-process pool, honor `ParallelConfig` (`threadCount`: omitted is auto, `0` sequential, `1..=128` a fixed pool; `minChunkSize`, `maxInputBytes`, `maxDocuments`, limits) and fall back to sequential parsing for single documents. They SHALL equal `safeLoadAll` in values, alias identity and errors (messages carry no `failed to parse YAML: ` prefix); a stream with no document gives `[]` (FR-031), and a document holding other whitespace (NBSP, U+3000) is kept (#830). `parseParallel` builds objects while later chunks are still being recorded, with a bounded look-ahead; `parseParallelAsync` records every tape first ([[005-batch-parallel/spec]] FR-028, #876, #854). | must |
- New: | FR-011 | `parseParallel`/`parseParallelAsync` SHALL preserve document order, run on the shared per-process pool, honor `ParallelConfig` (`threadCount`: omitted is auto, `0` sequential, `1..=128` a fixed pool; `minChunkSize`, `maxInputBytes`, `maxDocuments`, limits) and fall back to sequential parsing for single documents. They SHALL equal `safeLoadAll` in values, alias identity and errors (messages carry no `failed to parse YAML: ` prefix); a stream with no document gives `[]` (FR-031), and a document holding other whitespace (NBSP, U+3000) is kept (#830). `parseParallel` builds objects while later chunks are still being recorded, with a bounded look-ahead; `parseParallelAsync` rejects its promise for a lone surrogate (FR-034) and records every tape first ([[005-batch-parallel/spec]] FR-028, #876, #854). | must |

### FR-012

- Old: | FR-012 | `processFiles`/`formatFiles`/`formatFilesInPlace` SHALL never throw for a per-file failure (including `document count exceeds N`); they SHALL report it in `errors` / per-file `error`. `formatFilesInPlace` SHALL write atomically, refuse read-only files, and take a third argument `InPlaceOptions { hardLinks?: 'refuse'|'write', followSymlinks?: boolean, comments?: 'keep'|'strip', baseDir? }` whose omitted fields refuse hard links (Unix only) and symlinks and keep comments (`baseDir`: [[005-batch-parallel/spec]] FR-014); `formatFiles` takes a third argument `FormatFilesOptions { comments? }`; refused files are listed in `errors`, and another choice value throws `InvalidArg` (#812). Files are read into memory; `BatchConfig.mmapThreshold` no longer exists and `BatchConfig.sequentialThreshold` is rejected with `InvalidArg` (the batch cut-offs are fixed, [[005-batch-parallel/spec]] FR-011, #696); `workers` takes the same `0..=128` range as `threadCount`. An explicit `maxScanAhead` is final (no scaling, no retry). `formatFilesInPlace` writes each distinct target once, in turn, even when several targets (hard link, symlink) name one file; with `hardLinks: 'write'` a hard-linked file is written through, and an atomic-write failure is reported as a `'write'` `FileError` (`batch.spec.ts`, hard-link and symlink names of one file). | must |
- New: | FR-012 | `processFiles`/`formatFiles`/`formatFilesInPlace` SHALL never throw for a per-file failure (including `document count exceeds N`); they SHALL report it in `errors` / per-file `error`. A lone surrogate in `paths[i]` or `baseDir` is not a per-file failure: the whole call throws before any file is touched (FR-034). `formatFilesInPlace` SHALL write atomically, refuse read-only files, and take a third argument `InPlaceOptions { hardLinks?: 'refuse'|'write', followSymlinks?: boolean, comments?: 'keep'|'strip', baseDir? }` whose omitted fields refuse hard links (Unix only) and symlinks and keep comments (`baseDir`: [[005-batch-parallel/spec]] FR-014); `formatFiles` takes a third argument `FormatFilesOptions { comments? }`; refused files are listed in `errors`, and another choice value throws `InvalidArg` (#812). Files are read into memory; `BatchConfig.mmapThreshold` no longer exists and `BatchConfig.sequentialThreshold` is rejected with `InvalidArg` (the batch cut-offs are fixed, [[005-batch-parallel/spec]] FR-011, #696); `workers` takes the same `0..=128` range as `threadCount`. An explicit `maxScanAhead` is final (no scaling, no retry). `formatFilesInPlace` writes each distinct target once, in turn, even when several targets (hard link, symlink) name one file; with `hardLinks: 'write'` a hard-linked file is written through, and an atomic-write failure is reported as a `'write'` `FileError` (`batch.spec.ts`, hard-link and symlink names of one file). | must |

### FR-033 (was the second FR-032)

- Old: | FR-032 | A loader error SHALL carry the same message on the synchronous and asynchronous paths, with no napi status prefix (#842). | must |
- New: | FR-033 | A loader error SHALL carry the same message on the synchronous and asynchronous paths, with no napi status prefix (#842). | must |

### Key entity: Mark

- Old: | `Mark` | Constructible position holder (`new Mark(name, line, column)`, `toString()` gives `name:line:column`); not attached to any thrown error |
- New: | `Mark` | Constructible position holder (`new Mark(name, line, column)`, `toString()` gives `name:line:column`; a `name` with a lone surrogate throws, FR-034); not attached to any thrown error |

### Known deviation: lone surrogates

- Old: | Lone surrogates in input | `safeDump*` throws (FR-032, #896); `safeLoad` and other `String` inputs silently replace a lone surrogate with U+FFFD | #891, #896 closed; open, #920 |
- New: | Lone surrogates in input | Every string input whose text is used throws (FR-032, FR-034); `LoadOptions.filename` is never read; `comments`, `hardLinks` and `schema` choice values are rejected without a position. A non-string `path`, `paths[i]`, `baseDir`, `disabledRules[i]` or `Mark` `name` gives `StringExpected` with napi's `utf16 string` text | #891, #896, #920 closed |

### Known deviation: dump limit test timeout

- Old: | Dump limit test timeout | `limits.spec.ts` dumps 100 MiB under the 60 s default timeout and can time out on a loaded machine | open, #924 |
- New: | Dump limit test timeout | `limits.spec.ts` dumps 100 MiB under its own 180 s timeout | #924 closed |

## REMOVED

None.

## Deviations

- A non-string `path`, `paths[i]`, `baseDir`, `disabledRules[i]` or `Mark` `name` still gives `StringExpected`, with the text ``Failed to convert napi `utf16 string` into rust type `String` `` (#920).
- The loader-error requirement was renumbered from the duplicate FR-032 to FR-033: every reference to FR-032 in the spec means the own-keys requirement. Archived deltas keep the old number.
