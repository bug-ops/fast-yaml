---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[008-nodejs-api/spec]]"
---

# Delta: p2-p3-issue-batch (#879 #878 #881 #868 #880 #875 #856 #869 #876 #854)

## ADDED

- **FR-032**: `safeDump` and `safeDumpAll` SHALL write the own enumerable string keys of an object only, in `Object.keys` order, so inherited properties (a polluted `Object.prototype` included) are never written (#875). WHEN an object that is not plain has no such key THE SYSTEM SHALL throw `cannot serialize to YAML: a JavaScript <Name> instance has no own enumerable properties` instead of writing `{}` (#856); a `Proxy` answers with the prototype of its target. Plain means a `null` prototype or the `Object.prototype` of any realm. Arrays, iterables and the built-ins of FR-008, FR-017 and FR-030 keep their own rules.

## MODIFIED

### FR-011

- Old: | FR-011 | `parseParallel`/`parseParallelAsync` SHALL preserve document order, run on the shared per-process pool, honor `ParallelConfig` (`threadCount`: omitted is auto, `0` sequential, `1..=128` a fixed pool; `minChunkSize`, `maxInputBytes`, `maxDocuments`, limits) and fall back to sequential parsing for single documents. They SHALL equal `safeLoadAll` in values, alias identity and errors (messages carry no `failed to parse YAML: ` prefix); a stream with no document gives `[]` (FR-031), and a document holding other whitespace (NBSP, U+3000) is kept (#830). | must |
- New: | FR-011 | `parseParallel`/`parseParallelAsync` SHALL preserve document order, run on the shared per-process pool, honor `ParallelConfig` (`threadCount`: omitted is auto, `0` sequential, `1..=128` a fixed pool; `minChunkSize`, `maxInputBytes`, `maxDocuments`, limits) and fall back to sequential parsing for single documents. They SHALL equal `safeLoadAll` in values, alias identity and errors (messages carry no `failed to parse YAML: ` prefix); a stream with no document gives `[]` (FR-031), and a document holding other whitespace (NBSP, U+3000) is kept (#830). `parseParallel` builds objects while later chunks are still being recorded, with a bounded look-ahead; `parseParallelAsync` records every tape first ([[005-batch-parallel/spec]] FR-028, #876, #854). | must |

### Known deviations: hidden state, keys

- Old: | Objects with hidden state on dump | A class instance with only private fields and a `WeakRef` from another realm are written as `{}` | open, #856, #858 |
- New: | Objects with hidden state on dump | A private-field-only instance throws (FR-032), as do cross-realm and proxied `WeakRef` and proxied `Date` (with the FR-032 message, not the one of a same-realm `WeakRef`). A `null`-prototype `Date` still writes `{}`, a proxied `Map` or `Set` throws a raw `TypeError`, and a `null`-prototype object forged to pass the realm test counts as plain | #856 closed; open, #858 |
| Keys that do not survive dumping | A lone-surrogate key loses its value and a key holding NUL fails | open, #891 |

### Known deviations: load time

- Old: | Load time of the shared-graph loader (#840) | `safeLoadAll` over 50k small documents and `parseParallel` stay above the targets set for #840 (about 128-131 ms against 110-112 ms, 9.8-10.1 ms against 6.6 ms before #830); the Python footprint target is met | open, #854 |
- New: | Load time of the shared-graph loader (#840) | `parseParallel` records and builds in parallel (#854). `safeLoadAll` stays above the 1.1x load-time target on two shapes | #854 closed; open, #890 |

## REMOVED

None.

## Deviations

- Keys come from a captured `Object.keys` instead of `get_all_property_names`, whose napi 3.17.0 `KeyFilter` cannot combine filters (approver: architect).
