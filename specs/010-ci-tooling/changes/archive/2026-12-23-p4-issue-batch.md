---
tags:
  - sdd
  - delta
created: 2026-12-23
status: merged
related:
  - "[[010-ci-tooling/spec]]"
---

# Delta: p4-issue-batch (#725 #951 #953)

## ADDED

None.

## MODIFIED

### FR-006

- Old: | FR-006 | THE SYSTEM SHALL provide the version legs `py312`, `py315`, `py315t`, `py314t`, `node22` and `node26` as `.config/mise/config.<env>.toml` files, each selecting one tool version and having its own lockfile. `py315t` pins Python 3.15 and sets `UV_PYTHON=3.15t`, and `py314t` pins 3.14 and sets `UV_PYTHON=3.14t`, because mise pins no free-threaded build and uv downloads it. Environment names SHALL NOT contain dots. `py312`, `py315t`, `py314t`, `node22` and `node26` run on Linux only; `py315` also on macOS and Windows (#904). | must |
- New: | FR-006 | THE SYSTEM SHALL provide the version legs `py312`, `py315`, `py315t`, `py314t`, `node22` and `node26` as `.config/mise/config.<env>.toml` files, each selecting one tool version and having its own lockfile. `py315t` pins Python 3.15 and sets `UV_PYTHON=3.15t`, and `py314t` pins 3.14 and sets `UV_PYTHON=3.14t`, because mise pins no free-threaded build and uv downloads it. The default config and `config.py312.toml` set `UV_PYTHON=3.12` and `config.py315.toml` sets `UV_PYTHON=3.15` in `[env]`, so uv uses the pinned version and not the newest interpreter it manages; this also overrides a `UV_PYTHON` exported by the user, and the Node.js legs inherit 3.12 (#953). Environment names SHALL NOT contain dots. `py312`, `py315t`, `py314t`, `node22` and `node26` run on Linux only; `py315` also on macOS and Windows (#904). | must |

### FR-039

- Old: | FR-039 | THE workspace lint table (`[workspace.lints.clippy]` in `Cargo.toml`) SHALL set `allow_attributes_without_reason = "warn"`, which `lint:clippy` and `lint:clippy-windows` (run with `-D warnings`) turn into a failure, so every `#[allow]` and `#[expect]` carries a `reason`; `#[expect(..., reason)]` is used wherever the lint fires reliably, and `#[allow]` stays only on macro-expanded items and `unsafe_code` items, which the `lint:unsafe-allow` allowlist pins (#698, #715, #727). | must |
- New: | FR-039 | THE workspace lint table (`[workspace.lints.clippy]` in `Cargo.toml`) SHALL set `allow_attributes_without_reason = "warn"`, which `lint:clippy` and `lint:clippy-windows` (run with `-D warnings`) turn into a failure, so every `#[allow]` and `#[expect]` carries a `reason`; `#[expect(..., reason)]` is used wherever the lint fires reliably; `unsafe_code` items use `#[expect(unsafe_code, reason = "...")]` where the lint fires, and on `unsafe_code` `#[allow]` stays only on the Windows-only `win_acl` module; the `lint:unsafe-allow` allowlist pins both (#698, #715, #725, #727). | must |

### FR-053

- Old: | FR-053 | THE job `extract-version` SHALL run `scripts/release-version.sh` in every run and fail, before any build or publishing job starts, IF the Cargo workspace version or the version of `nodejs/package.json` differs from `project.version` of `python/pyproject.toml`; on a `v*` tag it SHALL also fail IF `project.version` differs from the tag without `v` (compared as is, the same rule as FR-051) OR is not plain `X.Y.Z`, so a pre-release or post-release tag cannot be released, because maturin respells such versions in wheel names (#904, #913). It SHALL also fail unless `UV_VERSION` of `release.yml` and `version` of the `setup-uv` step of `yaml-test-suite-xfail-bootstrap.yml` each appear exactly once, quoted, and equal the single uv of `.config/mise/mise.lock`, whatever the spelling of a further pin (#941). `[unverified in real CI]` | must |
- New: | FR-053 | THE job `extract-version` SHALL run `scripts/release-version.sh` in every run and fail, before any build or publishing job starts, IF the Cargo workspace version or the version of `nodejs/package.json` differs from `project.version` of `python/pyproject.toml`; on a `v*` tag it SHALL also fail IF `project.version` differs from the tag without `v` (compared as is, the same rule as FR-051) OR is not plain `X.Y.Z`, so a pre-release or post-release tag cannot be released, because maturin respells such versions in wheel names (#904, #913). It SHALL also fail unless `UV_VERSION` of `release.yml` and `version` of the `setup-uv` step of `yaml-test-suite-xfail-bootstrap.yml` each appear exactly once, quoted, and equal the single uv of `.config/mise/mise.lock`, whatever the spelling of a further pin (#941), and unless `release.yml` names exactly one uv image as FR-063 requires (#951). `[unverified in real CI]` | must |

### FR-063

- Old: | FR-063 | EVERY `astral-sh/setup-uv` step in `release.yml` and `yaml-test-suite-xfail-bootstrap.yml` SHALL pin `version` to the uv of `.config/mise/mise.lock` (0.14.0; `UV_VERSION` in `release.yml`); Dependabot does not bump it, so THE MAINTAINER SHALL change it by hand with the lock; `scripts/release-version.sh` checks `UV_VERSION` and the bootstrap pin (FR-053), but not a `setup-uv` step without any `version`, nor a literal version in a step of `release.yml`. The musl smoke leg uses the uv of its digest-pinned Alpine image instead (#936). | must |
- New: | FR-063 | EVERY `astral-sh/setup-uv` step in `release.yml` and `yaml-test-suite-xfail-bootstrap.yml` SHALL pin `version` to the uv of `.config/mise/mise.lock` (0.14.0; `UV_VERSION` in `release.yml`); Dependabot does not bump it, so THE MAINTAINER SHALL change it by hand with the lock; `scripts/release-version.sh` checks `UV_VERSION` and the bootstrap pin (FR-053), but not a `setup-uv` step without any `version`, nor a literal version in a step of `release.yml`. The musl smoke leg runs the uv of its digest-pinned Alpine image instead (#936): `release.yml` SHALL name exactly one uv image, counting every registry and a reference by digest only or with neither tag nor digest, and it SHALL be `ghcr.io/astral-sh/uv:<uv of the lock>-alpine` with a sha256 digest, which `scripts/release-version.sh` checks (#951). The gate cannot tell whether the digest belongs to the tag, and Docker runs what the digest names, so THE MAINTAINER SHALL change tag and digest together (`docker buildx imagetools inspect ghcr.io/astral-sh/uv:<version>-alpine` prints the digest). | must |

### Open question 16

- Old: | 16 | P3 | Free-threaded version assertion | `uv python find` (FR-027) ignores `UV_PYTHON`; the free-threaded legs pass it because the installed interpreter is the only uv-managed one. | Pass the version to `uv python find` if a leg ever installs two. |
- New: | 16 | P3 | Free-threaded version assertion | `uv python find` (FR-027) ignores `UV_PYTHON`; the free-threaded legs pass it because the installed interpreter is the only uv-managed one. | Pass the version to `uv python find` if a leg ever installs two. Since #953 the default, `py312` and `py315` legs set `UV_PYTHON` too (FR-006), so next to a newer uv-managed interpreter `uv python find` can report one that `uv sync` does not use; check with `uv venv` or `uv sync`. |

## REMOVED

None.

## Deviations

None.
