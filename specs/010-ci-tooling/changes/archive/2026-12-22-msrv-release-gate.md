---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[010-ci-tooling/spec]]"
---

# Delta: msrv-release-gate (#916, #918, #909, #910, #911, #913, #919, #912)

## ADDED

- | FR-058 | THE job `Release Scripts` (`release-scripts`) SHALL run `mise run test:release-scripts` (the `--self-test` of `scripts/release-version.sh` and `scripts/check-python-dist.sh`; `install: false`) without a `changes` filter; `ci-success` SHALL list it in `needs` and require the result `success` (#913). `[unverified in real CI]` | must |
- | FR-059 | THE `.cargo/config.toml` SHALL set `[registry] global-min-publish-age = "7 days"`, so dependency resolution skips crate versions younger than a week, as the Dependabot cooldown does (FR-038); locked versions are kept, and an urgent update overrides it with `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`. THE `publish-crates` job of `release.yml` (each crate depends on one published seconds earlier) SHALL set that variable to `allow`, and no other job or task SHALL. THE `semver` task SHALL take its baseline from the nearest `v*` tag (`--baseline-rev`), not from the registry, so it needs no exception, and the `security` job SHALL check out the full history (`fetch-depth: 0`) (#918). | must |
- | FR-060 | THE job `verify-release` SHALL fail unless `https://pypi.org/pypi/fastyaml-rs/<version>/json` answers for the released version, with retries; the crates.io and npm checks of that job only warn (#909). `[unverified in real CI]` | must |

## MODIFIED

### FR-012

- Old: | FR-012 | THE `ci` task SHALL run `fmt:check`, `lint`, `doc`, `test:rust`, `test:python`, `test:nodejs`, `check:node-package`, `deny`, `audit:python` and `secrets` sequentially, not through parallel `depends`, because parallel runs race on the cargo lock and on `pnpm install`. | must |
- New: | FR-012 | THE `ci` task SHALL run `fmt:check`, `lint`, `test:release-scripts`, `doc`, `test:rust`, `test:python`, `test:nodejs`, `check:node-package`, `deny`, `audit:python` and `secrets` sequentially, not through parallel `depends`, because parallel runs race on the cargo lock and on `pnpm install`. | must |

### FR-010

- Old: | FR-010 | THE SYSTEM SHALL define a task for every check CI runs through mise: `fmt:check{,:rust,:python,:nodejs}`, `lint{,:clippy,:unsafe-allow,:clippy-hack,:python,:nodejs}`, `audit:nodejs`, `audit:python`, `secrets`, `check:node-package`, `doc`, `test:rust`, `test:yaml-suite`, `test:core-no-arena`, `build:{fy,python,nodejs}`, `test:{python,nodejs}`, `release:nodejs`, `coverage:{rust,python,nodejs}`, `deny`, `semver`, `lint:clippy-windows`, `lint:clippy-wasm`, `msrv`, plus `fmt` and `ci`. | must |
- New: | FR-010 | THE SYSTEM SHALL define a task for every check CI runs through mise: `fmt:check{,:rust,:python,:nodejs}`, `lint{,:clippy,:unsafe-allow,:clippy-hack,:python,:nodejs}`, `test:release-scripts`, `audit:nodejs`, `audit:python`, `secrets`, `check:node-package`, `doc`, `test:rust`, `test:yaml-suite`, `test:core-no-arena`, `build:{fy,python,nodejs}`, `test:{python,nodejs}`, `release:nodejs`, `coverage:{rust,python,nodejs}`, `deny`, `semver`, `lint:clippy-windows`, `lint:clippy-wasm`, `msrv`, plus `fmt` and `ci`. | must |

### FR-020

- Old: | FR-020 | EACH migrated job SHALL install tools with `jdx/mise-action` pinned to a full commit SHA, `cache: false`, `version: 2026.10.25` (the mise release the lockfiles were generated with; Dependabot does not bump it, so change all occurrences together and keep it equal to that release), and an `install_args` list limited to the tools the job uses, or `install: false` when the job needs no mise-managed tool (`Lint (rust)`). | must |
- New: | FR-020 | EACH migrated job SHALL install tools with `jdx/mise-action` pinned to a full commit SHA, `cache: false`, `version: 2026.10.25` (the mise release the lockfiles were generated with; Dependabot does not bump it, so change all occurrences together and keep it equal to that release), and an `install_args` list limited to the tools the job uses, or `install: false` when the job needs no mise-managed tool (`Lint (rust)`, `Unsafe Allowances`, `Release Scripts`). | must |

### FR-022

- Old: | FR-022 | THE `MISE_SAFE=1` setting SHALL apply to every install step that installs tools and to no other step, because safe mode disables `mise run`; the `install: false` steps in `Lint (rust)` and `Check MSRV` do not set it. Verified on Linux, macOS and Windows (run 41342007315). | must |
- New: | FR-022 | THE `MISE_SAFE=1` setting SHALL apply to every install step that installs tools and to no other step, because safe mode disables `mise run`; the `install: false` steps (`Lint (rust)`, `Unsafe Allowances`, `Release Scripts`) do not set it. Verified on Linux, macOS and Windows (run 41342007315). | must |

### FR-034

- Old: | FR-034 | WHEN the MSRV changes, THE MAINTAINER SHALL change `rust-version` in `Cargo.toml`, the toolchain of the `msrv` job and the `msrv` task in the same PR. The `msrv` job installs the toolchain through `dtolnay/rust-toolchain` and runs `mise run msrv` (`cargo +1.99.0 check --workspace --all-targets`) with `install: false`. | must |
- New: | FR-034 | `rust-version` in `[workspace.package]` of the root `Cargo.toml` SHALL be the only version the MSRV check reads: the `msrv` task runs `cargo hack check --rust-version --workspace --all-targets --all-features --locked`, which checks each package on the toolchain of its `rust-version` (major.minor, latest patch) and installs it if absent. The `msrv` job (`Check MSRV`) installs stable through `dtolnay/rust-toolchain` and cargo-hack through `install_args: github:taiki-e/cargo-hack`, and neither the job nor the task names a version. `fuzz/Cargo.toml` declares none. WHEN the MSRV changes, THE MAINTAINER SHALL change `rust-version` and, in the same PR, every hand-written copy in documentation, specs and the bug report template, found with `git grep -nF '<old major.minor>'` (history such as `CHANGELOG.md` and `changes/archive/` excepted). The value stays quoted in YAML, where an unquoted `1.100` is the number 1.1 (#916). `[unverified in real CI]` | must |

### FR-057 (was FR-038a)

- Old: | FR-038a | THE `.github/dependabot.yml` cargo entry SHALL define a group `jsonschema-referencing` (patterns `jsonschema*` and `referencing`; update-types major, minor, patch), declared before the catch-all `rust-minor-patch` group because Dependabot assigns a dependency to the first matching group, so the lockstep-released crates are bumped in one PR (#866). | must |
- New: | FR-057 | THE `.github/dependabot.yml` cargo entry SHALL define a group `jsonschema-referencing` (patterns `jsonschema*` and `referencing`; update-types major, minor, patch), declared before the catch-all `rust-minor-patch` group because Dependabot assigns a dependency to the first matching group, so the lockstep-released crates are bumped in one PR (#866). | must |

### FR-054 (was the second FR-043)

- Old: | FR-043 | THE `Secret Scan` job SHALL run `mise run secrets` (gitleaks over the whole history, `.github/gitleaks.toml`) without a `changes` filter; the allowlist is limited by path and pattern to reviewed false positives (#818). | must |
- New: | FR-054 | THE `Secret Scan` job SHALL run `mise run secrets` (gitleaks over the whole history, `.github/gitleaks.toml`) without a `changes` filter; the allowlist is limited by path and pattern to reviewed false positives (#818). | must |

### FR-055 (was the second FR-044)

- Old: | FR-044 | THE `Python Quality Checks` job SHALL run `mise run audit:python` (`uv audit` of `python/uv.lock`); it lives in that job rather than in `Security Audit` (#818). | must |
- New: | FR-055 | THE `Python Quality Checks` job SHALL run `mise run audit:python` (`uv audit` of `python/uv.lock`); it lives in that job rather than in `Security Audit` (#818). | must |

### FR-056 (was the second FR-045)

- Old: | FR-045 | THE `deny` task SHALL also check advisories of the `fuzz/` workspace with its lockfile in sync; `deny.toml` SHALL ban `ring` (with a user-approved license exception `MIT-0` for `borrow-or-share`), deny wildcard requirements (path dependencies of unpublished crates excepted) and unknown registries or git sources (#817, #818). | must |
- New: | FR-056 | THE `deny` task SHALL also check advisories of the `fuzz/` workspace with its lockfile in sync; `deny.toml` SHALL ban `ring` (with a user-approved license exception `MIT-0` for `borrow-or-share`), deny wildcard requirements (path dependencies of unpublished crates excepted) and unknown registries or git sources (#817, #818). | must |

### FR-040

- Old: | FR-040 | THE repository SHALL set `build.warnings = "deny"` in `.cargo/config.toml` so compiler warnings fail local builds as `-D warnings` does in CI; `cargo check --config 'build.warnings="warn"'` is the documented work-in-progress escape hatch, and the key needs cargo 1.97 or newer (the MSRV 1.99 satisfies it) (#734). The one exception is `.github/workflows/release.yml`, which SHALL set `CARGO_BUILD_WARNINGS=warn` at workflow level: the GNU ld 4.8.5 of the manylinux2014 aarch64 cross image emits a `linker_messages` warning that would otherwise fail the wheel build. Other CI workflows and local builds still deny (#904). | must |
- New: | FR-040 | THE repository SHALL set `build.warnings = "deny"` in `.cargo/config.toml` so compiler warnings fail local builds as `-D warnings` does in CI; `cargo check --config 'build.warnings="warn"'` is the documented work-in-progress escape hatch, and the key needs cargo 1.97 or newer (the MSRV 1.100 satisfies it) (#734). The one exception is `.github/workflows/release.yml`, which SHALL set `CARGO_BUILD_WARNINGS=warn` at workflow level: the GNU ld 4.8.5 of the manylinux2014 aarch64 cross image emits a `linker_messages` warning that would otherwise fail the wheel build. Other CI workflows and local builds still deny (#904). | must |

### FR-047

- Old: | FR-047 | THE release workflow SHALL use no build caches, SHALL declare workflow permissions per job in the labeling and automerge workflows, and SHALL pin `maturin` to `1.16.*`; before publishing it SHALL verify that the npm tarball holds exactly the seven release binaries and both license texts and exports no test hooks (#814, #817). | must |
- New: | FR-047 | THE release workflow SHALL use no build caches, SHALL declare workflow permissions per job in the labeling and automerge workflows, and SHALL pin `maturin` to `1.16.*`; the job `check-node-dist` SHALL pack the npm tarball, verify that it holds exactly the seven release binaries and both license texts and exports no test hooks, and hand that tarball to `publish-nodejs`, so a defect in it stops every registry (#814, #817, #910). | must |

### FR-050

- Old: | FR-050 | THE release workflow SHALL build `cp312-abi3` and `cp315-abi3.abi3t` wheels for Linux (glibc and musl), macOS and Windows and `cp314-cp314t` wheels for Linux and macOS, and SHALL smoke-test the glibc x86_64 Linux wheels on 3.12, 3.14, 3.14t, 3.15 and 3.15t before publishing; no other wheel (musl, aarch64, macOS, Windows) is imported (#913). THE smoke test SHALL assert the tag of the installed wheel (3.12 and 3.14: `cp312-abi3`; 3.14t: `cp314-cp314t`; 3.15 and 3.15t: `cp315-abi3.abi3t`), because `cp312-abi3` also installs on 3.15 and would hide a broken abi3t wheel (#904). `[unverified in real CI]` | must |
- New: | FR-050 | THE release workflow SHALL build the wheels in one job, `build-python-wheels`, with one maturin step over a platform by interpreter matrix (3.12, 3.14t, 3.15; no 3.14t on Windows), one interpreter per leg, because maturin given several at once builds a `cp312-cp312` wheel instead of abi3: `cp312-abi3` and `cp315-abi3.abi3t` wheels for Linux (glibc and musl, x86_64 and aarch64), macOS (x86_64, arm64) and Windows, and `cp314-cp314t` wheels for Linux and macOS (#919). THE job `smoke-python-wheel` SHALL run `scripts/smoke-wheels.sh` on all seven platforms (musl in a uv Alpine image pinned by digest) on 3.12, 3.14, 3.14t, 3.15 and 3.15t (no 3.14t on Windows): the script installs the wheel, asserts its ABI tag (3.12 and 3.14: `cp312-abi3`; 3.14t: `cp314-cp314t`; 3.15 and 3.15t: `cp315-abi3.abi3t`), because `cp312-abi3` also installs on 3.15 and would hide a broken abi3t wheel, and parses a document (#904, #913). `[unverified in real CI]` | must |

### FR-051

- Old: | FR-051 | BEFORE publishing to PyPI THE release workflow SHALL fail, in the job `check-python-dist` that `publish-python` needs, unless `dist/` holds exactly one wheel for every expected ABI and platform, the sdist `fastyaml_rs-<version>.tar.gz`, and no other file (#906). The set is 20 wheels: `cp312-abi3`, `cp314-cp314t` and `cp315-abi3.abi3t` for `manylinux*` x86_64 and aarch64, `musllinux_1_2` x86_64 and aarch64, `macosx_*` x86_64 and arm64, and `win_amd64`, without `cp314-cp314t` on Windows. The minimum glibc and macOS versions in the platform tags are not asserted. `<version>` is compared as is (no pre-release mapping): the tag without `v`, or in a dry run (FR-052) `project.version` of `python/pyproject.toml`. `[unverified in real CI]`: the script was exercised locally with a complete set and negative cases. | must |
- New: | FR-051 | BEFORE publishing to PyPI THE release workflow SHALL fail, in the job `check-python-dist` (`scripts/check-python-dist.sh`, with a `--self-test` of negative cases), unless `dist/` holds exactly one wheel for every expected ABI and platform, the sdist `fastyaml_rs-<version>.tar.gz`, and no other file (#906). The set is 20 wheels: `cp312-abi3`, `cp314-cp314t` and `cp315-abi3.abi3t` for `manylinux*` x86_64 and aarch64, `musllinux_1_2` x86_64 and aarch64, `macosx_*` x86_64 and arm64, and `win_amd64`, without `cp314-cp314t` on Windows. The minimum glibc and macOS versions in the platform tags are not asserted. `<version>` is compared as is (no pre-release mapping): the tag without `v`, or in a dry run (FR-052) `project.version` of `python/pyproject.toml`. EVERY publishing job (`publish-crates`, `publish-python`, `publish-nodejs`) SHALL need the job `release-gate`, which needs `extract-version`, `verify-tests`, `check-python-dist`, `smoke-python-wheel` and `check-node-dist` (#910). `[unverified in real CI]`: the script was exercised locally. | must |

### FR-052

- Old: | FR-052 | THE release workflow SHALL offer a dry run that publishes nothing, triggered by `workflow_dispatch` and by a `pull_request` that changes `.github/workflows/release.yml`, `python/Cargo.toml` or `python/pyproject.toml`. It runs `extract-version`, `verify-tests`, the five Python build jobs (Linux, musl, macOS, Windows, sdist), `smoke-python-wheel` and `check-python-dist`. `publish-crates`, `publish-python`, `publish-nodejs`, `build-cli-binaries`, `build-nodejs`, `create-github-release` and `verify-release` SHALL run only on a push of a `v*` tag (`github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')`), so a dispatch on a tag does not publish and a dry run has no job with `id-token: write` or `contents: write`. A newer PR dry run of the same ref SHALL cancel the one in progress (`cancel-in-progress: ${{ github.event_name == 'pull_request' }}`); a tag release or a dispatched run is never cancelled. The dry run is not part of `CI Success`, so its result on a PR MUST be read before merge (#904). `[unverified in real CI]`; `workflow_dispatch` has not been tried. | must |
- New: | FR-052 | THE release workflow SHALL offer a dry run that publishes nothing, triggered by `workflow_dispatch` and by a `pull_request` that changes `.github/workflows/release.yml`, `.cargo/config.toml`, `Cargo.toml`, `Cargo.lock`, `python/Cargo.toml`, `python/pyproject.toml`, `nodejs/package.json`, `scripts/release-version.sh`, `scripts/check-python-dist.sh` or `scripts/smoke-wheels.sh` (#911). It runs `extract-version`, `verify-tests`, `build-python-wheels`, `build-python-sdist`, `smoke-python-wheel`, `check-python-dist`, `build-nodejs`, `check-node-dist` and `release-gate`. `publish-crates`, `publish-python`, `publish-nodejs`, `build-cli-binaries`, `create-github-release` and `verify-release` SHALL run only on a push of a `v*` tag (`github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')`), so a dispatch on a tag does not publish and a dry run has no job with `id-token: write` or `contents: write`. A newer PR dry run of the same ref SHALL cancel the one in progress (`cancel-in-progress: ${{ github.event_name == 'pull_request' }}`); a tag release or a dispatched run is never cancelled. The dry run is not part of `CI Success`, so its result on a PR MUST be read before merge (#904). `[unverified in real CI]`; `workflow_dispatch` has not been tried. | must |

### FR-053

- Old: | FR-053 | WHEN the release workflow runs on a `v*` tag, THE job `extract-version` SHALL fail, before any publishing job starts, IF `project.version` of `python/pyproject.toml` differs from the tag without `v` (compared as is, the same rule as FR-051) OR is not plain `X.Y.Z`, so a pre-release or post-release tag cannot be released, because maturin respells such versions in wheel names (#904). `[unverified in real CI]` | must |
- New: | FR-053 | THE job `extract-version` SHALL run `scripts/release-version.sh` in every run and fail, before any build or publishing job starts, IF the Cargo workspace version or the version of `nodejs/package.json` differs from `project.version` of `python/pyproject.toml`; on a `v*` tag it SHALL also fail IF `project.version` differs from the tag without `v` (compared as is, the same rule as FR-051) OR is not plain `X.Y.Z`, so a pre-release or post-release tag cannot be released, because maturin respells such versions in wheel names (#904, #913). `[unverified in real CI]` | must |

US-002, FR-049 (verification mark) and open-question rows 4 and 15 were updated to match; row 17 was added.

## REMOVED

None.

## Deviations

- `build-nodejs`, `check-node-dist` and `release-gate` also run in the dry run; publishing jobs stay tag-only, and none of the three has secrets or write permissions.
- The npm tarball check moved from `publish-nodejs` to `check-node-dist`, so it gates every registry (#910).
