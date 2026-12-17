---
tags:
  - sdd
  - spec
created: 2026-10-01
status: living
related:
  - "[[constitution]]"
---

# Cross-feature open questions

Items that span several capabilities and are not owned by one spec. A feature spec keeps the item that is local to it; this page keeps the decision that must be taken once for all surfaces. Remove a row when its spec states the requirement.

| # | Topic | Surfaces | State | Decision needed |
|---|-------|----------|-------|-----------------|
| X-1 | Option precedence between a formatter-style flag and a rule option | CLI, Python, Node.js | Resolved: the dedicated option wins on every surface ([[003-lint/spec]] D-30). | closed |
| X-3 | Machine-format error reporting | `lint`, `format`, `convert`, `parse` | `lint` prints a `syntax` diagnostic in `json`, `github`, `sarif`, `parsable`; text stays stderr-only ([[003-lint/spec]] D-3). | Whether `text` and the other subcommands get a machine-readable error form. |
| X-4 | ACLs and large extended attributes in atomic writes | `format -i`, `convert -o`, `lint -o` | Xattrs are copied on Unix, ACLs on macOS (#598) and DACLs on Windows (#673); a very large attribute is read whole ([[005-batch-parallel/spec]] item 15, [[009-limits-security/spec]] item 13). | Cap attribute size. Decided in #677: the Windows owner, SACL and integrity label are not copied (privileges; with the owner not copied an inherited creator-owner entry resolves to the writer when someone else formats the file, [[009-limits-security/spec]] item 13); `Zone.Identifier` is kept (#679, [[005-batch-parallel/spec]] FR-008); other alternate data streams are not copied. |
| X-5 | Lint exit codes by failure class | CLI | A single syntax error exits 1, batch exits 2 ([[003-lint/spec]] D-1). | One code per class on every path. |
| X-6 | Lint output formats in bindings | Python, Node.js | Structured diagnostics and text/json only ([[003-lint/spec]] D-16). | Expose github, sarif, parsable. |
| X-7 | Per-rule `ignore` anchoring | CLI, Python, Node.js | CLI anchors at the declaring config's directory; bindings at the process working directory (also Python `with_rule_config`); yamllint matches the typed path relative to the working directory ([[003-lint/spec]] D-26). | Confirm the canonical-path semantics. |
| X-8 | Lint speed on flow-heavy input | CLI, bindings | Wall time is within noise of 5db14de on equal output after #600 ([[003-lint/spec]] D-34); the residual is RSS proportional to the diagnostic count. | No regression gate exists in CI. |
| X-11 | Duplicate-key policy outside lint | `fy convert`, Python and Node.js loaders | Duplicates collapse to first position, last value with no warning; Node.js `allowDuplicateKeys`, `schema` and `filename` are accepted and ignored ([[004-convert/spec]] item 1, [[008-nodejs-api/spec]]). | Opt-in strict loader that rejects duplicates; lint stays the default reporter. |
| X-13 | Error contract in the bindings | Python, Node.js | Python raises plain `ValueError` and never attaches `Mark`; Node.js errors have no `code` for loader and limit failures ([[007-python-api/spec]], [[008-nodejs-api/spec]]). | Typed exceptions with marks and one error-code table (proposed). |
| X-14 | Integers between 2^53 and i64 in Node.js | Node.js | Rounded to a double; integers beyond i64 load as exact decimal strings, unlike Python and the CLI, which keep every integer exact ([[008-nodejs-api/spec]]). | `bigint` for integers outside the safe range (proposed). |
| X-15 | Performance claims and supported runtime versions | Python, Node.js READMEs | README claims (5-10x loader, 3-6x parallel) have no reproducible benchmark in the repository; CI covers Python 3.11, 3.14 and 3.14t (floor 3.11 since #789) ([[007-python-api/spec]], [[008-nodejs-api/spec]]). | Add a reproducible benchmark before keeping the claims; fix the supported-version policy (proposed: latest minor only). |
| X-16 | Windows in CI tooling and unix-only hardening | CI, core, CLI | Windows and `wasm32-wasip1` clippy run in CI (`lint:clippy-windows`, `lint:clippy-wasm`); the mise legs on `windows-x64` are unverified on a runner; unix hardening is `cfg(unix)` ([[010-ci-tooling/spec]] item 1, [[009-limits-security/spec]] item 10). | Decide whether Windows is a supported platform and verify the legs. |
| X-17 | Adopting mise as the shared toolchain | CI, CONTRIBUTING, other repositories | Migrated in PR #669 without the parallel `mise-ci` comparison that issue #665 planned; the measured median (541 s over 10 push runs, baseline 600 s) and the adopt-partially decision are recorded in #727 ([[010-ci-tooling/spec]] item 9). | Decide on rollout to other repositories. |
| X-19 | Keyword-only constructor options in Python | Python | Only `BatchConfig` takes the limits after `max_input_bytes` as keyword-only; `LintConfig` and `ParallelConfig` stay positional, and the `LintConfig` stub order differs from the runtime ([[007-python-api/spec]]). | Make all limit parameters keyword-only and align the stub. |
| X-20 | Dump throughput budget of #792/#374 (at most 5%) | Core, Python, Node.js | **Met.** Measured on the final tree against `d6cc251`: Python `safe_dump`, Node `safeDump` and `fy convert yaml` are all within +3% (flat, nested and record shapes), output byte-identical. | None; closed. |
| X-21 | Batch lint peak memory budget of #805 (at most 1.2x a single large file) | CLI | **Accepted deviation, approver: user.** With a raised `--max-lint-nodes` the batch peaks at about 2.0x the single-file peak with the macOS default allocator and meets 1.2x with `MallocLargeCache=0`; with the default budget the measured batch peak is 618 MiB. #836 stays open: the peak is about 1.9x with one worker too (`-j1` 2226-2311 MiB against 1230 MiB for one file), so it is not a cross-thread allocation effect. | None for this batch. |
| X-22 | Recursive aliases | Core, CLI, bindings | **Resolved** by #830: Python and Node.js loaders, including the parallel ones, load them as cycles ([[001-parse-validate/spec]] FR-038); the CLI and core `Value` loaders still reject them. | None; closed. |
| X-23 | Work budget for discovered schemas | CLI, LSP | **Resolved** by #832 and tightened by #839: applications per file, retained bytes per document, each value charged by the subschemas at its path ([[014-schema-validation/spec]] FR-008). | None; closed. |
| X-24 | Documents of a stream without content | Core, CLI, Python, Node.js | **Resolved** by #844: zero documents on every surface ([[001-parse-validate/spec]] FR-057); `parse_files` still rejects a zero-byte file ([[005-batch-parallel/spec]] item 7). | None; closed. |
