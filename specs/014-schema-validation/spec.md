---
aliases:
  - Schema validation
tags:
  - sdd
  - spec
  - lint
created: 2026-12-13
status: implemented
related:
  - "[[constitution]]"
  - "[[003-lint/spec]]"
---

# Feature: JSON Schema validation

> [!info] Basis
> Issue #766. Code: linter `rules/schema.rs` and `rules/schema/cost.rs` (cargo feature `schema`), CLI `--schema`.

## 1. Goal and non-goals

Report where a YAML document breaks a local JSON Schema, with a source position, without letting an untrusted project read other files or stall the linter.

Non-goals: fetching schemas over the network, Kubernetes or OpenAPI awareness, a binding API (`schema` is not offered by Python or Node.js).

## 2. Functional requirements

| ID | Requirement |
|----|-------------|
| FR-001 | WHEN `--schema FILE` or the config key `rules.schema.path` (exactly that one option; relative to the declaring file; inherited through `extends`; the flag wins) is set THE SYSTEM SHALL validate every document and report each violation as an `error` with code `schema`, placed at the offending node or its nearest ancestor with a position. |
| FR-002 | The rule SHALL NOT be one of the 25 built-ins and reports nothing without a schema. |
| FR-003 | Schema files (root and each `$ref` target) SHALL be regular files of at most 4 MiB; `$ref` SHALL resolve only to files inside the schema's directory after symlinks, every other scheme is refused. A `$ref` in a `then` or `else` without `if`, which the validator ignores, is not followed by the builds and the cost check of a schema unless a JSON pointer or an `$anchor` leads there (#965); the search that reads the files after a failed build does follow it. This applies to all schemas. |
| FR-004 | A schema that cannot be read, is not JSON, does not compile or is refused SHALL fail the command (exit 1) before linting. A panic of the validator build counts as not compiling (`SchemaError::Compile`), in `fy lint` and `fy lsp` alike (#980): `jsonschema` 0.66.1 panics on a `$ref` to an anchor where two resources are declared under one URI, which is then reported as the clash of FR-009, or else as `the validator failed on this schema; look for an $id or $anchor declared twice`. The panic message still goes to stderr, and a library consumer built with `panic = "abort"` cannot be protected. |
| FR-005 | A schema named by a **discovered** config SHALL also be inside that config's directory, use only patterns of the linear-time `regex` engine (no look-around or backreferences; 1 MiB compiled size each), contain no `$dynamicRef` or `$recursiveRef`, and apply at most 10 000 subschemas to one value and 1 000 000 during the static check (`SchemaError::{Outside, Costly, Compile}`). Its patterns SHALL also fit a total compiled-pattern memory bound, refused as `SchemaError::Costly` at load: the estimate per pattern (the `$ref`'d files included) is 8 KiB + 2 x the regex-automata `meta::Regex` memory + 2 x the dense DFA memory, taken from the engine's own parse after the ECMA 262 translation of `jsonschema-regex` (a pattern the engine does not build costs 8 KiB; a `^X{m,n}$` over one character class builds no engine and costs the validator node only), and the sum is limited to 512 MiB. A pattern whose dense DFA exceeds 256 KiB is refused as not searchable at a bounded rate. WHEN such a schema does not compile and its patterns are refused THE SYSTEM SHALL report the same refusal on every run (#963): the first met when the root and then every referenced file are charged in the order of their URIs, whatever else fails and however large the files are. Where JSON pointers into one file lead to different further files, which of them are read, and so the refusal, can differ from run to run. A Unicode word-boundary (`\b`, `\B`) pattern is accepted whatever its NFA size; its scanned bytes are weighted by max(64, NFA states) (FR-008a) and its estimate includes the one-pass DFA (#881). |
| FR-006 | A schema named by `--schema` or `--config` is trusted: any location, backtracking regex bounded per match (1 000 000 steps), no cost check, so CPU time is not bounded. |
| FR-007 | Violation messages are truncated to the diagnostic echo limit and no more of a message than that is kept; the message of a `const` violation is formatted once per expected value and check (#846). Findings obey inline directives and the diagnostic cap. |
| FR-008 | For a schema of a **discovered** config THE SYSTEM SHALL check each file before listing errors, in this order, and report a refusal as one `schema` error at 1:1 (`schema validation refused: <reason> (discovered config); pass --config or --schema`): (a) more than 50,000,000 applications (the visits of marking walks and composed `allOf` member names included, see Budget arithmetic) summed over the documents of the file, refused unless the read meter of FR-008b finds every document valid (as is a file over the scan budget of FR-008a), (b) more than 2,000,000 applications summed over the documents, (c) listing the errors once would take more than 25,000,000 applications or 256 MiB of scanned bytes, where a failing `anyOf` or `oneOf` applies everything below it once more (#893), or (d) a retained-bytes estimate above 1 GiB for any one document, all refused only if a document does not match (checked without building errors), with `the file does not match the schema, and listing why needs more than N schema applications` or `N bytes of errors`. WHEN only the composed names take a file over a file budget, the reason is `the `allOf` branches of the schema list too many member names`. A stream with no document is not validated. `--schema` and `--config` schemas are never refused (#832, #839). | must |
| FR-008a | The scan budget of FR-008 SHALL charge, summed over the file and times its weight, what keywords read of a value, rescans by `unevaluated*` included (#872, #873, #879, #878). **Member names** (#894): each member of a mapping costs, for each time an applied subschema with `properties` looks it up, one unit and one more per 8 names listed there; a name longer than 16 bytes also costs one unit per 32 bytes it may be compared with in full. **Strings and keys**: `pattern`, `patternProperties`, `propertyNames` (weight 1; max(64, NFA states) for a Unicode word-boundary pattern); `format` (`regex` 16; `email`, `uri`, `uri-reference`, `uri-template`, `iri`, `iri-reference`, `json-pointer`, `relative-json-pointer` 4; `date-time`, `duration`, `time` 1; `date`, `hostname`, `ipv4`, `ipv6`, `uuid` 0); `contentEncoding` base-N 1; `contentMediaType: application/json` 64; a string `const` 1; an `enum` of strings (and `null`) 1, a mixed `enum` once per string option; a lone `minLength` or `maxLength` 1 only where `jsonschema` counts code points, a pair of both on every string. `format: regex` additionally charges, per name (`(?<` and `\k`), 16 x its `(` and `\` count plus a sixteenth of its length. **Containers**: `uniqueItems` 2 x (string and key bytes + 16 x nodes); a `const` or `enum` option that is an array or object, bytes + nodes. **Integers beyond 64 bits**, per digit: `multipleOf` 16, `type: integer` 8, each bound and numeric `const`/`enum` option 1. More than 512 MiB refuses the file (`the file needs more than 536870912 bytes scanned by pattern, format and other length-dependent checks`) unless the read meter of FR-008b finds every document valid; listing the errors of an invalid file reads the values again, and once more for each failing `anyOf` or `oneOf` above them, so it is refused when listing once would scan more than 256 MiB (#893). | must |
| FR-008b | WHEN a file of a **discovered** config is over bound (a) of FR-008 or over the 512 MiB of FR-008a THE SYSTEM SHALL validate it through a read meter, provided no path of it can nest more than 256 schemas (#895) and reading each of its values once, with no outer `unevaluated*` walk, is within 512 MiB (composed `allOf` names included) (#949). One meter serves the whole file. Its units come only from the bounds the file is over: (50,000,000 - composed `allOf` names) / P for applications, P being the largest static charge of one value of any document with no outer walk; (512 MiB - composed `allOf` name bytes) / S, at most 50,000,000, for scanned bytes, S being the most that one value and its key are scanned for with no outer walk; the smaller of the two when both are over. It takes a unit before each document root and at least one for every value read, and `const`, `enum` and `uniqueItems` pay for the subtree they read. The run stops at the first document that does not match or that the units do not last for. Every document valid: the file is accepted and reports nothing. A document that does not match: `the file does not match the schema, and listing why needs more than` `2000000 schema applications` when the file is over bound (a), otherwise `268435456 bytes scanned by pattern, format and other length-dependent checks`. Units exhausted: the refusal of the bound the file is over, or, over both, of the one that gave fewer units. A document without a JSON form, a run that cannot be set up, or a file that is not metered: the refusal of bound (a) if over it, otherwise of FR-008a. The static walk stops once the values read once are over 512 MiB, and also counts the length bounds it examines on strings and keys, and past 50,000,000 refuses as bound (a) without metering. The metered validator is built once per schema, the first time a file needs it, from the files read at load (nothing is retrieved later), and the build and run use a dedicated 16 MiB thread. `--schema` and `--config` schemas are unaffected. | must |
| FR-009 | WHEN one file or two files of a schema (the root and its `$ref` targets) declare one resolved id (`$id`, or `id` in draft 4) for schemas that differ in content or effective draft THE SYSTEM SHALL refuse to load it (`SchemaError::Compile`, `id '<id>' is declared by both '<file>' and '<file>' with different schemas`, or `id '<id>' is declared twice in '<file>' with different schemas`, naming the smallest such id), for every schema, trusted or discovered, and before any other compile error (#923, #943). Ids are read under subschema keywords and where a `$ref` JSON pointer leads, entering each `$id` the pointer passes as the resolver does; the retrieval URI of a file counts as declared by it. Identical copies under one draft SHALL load, and one file served under several URIs is not a duplicate. WHEN copies of one id differ only in the order of their keys THE SYSTEM SHALL compile the schema files, root included, with sorted keys, so that messages that print the schema are the same on every run. IF the build fails and the files read again exceed the recovery bound in total (64 MiB, 16 times the per-file limit, for a schema named by `--schema` or `--config`; 4 MiB for a schema of a discovered config) THEN THE SYSTEM SHALL report the build error without the check, and SHALL NOT run the second build of FR-010 and FR-011 (#975). | must |
| FR-010 | WHEN a `$ref` names an `$id` embedded in a referenced file THE SYSTEM SHALL resolve it (#942). Exceptions: an `$id` that only a JSON pointer leads to (one under a keyword that holds no subschema) does not resolve, from the same file or another one, and after a failed first build nothing is resolved this way when the referenced files exceed the recovery bound of FR-009. For a discovered config, every second build of a schema charges the patterns of the root and of each file read again to its own budget with the limit of FR-005. WHEN that second build finds no resource for an id that a file of the schema declares THE SYSTEM SHALL report `id '<id>' is declared in '<file>' under a keyword that holds no subschema, where only a JSON pointer leads, so a $ref to the id does not resolve; refer to it by that pointer, or move the schema under $defs (definitions before draft 2019-09)` (#952), also for a `$ref` to a fragment of the id. IF the second build does not run, or nothing leads to the subschema so that the id is never read, THEN the build error is reported as it is. | must |
| FR-011 | WHEN a schema does not load because several of its references fail THE SYSTEM SHALL report the same one on every run (#959), provided the referenced files total at most 4 MiB (counted as in FR-009): of the `$ref`s whose target cannot be retrieved, that of the URI that sorts first; WHEN the build stopped at a `$ref`, `$id` or `$schema` that is no URI reference, the failure of the one whose file, then text, sorts first, wherever a JSON pointer leads to it among the files read up to the failure, and not one in a `then` or `else` without `if` that no reference selects (#965); WHEN it stopped at an unknown meta-schema, that of the `$schema` of the file that sorts first, by path, among those whose dialect no file declares (#964). Above 4 MiB the first is not sought, and the reference reported may differ from run to run. This 4 MiB bound limits only the search for the reference to report, not whether a schema loads (#975). Known limit: the total counts only the files read after the failed build, so where two JSON pointers lead into one file, some runs take a schema over 4 MiB as under it and crawl it again, at 3 to 4 times the CPU and the same peak memory. A `$ref` that only a JSON pointer leads to in another file is reported as the build meets it, not by URI order (#977). A `$schema` that cannot be retrieved is ignored, so it is never the one reported for a `$ref`. To find a retrieval failure every referenced file is read and the registry is crawled again a number of times logarithmic in the references that fail; nothing is compiled. A schema whose every reference resolves to an acceptable file SHALL load on every run also where several JSON pointers lead into one file, within the limits of Section 5 (#962, #975, #978, #979): `referencing` follows one of them, so WHEN the second build finds no resource for a `$ref` THE SYSTEM SHALL ask the resolver which URIs the schema needs and does not have, read those files, register them and build again, repeating while files are added, at most 16 times, each time reading again all files found; each file found missing counts once, with those read after the failed build, against the recovery bound of FR-009, and the reading again in later rounds is not counted. A discovered schema whose cost check finds no resource for a `$ref` after a build that registered nothing is checked again with every file of that build registered. | must |

Scenario for FR-009:

```
GIVEN a root schema that refers to `a.json` and `b.json`, which declare `urn:x` for different schemas
WHEN  the schema is loaded
THEN  loading fails and names `urn:x`, `a.json` and `b.json`, the same on every run

GIVEN the two declarations are identical and under one draft
THEN  the schema loads

GIVEN one file declares `urn:x` for two different schemas
THEN  loading fails with `id 'urn:x' is declared twice in '<file>' with different schemas`

GIVEN copies of one id that differ only in key order
THEN  the schema loads, and its messages are the same on every run
```

Scenarios for FR-008b and FR-010:

```
GIVEN a discovered schema, a valid file over the static scan bound only, nesting at most 256
WHEN  it is linted
THEN  it is validated through the meter and reports nothing

GIVEN the same file with a violation
THEN  it gets one refusal: listing why needs more than 268435456 scanned bytes

GIVEN a referenced file that declares an `$id` under `components`, reached by a JSON pointer, and a `$ref` to that id
WHEN  the schema is loaded
THEN  loading fails, naming the id, the file, the pointer and `$defs`
```

Scenario for FR-011:

```
GIVEN a root schema with `$ref`s to `urn:nothing:here` and to the missing file `nofile.json`
WHEN  the schema is loaded any number of times
THEN  each load names `nofile.json`, whose `file:` URI sorts first

GIVEN a root schema with `$ref`s to `api.json#/components/a` and `api.json#/components/b`, each of which refers to a further file
WHEN  the schema is loaded any number of times
THEN  each load succeeds
```

Budget arithmetic:

- Each value is charged with the cost of the subschemas that can apply at its path, every combinator and `if` branch included; a value no subschema applies to costs 1. Values are each document, sequence item, mapping value and set member; a mapping key or set member is charged too only when `propertyNames` applies to it, and the costs of several `propertyNames` schemas are summed.
- The cost of a set of subschemas is its weighted number of applications: a subschema weighs 1 plus its `required` names, `1 + listed names` for every list entry of `dependentRequired` and `dependencies` (empty lists included), the node count of a non-string `enum` or `const`, and one for every 64 bytes of each long property or dependency name and each long number it holds. A mapping costs one further application for each `patternProperties` pattern of an applied subschema, members or none (time only, no retained bytes).
- `unevaluatedProperties` and `unevaluatedItems` validate values again (#878). A marking walk validates again only `allOf`, `anyOf`, `oneOf` branches and `if` conditions; a `$ref`, `then`, `else`, `dependentSchemas` or `dependencies` part is only followed, and costs one further check below a node that marks (#888). A closure holding another `unevaluatedProperties`, and `unevaluatedItems` on arrays, is charged as the marking walk. A closure with an `anyOf`/`oneOf` or a cycle and no nested `unevaluatedProperties`, or with more than 64 parts, may take either path and is charged both; otherwise only the conditions of the parts run again. The rescans multiply the file applications and the scanned bytes, not the listing limits (2,000,000 applications, 1 GiB).
- Marking walks are also charged for their visits (#888): each schema a walk visits in a mapping or sequence is one application, plus one more per 64 entries of the stack of active visits (the longest in-place path of the value and of its ancestors that have visits); each member or item is one scan unit per visit, plus one per 32 bytes of the member name. Scan units count toward the FR-008a budget, so some wide files near the limit are refused and some invalid files get the short refusal instead of their errors.
- The read meter (FR-008b) exists because the static model assumes every subschema reaches every value it can, while the validator keeps a memo of `$ref` targets and reads nothing below a failed schema. Its work is at most units x P applications and units x S scanned bytes: a value is reached only by a read from its parent or as a document root, each of which is paid, the key work of a member follows the read of that member, and P and S count what is done for one arrival. Neither has slack or may be rounded down. A scalar read costs one unit whatever its length, which S covers. A bound the static charge is within holds for the metered run too, so it gives no units. The bound relies on how jsonschema 0.66.1 reads a document; re-check on a bump.
- What is bounded: the counted subschema applications, marking visits and member-name lookups in `properties`, for `is_valid` and for `iter_errors` on valid documents; listing the errors of a document that does not match is charged with a second model, which applies a subschema once more for each failing `anyOf` or `oneOf` above it (#893). Both file budgets also count composing `allOf` member names, once per file. It is not a time bound. The rules follow jsonschema 0.66.1; re-measure on a bump (`counted_applications_stay_within_the_charge` checks applications only, pinned schemas guard the visits).
- Applications are time for everything except patterns, and sum over the documents of the file; the time of patterns is bounded by the scanned-bytes budget of FR-008a, not by applications. Bytes are memory and are taken per document (the largest), because errors are dropped once a document is reported.
- Bytes of one document = sum over its values of `(64 + key bytes + text bytes) x (cost of the value and of its ancestors) + (512 + path bytes + longest) x cost of the value`, plus `(512 + 64 + key bytes + path bytes + longest) x cost of the key` under `propertyNames`. 512 is about what one error itself retains; text bytes are the string, canonical big-integer or float spelling length as JSON writes it (escapes counted, as for copied keys), otherwise 0; path bytes add `2 x key + 1` per mapping or set step and 21 per sequence step; `longest` is the longest `pattern` or property name of an applied subschema.
- The estimate is an upper bound on what the errors of one document retain (it assumes every application fails), not on the memory of the process. The 512-byte constant was measured on `jsonschema` 0.66.1: about 390 bytes of peak per kept error, up to 490 through a chain of 8 `$ref`s or under `unevaluated*` (a longer chain takes more, which the budget covers because each `$ref` is charged as an application); `tests/schema_error_memory.rs` fails when an error needs more (#921). The pattern limits (512 MiB total, 256 MiB for an invalid file, 256 KiB dense DFA, word-boundary weight of at least 64) were calibrated on the OpenAPI fixture and about 13 real-schema patterns with regex 1.13 and jsonschema 0.66; re-run `budget_tests` on a bump of `regex`, `regex-automata` or `jsonschema`. The keyword weights of FR-008a were measured on `jsonschema` 0.66.1 (`tests/schema_scan_cost.rs`); re-measure on a bump.

## 3. Contracts

| Item | Preconditions | Postconditions | Errors |
|------|---------------|----------------|--------|
| `Schema::load(path)` / `SchemaFile::confined_to(dir).load()` | path of a JSON Schema | a compiled schema for `LintConfig::with_schema`; the same verdict and message text on every run for the same files | `SchemaError::{Read, Outside, Costly, Json, Compile}` |

## 4. Deviations from the plan

| Deviation | Approval |
|-----------|----------|
| Discovered schemas are confined to the config directory | team lead |
| Discovered schemas are refused for `$dynamicRef`, `$recursiveRef`, more than 10 000 applications per value, or patterns needing backtracking; this rejects some valid JSON Schemas | user |
| New direct dependency `referencing` | no separate approval recorded |
| A second refusal threshold (2,000,000 applications) and the retained-bytes bound, both for invalid files only, so such a file gets no schema diagnostics beyond the refusal | 2M: team lead; bytes bound: architect |
| Applications are summed over the file while bytes are the largest document (the plan of #839 took the largest document for both) | architect |
| About 512 bytes per error are charged, so some pathological documents that were listed before are now refused | architect |
| `const` messages are cached for the duration of one check (#846) | architect |
| Patterns are measured by the engine's own parse and dense DFA (new direct dependencies `regex-automata`, `jsonschema-regex`), and a pattern that is too large for a bounded-rate search is refused, so some valid schemas are rejected | user |
| Costs of several `propertyNames` schemas on one key are summed instead of taking the largest, so such a schema can cost more than before | architect |
| `const`/`enum` on arrays and objects charge `bytes + nodes` of the instance; a mixed `enum` weighs its string options (#879) | architect |
| Length bounds are charged as `jsonschema` counts: a lone bound where code points are counted, a pair on every string | architect |
| `date`, `hostname`, `ipv4`, `ipv6`, `uuid` weigh 0; new module `rules/schema/scans.rs`; the memory estimate includes the one-pass DFA of word-boundary patterns | architect |
| `format: regex` is charged by pairs of names and groups, integers beyond 64 bits per digit | architect |
| Long names and numbers of a schema add applications; every `dependentRequired`/`dependencies` entry is charged | user |
| Errors are estimated by the JSON length of copied text; each `patternProperties` pattern costs a mapping application | user |
| Identical copies of a schema under one id and draft are accepted; only differing declarations are refused (#923) | user |
| Two different schemas under one `$id` within one file are refused too (breaking, #943) | architect |
| Copies of one id that differ only in key order load and print with sorted keys, instead of being refused (#943, option A) | user |
| The read meter runs only when no path of the file nests more than 256 schemas, and on its own 16 MiB thread; the plan bounded work and not stack (#895) | team lead |
| The refusal guards of the recursive-union tests moved from depth 11 to 12 (fan-out 2) and from a chain of 22 to 23: the old depths are accepted by design, the new ones are over the scan budget (#895) | team lead |
| The refusal guards moved again, to depth 13 (fan-out 2) and to a chain past the nesting limit (#949) | architect |
| An id that only a JSON pointer leads to still does not resolve; the refusal explains it, and is not registered locally (#952) | architect |

## 5. Open items

Known limits of the discovered-schema budgets (X-23 stays open, [[cross-feature-open-questions]]):

- The memory of the bounded backtracker (visited set up to 256 KiB per pattern, proportional to the haystack) is not statically bounded; measured peaks stay under the bound in the tested families.
- Conservative refusal: a recursive `anyOf`/`oneOf` union closed by `unevaluatedProperties` is over the static bounds of FR-008 from depth 11 with fan-out 2 or a chain of about 20, and is then accepted by the read meter of FR-008b when valid; an invalid one gets the short refusal. With short strings, depth 13 with fan-out 2 is still refused (the reads run out), and so is a chain of 64 (the nesting limit). `--schema` and `--config` are unaffected.
- A file over the scan bound can still be refused because of one long scanned string, which leaves the meter few units: for that union with a pattern, over the scan bound alone, a chain of 8 with a 3 MB leaf string; over both bounds, a chain of 24 with a 300 KB string, or depth 12 with fan-out 2 and a 100 KB one (#949).
- The manifest accepts any 0.66.x although the budget models 0.66.1: a lib test fails when the locked `jsonschema`, `jsonschema-regex`, `jsonschema-value` or `referencing` is another release (#922), but consumers of the published crate may still resolve a newer one.
- An `$id` reached only by a JSON pointer does not resolve (FR-010); this is a limit of the `referencing` crate, and JSON Schema 2020-12 leaves a reference into an unrecognized structure undefined. If no `$ref` leads to the subschema, the id is not read at all and the error stays the generic one.
- Above the recovery bound of FR-009 nothing is read beyond what `referencing` reads, so a schema that needs different further files through two JSON pointers into one file, or an `$id` of a referenced file from outside it, is refused, always or in some runs (FR-011, #962, #975, #985).
- A schema of a **discovered** config keeps the recovery bound of 4 MiB, so that its memory use does not grow: above it a valid one that needs the second build of FR-010 or FR-011 is still refused, always or in some runs. #975 is fixed for `--schema` and `--config` only (#985).
- Below the recovery bound, a schema whose first build fails is read and parsed several times over (FR-010, FR-011) and several parsed copies are held at once. Recovery of a `--schema` or `--config` schema covers up to 64 MiB of referenced files, and raises the peak memory of a failing load accordingly: measured at 1.3 to 3.7 times the peak with a 4 MiB bound for 53 to 60 MiB of referenced files, several GiB for some contents.
- A custom `$schema` whose meta-schema file only a second JSON pointer into a file reaches is reported as unknown in some runs: without the meta-schema the registry is not built, so its resolver cannot be asked what is missing (#978).
- A `then` or `else` without `if` is still followed after a failed first build: a schema that needs the second build is refused where the file it names exists and refers to one that cannot be retrieved, declares a clashing `$id` or has an unknown `$schema`, or, for a discovered schema, holds a refused pattern (#965, #979).
- Which failure is named can differ from run to run where JSON pointers lead into other files, and between a malformed reference and a target that cannot be retrieved: FR-011 orders the failures within one kind only (#977).
- An `$anchor` or an `$id` in a component that only a JSON pointer leads to is indexed by `referencing` only when its crawl happens to follow that pointer, so a `$ref` to it resolves in some runs and fails in others, against the contract of section 3 and, for an `$id`, against FR-010 (#971).
- The files that only the pointers `referencing` did not crawl lead to are not all checked, neither after a first build that succeeds nor, for a clashing `$id`, after one that fails: where a pointer that no compiled schema needs leads to a file that would be refused (an unknown meta-schema, a missing or malformed `$ref`, a clashing `$id`, an unsearchable pattern), the load succeeds in some runs and fails in others (#972).
- The limits are calibrated on few real patterns (see Budget arithmetic); a Unicode word-boundary pattern can still cost seconds per 256 MiB weighted.

Explicit schemas have no budget.
