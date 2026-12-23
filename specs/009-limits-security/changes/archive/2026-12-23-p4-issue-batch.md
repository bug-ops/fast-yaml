---
tags:
  - sdd
  - delta
created: 2026-12-23
status: merged
related:
  - "[[009-limits-security/spec]]"
---

# Delta: p4-issue-batch (#725)

## ADDED

None.

## MODIFIED

### FR-035

- Old: | FR-035 | `fast-yaml-core` and `fast-yaml-linter` SHALL `forbid(unsafe_code)`; `fast-yaml-parallel` SHALL `forbid(unsafe_code)` except on Windows, where `unsafe` is `deny` and allowed only in the `atomic::win_acl` module (the handle-based calls: DACL copy, file identity), which documents every block with `SAFETY` and warns on `undocumented_unsafe_blocks` and `multiple_unsafe_ops_per_block`; the workspace lint level is `deny`, so other `unsafe` is possible only at FFI boundaries behind a local `#[allow]` and review (those attributes are pinned verbatim by the allowlist, each with a scoped `#[expect(clippy::allow_attributes, reason)]`). `scripts/check-unsafe-allow.sh` (mise task `lint:unsafe-allow`, CI job `Unsafe Allowances`, see [[010-ci-tooling/spec]] FR-035) SHALL fail when the tracked lines naming the lint (`unsafe_code`, also spelled `unsafe-code`) differ, as a multiset, from `scripts/unsafe-allow.allowlist`, whose entries are the path, the trimmed line and, for an outer attribute in a Rust file, the signature of the item it attaches to (so moving an `allow` to a wider item fails). Only documentation paths are exempt from the scan (top-level `*.md`, `specs/`, `docs/`, `.github/**/*.md`). It SHALL also fail on `cap-lints`; on `#[path = ...]` or `include!(...)` that does not name a `.rs` file (the way a Markdown file could carry an `allow` past the scan); on a manifest other than the root without `[lints] workspace = true` (`nodejs/` inherits the workspace table too); and on a manifest that depends on `fuzz/` by path, because `fuzz/` is outside the workspace and has no lints. Only tracked files are scanned. `--self-test` SHALL mutate a copy of the tree and require the gate to reject each known violation. The gate script, its allowlist, the mise configuration (`.config/mise/`) that defines `lint:unsafe-allow`, every workflow under `.github/workflows/` and `.github/CODEOWNERS` itself SHALL be listed in `.github/CODEOWNERS`, so a change to them is routed to the code owner. CODEOWNERS is advisory until the `master` ruleset enables "Require review from Code Owners"; that repository setting is currently NOT enabled, so code-owner review is not enforced (#693). The workspace lint table also warns on `undocumented_unsafe_blocks`, `allow_attributes_without_reason` and `allow_attributes`, so suppressions are `#[expect(..., reason)]` and a new `#[allow]` fails the lint gate (#783). | must |
- New: | FR-035 | `fast-yaml-core` and `fast-yaml-linter` SHALL `forbid(unsafe_code)`; `fast-yaml-parallel` SHALL `forbid(unsafe_code)` except on Windows, where `unsafe` is `deny` and allowed only in the `atomic::win_acl` module (the handle-based calls: DACL copy, file identity), which documents every block with `SAFETY` and warns on `undocumented_unsafe_blocks` and `multiple_unsafe_ops_per_block`; the workspace lint level is `deny`, so other `unsafe` is possible only at FFI boundaries behind a local attribute and review: `unsafe_code` items use `#[expect(unsafe_code, reason = "...")]` where the lint fires; `#[allow]` stays only on the Windows-only `win_acl` module, with a scoped `#[expect(clippy::allow_attributes, reason)]` (#725). The allowlist pins those attributes verbatim. `scripts/check-unsafe-allow.sh` (mise task `lint:unsafe-allow`, CI job `Unsafe Allowances`, see [[010-ci-tooling/spec]] FR-035) SHALL fail when the tracked lines naming the lint (`unsafe_code`, also spelled `unsafe-code`) differ, as a multiset, from `scripts/unsafe-allow.allowlist`, whose entries are the path, the trimmed line and, for an outer attribute in a Rust file, the signature of the item it attaches to (so moving an `allow` or `expect` to a wider item fails). Only documentation paths are exempt from the scan (top-level `*.md`, `specs/`, `docs/`, `.github/**/*.md`). It SHALL also fail on `cap-lints`; on `#[path = ...]` or `include!(...)` that does not name a `.rs` file (the way a Markdown file could carry an `allow` past the scan); on a manifest other than the root without `[lints] workspace = true` (`nodejs/` inherits the workspace table too); and on a manifest that depends on `fuzz/` by path, because `fuzz/` is outside the workspace and has no lints. Only tracked files are scanned. `--self-test` SHALL mutate a copy of the tree and require the gate to reject each known violation. The gate script, its allowlist, the mise configuration (`.config/mise/`) that defines `lint:unsafe-allow`, every workflow under `.github/workflows/` and `.github/CODEOWNERS` itself SHALL be listed in `.github/CODEOWNERS`, so a change to them is routed to the code owner. CODEOWNERS is advisory until the `master` ruleset enables "Require review from Code Owners"; that repository setting is currently NOT enabled, so code-owner review is not enforced (#693). The workspace lint table also warns on `undocumented_unsafe_blocks`, `allow_attributes_without_reason` and `allow_attributes`, so suppressions are `#[expect(..., reason)]` and a new `#[allow]` fails the lint gate (#783). | must |

## REMOVED

None.

## Deviations

None.
