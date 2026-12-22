---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[014-schema-validation/spec]]"
---

# Delta: p2-p3-issue-batch (#879 #878 #881 #868 #880 #875 #856 #869 #876 #854)

## ADDED

None.

## MODIFIED

### FR-005

- Old: | FR-005 | A schema named by a **discovered** config SHALL also be inside that config's directory, use only patterns of the linear-time `regex` engine (no look-around or backreferences; 1 MiB compiled size each), contain no `$dynamicRef` or `$recursiveRef`, and apply at most 10 000 subschemas to one value and 1 000 000 during the static check (`SchemaError::{Outside, Costly, Compile}`). Its patterns SHALL also fit a total compiled-pattern memory bound, refused as `SchemaError::Costly` at load: the estimate per pattern (the `$ref`'d files included) is 8 KiB + 2 x the regex-automata `meta::Regex` memory + 2 x the dense DFA memory, taken from the engine's own parse after the ECMA 262 translation of `jsonschema-regex` (a pattern the engine does not build costs 8 KiB; a `^X{m,n}$` over one character class builds no engine and costs the validator node only), and the sum is limited to 512 MiB. A pattern whose dense DFA exceeds 256 KiB, or whose Unicode word-boundary (`\b`, `\B`) NFA has more than 64 states, is refused as not searchable at a bounded rate; a Unicode word-boundary pattern within 64 states is accepted and its scanned bytes are weighted x64 (FR-008). |
- New: | FR-005 | A schema named by a **discovered** config SHALL also be inside that config's directory, use only patterns of the linear-time `regex` engine (no look-around or backreferences; 1 MiB compiled size each), contain no `$dynamicRef` or `$recursiveRef`, and apply at most 10 000 subschemas to one value and 1 000 000 during the static check (`SchemaError::{Outside, Costly, Compile}`). Its patterns SHALL also fit a total compiled-pattern memory bound, refused as `SchemaError::Costly` at load: the estimate per pattern (the `$ref`'d files included) is 8 KiB + 2 x the regex-automata `meta::Regex` memory + 2 x the dense DFA memory, taken from the engine's own parse after the ECMA 262 translation of `jsonschema-regex` (a pattern the engine does not build costs 8 KiB; a `^X{m,n}$` over one character class builds no engine and costs the validator node only), and the sum is limited to 512 MiB. A pattern whose dense DFA exceeds 256 KiB is refused as not searchable at a bounded rate. A Unicode word-boundary (`\b`, `\B`) pattern is accepted whatever its NFA size; its scanned bytes are weighted by max(64, NFA states) (FR-008a) and its estimate includes the one-pass DFA (#881). |

### FR-008a

- Old: | FR-008a | The scan budget of FR-008 SHALL also charge the bytes that `pattern`, `patternProperties` and `propertyNames` patterns scan: for each string value and mapping key, its length x the weighted number of patterns applied to it (weight 1; 64 for a Unicode word-boundary pattern), summed over the file. More than 512 MiB refuses the file before validating; an invalid file is scanned a second time to list its errors, so it counts double and is refused above 256 MiB (`listing why needs more than 268435456 bytes scanned by patterns`) (#872, #873). | must |
- New: | FR-008a | The scan budget of FR-008 SHALL charge, summed over the file and times its weight, what keywords read of a value, rescans by `unevaluated*` included (#872, #873, #879, #878). **Strings and keys**: `pattern`, `patternProperties`, `propertyNames` (weight 1; max(64, NFA states) for a Unicode word-boundary pattern); `format` (`regex` 16; `email`, `uri`, `uri-reference`, `uri-template`, `iri`, `iri-reference`, `json-pointer`, `relative-json-pointer` 4; `date-time`, `duration`, `time` 1; `date`, `hostname`, `ipv4`, `ipv6`, `uuid` 0); `contentEncoding` base-N 1; `contentMediaType: application/json` 64; a string `const` 1; an `enum` of strings (and `null`) 1, a mixed `enum` once per string option; a lone `minLength` or `maxLength` 1 only where `jsonschema` counts code points, a pair of both on every string. `format: regex` additionally charges, per name (`(?<` and `\k`), 16 x its `(` and `\` count plus a sixteenth of its length. **Containers**: `uniqueItems` 2 x (string and key bytes + 16 x nodes); a `const` or `enum` option that is an array or object, bytes + nodes. **Integers beyond 64 bits**, per digit: `multipleOf` 16, `type: integer` 8, each bound and numeric `const`/`enum` option 1. More than 512 MiB refuses the file before validating (`the file needs more than 536870912 bytes scanned by pattern, format and other length-dependent checks`); an invalid file is scanned a second time to list its errors, so it is refused above 256 MiB. | must |

### Budget arithmetic and open items (section 5)

- Old: Known limits of the pattern budget (X-23 stays open, [[cross-feature-open-questions]]):

- The memory of the bounded backtracker (visited set up to 256 KiB per pattern, proportional to the haystack) is not statically bounded; measured peaks stay under the bound in the tested families.
- `unevaluatedProperties` rescans (#878) and `format` and other length-dependent keywords (#879) are NOT charged to the scan budget.
- A Unicode word-boundary pattern whose NFA has more than 64 states (for example `^[\p{L}]+\b`) is refused whatever its real cost (#881). Length patterns such as `^.{1,256}$`, `^\S{1,255}$` and `^.{0,1024}$` are accepted: `jsonschema` checks the character count without building a regex, so they cost the 8 KiB validator node and scan at weight 1.
- The limits are calibrated on few real patterns (see Budget arithmetic); a Unicode word-boundary pattern within 64 states can still cost seconds per 256 MiB weighted.
- New: Known limits of the discovered-schema budgets (X-23 stays open, [[cross-feature-open-questions]]):

- The memory of the bounded backtracker (visited set up to 256 KiB per pattern, proportional to the haystack) is not statically bounded; measured peaks stay under the bound in the tested families.
- Conservative refusal: a schema found by discovery that closes recursion composed with `anyOf`/`oneOf` under `unevaluatedProperties` is charged as the marking walk (about 9x per node level, times the number of nodes). Ordinary tagged-union trees are refused from about 8 levels (depth 8 with fan-out 2, 511 nodes, is refused; depth 6 with fan-out 3, 1,093 nodes, is accepted) and a single chain from about 14. `--schema` and `--config` are unaffected, and the same union written with `if`/`then`/`else` is accepted (#888).
- The limits are calibrated on few real patterns (see Budget arithmetic); a Unicode word-boundary pattern can still cost seconds per 256 MiB weighted.

Budget arithmetic also gains the subschema weights, the `patternProperties` charge per mapping, the `unevaluated*` rescan rule and JSON-escaped text bytes.

## REMOVED

- Known gaps #878, #879, #881 (fixed): `unevaluated*` rescans and length-dependent keywords uncharged; word-boundary patterns over 64 NFA states refused.

## Deviations

- `const`/`enum` on arrays and objects charge `bytes + nodes` of the instance; a mixed `enum` weighs its string options (#879) (approver: architect).
- Length bounds are charged as `jsonschema` counts: a lone bound where code points are counted, a pair on every string (approver: architect).
- `date`, `hostname`, `ipv4`, `ipv6`, `uuid` weigh 0; new module `rules/schema/scans.rs`; the memory estimate includes the one-pass DFA of word-boundary patterns (approver: architect).
- `format: regex` is charged by pairs of names and groups, integers beyond 64 bits per digit (approver: architect).
- Long names and numbers of a schema add applications; every `dependentRequired`/`dependencies` entry is charged (approver: user).
- Errors are estimated by the JSON length of copied text; each `patternProperties` pattern costs a mapping application (approver: user).
