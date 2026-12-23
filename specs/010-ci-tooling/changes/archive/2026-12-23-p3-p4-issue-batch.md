---
tags:
  - sdd
  - delta
created: 2026-12-23
status: merged
related:
  - "[[010-ci-tooling/spec]]"
---

# Delta: p3-p4-issue-batch (#926 #928 #929 #930 #931 #932 #935 #936)

## ADDED

- | FR-061 | THE job `smoke-python-sdist` of `release.yml` SHALL install the built sdist with `pip` into a clean virtual environment, without a repository checkout, and parse a document, so platforms without a wheel have an installable sdist before anything is published (#931). `[unverified in real CI]`; the install was run locally on macOS. | must |
- | FR-062 | THE `publish-nodejs` job SHALL publish through `scripts/publish-npm.sh DIR` (it checks out the repository for the script), so a repeated run of a tag can finish a release (#930): the directory MUST hold exactly one tarball; a registry answer of 404 for `name/version` publishes it; 200 skips publishing, with a message when `dist.integrity` equals that of the tarball and a `::warning::` with both values otherwise (a rebuilt native binary need not be bit-identical); any other status, or an unreachable registry after retries, fails the job. The script has a `--self-test` (FR-058). `[unverified in real CI]` | must |
- | FR-063 | EVERY `astral-sh/setup-uv` step in `release.yml` and `yaml-test-suite-xfail-bootstrap.yml` SHALL pin `version` to the uv of `.config/mise/mise.lock` (0.14.0; `UV_VERSION` in `release.yml`); Dependabot does not bump it, so THE MAINTAINER SHALL change it by hand with the lock. The musl smoke leg uses the uv of its digest-pinned Alpine image instead (#936). | must |

## MODIFIED

### FR-047

- Old: | FR-047 | THE release workflow SHALL use no build caches, SHALL declare workflow permissions per job in the labeling and automerge workflows, and SHALL pin `maturin` to `1.16.*`; the job `check-node-dist` SHALL pack the npm tarball, verify that it holds exactly the seven release binaries and both license texts and exports no test hooks, and hand that tarball to `publish-nodejs`, so a defect in it stops every registry (#814, #817, #910). | must |
- New: | FR-047 | THE release workflow SHALL use no build caches, SHALL declare workflow permissions per job in the labeling and automerge workflows, and SHALL pin `maturin` to `1.16.*`; the job `check-node-dist` SHALL pack the npm tarball, verify that it holds exactly the seven release binaries and both license texts and exports no test hooks, and hand that tarball to `publish-nodejs` (which publishes it through FR-062), so a defect in it stops every registry (#814, #817, #910). | must |

### FR-050

- Old: | FR-050 | THE release workflow SHALL build the wheels in one job, `build-python-wheels`, with one maturin step over a platform by interpreter matrix (3.12, 3.14t, 3.15; no 3.14t on Windows), one interpreter per leg, because maturin given several at once builds a `cp312-cp312` wheel instead of abi3: `cp312-abi3` and `cp315-abi3.abi3t` wheels for Linux (glibc and musl, x86_64 and aarch64), macOS (x86_64, arm64) and Windows, and `cp314-cp314t` wheels for Linux and macOS (#919). THE job `smoke-python-wheel` SHALL run `scripts/smoke-wheels.sh` on all seven platforms (musl in a uv Alpine image pinned by digest) on 3.12, 3.14, 3.14t, 3.15 and 3.15t (no 3.14t on Windows): the script installs the wheel, asserts its ABI tag (3.12 and 3.14: `cp312-abi3`; 3.14t: `cp314-cp314t`; 3.15 and 3.15t: `cp315-abi3.abi3t`), because `cp312-abi3` also installs on 3.15 and would hide a broken abi3t wheel, and parses a document (#904, #913). `[unverified in real CI]` | must |
- New: | FR-050 | THE release workflow SHALL build the wheels in one job, `build-python-wheels`, with one maturin step over a platform by interpreter matrix (3.12, 3.14t, 3.15; no 3.14t on Windows), one interpreter per leg, because maturin given several at once builds a `cp312-cp312` wheel instead of abi3: `cp312-abi3` and `cp315-abi3.abi3t` wheels for Linux (glibc and musl, x86_64 and aarch64), macOS (x86_64, arm64) and Windows, and `cp314-cp314t` wheels for Linux and macOS (#919). THE job `smoke-python-wheel` SHALL run `scripts/smoke-wheels.sh` on all seven platforms (musl in a uv Alpine image pinned by digest) on 3.12, 3.14, 3.14t, 3.15 and 3.15t (no 3.14t on Windows): the script installs the wheel, asserts its ABI tag (3.12 and 3.14: `cp312-abi3`; 3.14t: `cp314-cp314t`; 3.15 and 3.15t: `cp315-abi3.abi3t`), because `cp312-abi3` also installs on 3.15 and would hide a broken abi3t wheel, and parses a document (#904, #913). The script SHALL work in a fresh temporary directory that it removes on exit and SHALL have a `--self-test` of negative cases with a stub `uv` (#932). `[unverified in real CI]` | must |

### FR-051

- Old: | FR-051 | BEFORE publishing to PyPI THE release workflow SHALL fail, in the job `check-python-dist` (`scripts/check-python-dist.sh`, with a `--self-test` of negative cases), unless `dist/` holds exactly one wheel for every expected ABI and platform, the sdist `fastyaml_rs-<version>.tar.gz`, and no other file (#906). The set is 20 wheels: `cp312-abi3`, `cp314-cp314t` and `cp315-abi3.abi3t` for `manylinux*` x86_64 and aarch64, `musllinux_1_2` x86_64 and aarch64, `macosx_*` x86_64 and arm64, and `win_amd64`, without `cp314-cp314t` on Windows. The minimum glibc and macOS versions in the platform tags are not asserted. `<version>` is compared as is (no pre-release mapping): the tag without `v`, or in a dry run (FR-052) `project.version` of `python/pyproject.toml`. EVERY publishing job (`publish-crates`, `publish-python`, `publish-nodejs`) SHALL need the job `release-gate`, which needs `extract-version`, `verify-tests`, `check-python-dist`, `smoke-python-wheel` and `check-node-dist` (#910). `[unverified in real CI]`: the script was exercised locally. | must |
- New: | FR-051 | BEFORE publishing to PyPI THE release workflow SHALL fail, in the job `check-python-dist` (`scripts/check-python-dist.sh`, with a `--self-test` of negative cases), unless `dist/` holds exactly one wheel for every expected ABI and platform, the sdist `fastyaml_rs-<version>.tar.gz`, and no other file (#906). The set is 20 wheels: `cp312-abi3`, `cp314-cp314t` and `cp315-abi3.abi3t` for `manylinux*` x86_64 and aarch64, `musllinux_1_2` x86_64 and aarch64, `macosx_*` x86_64 and arm64, and `win_amd64`, without `cp314-cp314t` on Windows. The minimum glibc and macOS versions in the platform tags are not asserted. `<version>` is compared as is (no pre-release mapping): the tag without `v`, or in a dry run (FR-052) `project.version` of `python/pyproject.toml`. EVERY publishing job (`publish-crates`, `publish-python`, `publish-nodejs`) SHALL need the job `release-gate`, which needs `extract-version`, `verify-tests`, `check-python-dist`, `smoke-python-wheel`, `smoke-python-sdist`, `check-node-dist` and `build-cli-binaries` (#910, #928, #931). `check-python-dist` SHALL upload the distributions it checked as the artifact `python-dist`, and `publish-python` and the GitHub release assets SHALL take the Python files only from it (#935). `[unverified in real CI]`: the script was exercised locally. | must |

### FR-052

- Old: | FR-052 | THE release workflow SHALL offer a dry run that publishes nothing, triggered by `workflow_dispatch` and by a `pull_request` that changes `.github/workflows/release.yml`, `.cargo/config.toml`, `Cargo.toml`, `Cargo.lock`, `python/Cargo.toml`, `python/pyproject.toml`, `nodejs/package.json`, `scripts/release-version.sh`, `scripts/check-python-dist.sh` or `scripts/smoke-wheels.sh` (#911). It runs `extract-version`, `verify-tests`, `build-python-wheels`, `build-python-sdist`, `smoke-python-wheel`, `check-python-dist`, `build-nodejs`, `check-node-dist` and `release-gate`. `publish-crates`, `publish-python`, `publish-nodejs`, `build-cli-binaries`, `create-github-release` and `verify-release` SHALL run only on a push of a `v*` tag (`github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')`), so a dispatch on a tag does not publish and a dry run has no job with `id-token: write` or `contents: write`. A newer PR dry run of the same ref SHALL cancel the one in progress (`cancel-in-progress: ${{ github.event_name == 'pull_request' }}`); a tag release or a dispatched run is never cancelled. The dry run is not part of `CI Success`, so its result on a PR MUST be read before merge (#904). `[unverified in real CI]`; `workflow_dispatch` has not been tried. | must |
- New: | FR-052 | THE release workflow SHALL offer a dry run that publishes nothing, triggered by `workflow_dispatch` and by a `pull_request` that changes `.github/workflows/release.yml`, `.cargo/config.toml`, `Cargo.toml`, `Cargo.lock`, `python/Cargo.toml`, `python/pyproject.toml`, `nodejs/package.json`, `scripts/release-version.sh`, `scripts/check-python-dist.sh`, `scripts/smoke-wheels.sh` or `scripts/publish-npm.sh` (#911). It runs `extract-version`, `verify-tests`, `build-python-wheels`, `build-python-sdist`, `smoke-python-wheel`, `smoke-python-sdist`, `check-python-dist`, `build-nodejs`, `check-node-dist`, `build-cli-binaries` and `release-gate` (#928, #931). `publish-crates`, `publish-python`, `publish-nodejs`, `create-github-release` and `verify-release` SHALL run only on a push of a `v*` tag (`github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')`), so a dispatch on a tag does not publish and a dry run has no job with `id-token: write` or `contents: write`. A newer PR dry run of the same ref SHALL cancel the one in progress (`cancel-in-progress: ${{ github.event_name == 'pull_request' }}`); a tag release or a dispatched run is never cancelled. The dry run is not part of `CI Success`, so its result on a PR MUST be read before merge (#904). `[unverified in real CI]`; `workflow_dispatch` has not been tried. | must |

### FR-058

- Old: | FR-058 | THE job `Release Scripts` (`release-scripts`) SHALL run `mise run test:release-scripts` (the `--self-test` of `scripts/release-version.sh` and `scripts/check-python-dist.sh`; `install: false`) without a `changes` filter; `ci-success` SHALL list it in `needs` and require the result `success` (#913). `[unverified in real CI]` | must |
- New: | FR-058 | THE job `Release Scripts` (`release-scripts`) SHALL run `mise run test:release-scripts` (the `--self-test` of `scripts/release-version.sh`, `scripts/check-python-dist.sh`, `scripts/smoke-wheels.sh` and `scripts/publish-npm.sh`; `install: false`) without a `changes` filter; `ci-success` SHALL list it in `needs` and require the result `success` (#913). `[unverified in real CI]` | must |

### FR-060

- Old: | FR-060 | THE job `verify-release` SHALL fail unless `https://pypi.org/pypi/fastyaml-rs/<version>/json` answers for the released version, with retries; the crates.io and npm checks of that job only warn (#909). `[unverified in real CI]` | must |
- New: | FR-060 | THE job `verify-release` SHALL fail unless the released version of each published package answers, with retries: the four crates on crates.io (requested with an identifying `User-Agent`), `fastyaml-rs` on PyPI and `fastyaml-rs` on npm (#909, #929). `[unverified in real CI]`: the steps were run locally against the real registries. | must |

### Open question 15

- Old: | 15 | P2 | Release workflow (#904, #910, #919) | The `test-python` legs passed in main push run 51163441941, and a dry run of the previous `release.yml` built and checked the Python distributions (run 51160261306). The restructured workflow (wheel matrix, seven smoke platforms, `check-node-dist`, `release-gate`) has not run in CI; the musl smoke leg was not run locally. `setup-python` `3.15t` is not used by the matrix. The dry run builds no `fy` binary. | Read the dry run of the PR before merge. |
- New: | 15 | P2 | Release workflow (#904, #910, #919, #928-#932, #935) | The `test-python` legs passed in main push run 51163441941, and a dry run of the previous `release.yml` built and checked the Python distributions (run 51160261306). The restructured workflow (wheel matrix, seven smoke platforms, sdist smoke, `check-node-dist`, `fy` binaries in the dry run, `release-gate`) has not run in CI; the musl smoke leg was not run locally; `publish-*` and `verify-release` run only on a tag. `setup-python` `3.15t` is not used by the matrix. | Read the dry run of the PR before merge. |

### Open question 18

- Old: | 18 | P4 | `node26` lockfile | It lags behind the current Node.js 26 release. | open, #926 |
- New: | 18 | P4 | `node26` lockfile | **Resolved** (#926): locks Node.js 26.15.1. | None. |

## REMOVED

None.

## Deviations

- The npm publish step is a script with a self-test instead of inline shell, because `publish-nodejs` does not run in the dry run (#930).
- A published npm version with a different integrity warns and skips instead of failing, so a repeated run of a tag can finish the release (#930).
- `create-github-release` also takes the checked `python-dist`, beyond the `publish-python` named in #935.
