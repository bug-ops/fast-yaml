---
tags:
  - sdd
  - delta
created: 2026-12-24
status: merged
related:
  - "[[010-ci-tooling/spec]]"
---

# Delta: clippy-windows-target (#966)

## ADDED

None.

## MODIFIED

### FR-029

- Old: | FR-029 | THE `Test Rust (windows-latest)` leg SHALL run `mise run lint:clippy-windows` (`cargo clippy -p fast-yaml-core -p fast-yaml-linter -p fast-yaml-parallel -p fast-yaml-cli --all-targets --all-features -- -D warnings`) after the tests, under `if: ${{ !cancelled() && runner.os == 'Windows' }}`, so `cfg(windows)` code is clippy-linted on the platform that compiles it. The scope is the non-FFI workspace crates (#698). | must |
- New: | FR-029 | THE `Test Rust (windows-latest)` leg SHALL run `mise run lint:clippy-windows` (`cargo clippy -p fast-yaml-core -p fast-yaml-linter -p fast-yaml-parallel -p fast-yaml-cli --all-targets --all-features -- -D warnings`) after the tests, under `if: ${{ !cancelled() && runner.os == 'Windows' }}`, so `cfg(windows)` code is clippy-linted on the platform that compiles it. WHEN the task runs on any other host, THE task SHALL lint for `--target x86_64-pc-windows-gnu`, so it checks `cfg(windows)` code or fails; this needs that rustup target and the mingw-w64 C compiler, and the msvc target is not used because it cannot build the `alloca` dev-dependency off Windows. The scope is the non-FFI workspace crates (#698, #966). | must |

## REMOVED

None.

## Deviations

None.
