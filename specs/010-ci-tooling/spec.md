---
aliases:
  - CI tooling
  - mise toolchain
tags:
  - sdd
  - spec
  - ci
  - tooling
created: 2026-11-01
status: reverse-specified
related:
  - "[[constitution]]"
  - "[[009-limits-security/spec|Limits and security]]"
  - "[[cross-feature-open-questions]]"
---

# Feature: CI tooling (mise toolchain and tasks)

> [!info] Metadata
> **Scope**: `.config/mise/config.toml`, `.config/mise/config.<env>.toml`, the matching lockfiles and the jobs of `.github/workflows/ci.yml` that install tools and run checks. Not product behavior: this spec covers how the repository's checks are installed and run.
> **Baseline**: PR #669 (issue #665) is merged; the spec is kept in sync with `main` through v0.9.0 (PRs #674, #684, #686, #693, #698, #715, #727 and later, through #944). Windows and macOS legs, `MISE_SAFE` installs and the version assertions are verified by main push run 41342007315 (see section 8); the remaining unverified points are listed in section 8. The adoption decision (adopt partially, issue #675) is recorded in section 8 item 9.

> [!note] Verification marks
> Constitution section 5 reads MUST as verified in code. Requirements that have not run in a real CI job carry `[unverified in real CI]`; everything else is verified by inspection of the files or a local run (`mise install --locked --dry-run`, actionlint, zizmor). Verified-in-CI claims cite run 41342007315 (push to main, all Windows, macOS and Linux legs green).

## 1. Purpose and value

Before this feature each CI job installed its own tools through a different action (`setup-node`, `setup-python`, `setup-uv`, `pnpm/action-setup`, `taiki-e/install-action`) and repeated the check commands inline, so a contributor could not reproduce a job without reading the workflow. This feature pins the non-Rust tools in one lockfile and defines every check as a named task, so CI and a developer's machine run the same commands with the same tool versions.

### Non-goals

- Replacing rustup. Rust toolchains (stable, nightly, beta, MSRV) are not managed by mise.
- Requiring mise for contributors or users. Plain `cargo`, `pnpm` and `uv` stay supported.
- Changing what the checks verify. A task is a verbatim move of the command CI ran before.
- Release automation.

## 2. User stories

### US-001: Reproduce a CI job locally (P1)

AS A contributor I WANT to run the exact command of a failing CI job SO THAT I can fix it without pushing.

```
GIVEN a failing "Lint (rust)" job
WHEN  I run `mise install --locked && mise run lint:clippy`
THEN  the same cargo invocation as CI runs with RUSTFLAGS="-D warnings"
```

### US-002: Run the pre-PR gate with one command (P1)

AS A contributor I WANT `mise run ci` to run format, lint, doc, test and deny checks sequentially SO THAT I do not have to remember the list.

```
GIVEN a clean checkout with `mise install --locked` done
WHEN  I run `mise run ci`
THEN  fmt:check, lint, test:release-scripts, doc, test:rust, test:python, test:nodejs, check:node-package, deny, audit:python and secrets run one after another and the first failure stops the run
```

### US-003: Update a tool version safely (P2)

AS A maintainer I WANT a version bump to be a reviewable lockfile diff with checksums SO THAT a changed tool cannot enter CI unnoticed.

```
GIVEN a PR that bumps `node` in .config/mise/config.toml
WHEN  `mise lock --platform linux-x64,linux-arm64,macos-arm64,windows-x64` is rerun
THEN  the .config/mise/mise.lock diff shows the new version and a sha256 per platform
```

### US-004: Test a version leg locally (P2)

AS A contributor I WANT `MISE_ENV=py312 mise run test:python` SO THAT I reproduce the Python 3.12 matrix leg.

```
GIVEN .config/mise/config.py312.toml and mise.py312.lock
WHEN  I run `MISE_ENV=py312 mise install --locked && MISE_ENV=py312 mise run test:python`
THEN  the Python 3.12 pinned in the lock runs the binding tests
```

## 3. Functional requirements

Requirement ids are unique across this spec and are never reused or suffixed: a new requirement takes the highest existing id plus one, in whichever subsection it belongs (#912).

### 3.1 Tools and lock policy

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-001 | THE SYSTEM SHALL declare Node.js (24), pnpm (10.33.0), Python (3.12), uv, cargo-nextest, cargo-deny, cargo-hack, cargo-llvm-cov, cargo-semver-checks and gitleaks in `.config/mise/config.toml`; uv, gitleaks and the cargo tools are declared as `latest` and become reproducible only through the lockfile (FR-002). | must |
| FR-002 | THE SYSTEM SHALL commit `.config/mise/mise.lock` with a sha256 checksum per tool and platform for `linux-x64`, `linux-arm64`, `macos-arm64` and `windows-x64`. The `linux-x64`, `macos-arm64` and `windows-x64` entries have been installed in CI (run 41342007315); `linux-arm64` is checksum-complete but installed by no job (section 8). | must |
| FR-003 | WHEN a tool is added or a version changes, THE MAINTAINER SHALL regenerate `.config/mise/mise.lock` and every `.config/mise/mise.<env>.lock` with `mise lock --platform linux-x64,linux-arm64,macos-arm64,windows-x64` (with `MISE_ENV` set for the env lockfiles) in the same PR. | must |
| FR-004 | THE SYSTEM SHALL install tools in CI with `--locked` (added by the setup action when a lockfile exists), together with `MISE_SAFE`, on Linux, macOS and Windows runners (run 41342007315). | must |
| FR-005 | THE SYSTEM SHALL prefer the `aqua:` backend, then `github:`; it SHALL NOT use the `cargo:` backend (source builds, no lock of transitive tools). `github:` is used for cargo-nextest, cargo-hack and cargo-semver-checks, which aqua lacks. The nextest id carries `[version_prefix=cargo-nextest-]`, and `install_args` MUST repeat the id verbatim (`github:nextest-rs/nextest[version_prefix=cargo-nextest-]`); `install_args` splitting by the setup action works on Linux, macOS and Windows (run 41342007315). | must |
| FR-006 | THE SYSTEM SHALL provide the version legs `py312`, `py315`, `py315t`, `py314t`, `node22` and `node26` as `.config/mise/config.<env>.toml` files, each selecting one tool version and having its own lockfile. `py315t` pins Python 3.15 and sets `UV_PYTHON=3.15t`, and `py314t` pins 3.14 and sets `UV_PYTHON=3.14t`, because mise pins no free-threaded build and uv downloads it. The default config and `config.py312.toml` set `UV_PYTHON=3.12` and `config.py315.toml` sets `UV_PYTHON=3.15` in `[env]`, so uv uses the pinned version and not the newest interpreter it manages; this also overrides a `UV_PYTHON` exported by the user, and the Node.js legs inherit 3.12 (#953). Environment names SHALL NOT contain dots. `py312`, `py315t`, `py314t`, `node22` and `node26` run on Linux only; `py315` also on macOS and Windows (#904). | must |

### 3.2 Tasks

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-010 | THE SYSTEM SHALL define a task for every check CI runs through mise: `fmt:check{,:rust,:python,:nodejs}`, `lint{,:clippy,:unsafe-allow,:clippy-hack,:python,:nodejs}`, `test:release-scripts`, `audit:nodejs`, `audit:python`, `secrets`, `check:node-package`, `doc`, `test:rust`, `test:yaml-suite`, `test:core-no-arena`, `build:{fy,python,nodejs}`, `test:{python,nodejs}`, `release:nodejs`, `coverage:{rust,python,nodejs}`, `deny`, `semver`, `lint:clippy-windows`, `lint:clippy-wasm`, `msrv`, plus `fmt` and `ci`. | must |
| FR-011 | EACH task SHALL run the same command as the CI job that calls it; the only non-blocking check is `semver`. `lint:python` runs strict `mypy` over `fast_yaml` and `scripts`, and a second relaxed-annotation run over `tests`, and fails on either (#788). | must |
| FR-012 | THE `ci` task SHALL run `fmt:check`, `lint`, `test:release-scripts`, `doc`, `test:rust`, `test:python`, `test:nodejs`, `check:node-package`, `deny`, `audit:python` and `secrets` sequentially, not through parallel `depends`, because parallel runs race on the cargo lock and on `pnpm install`. | must |
| FR-013 | THE SYSTEM SHALL set `RUSTFLAGS` and `RUSTDOCFLAGS` in the `env` of the task that needs them, not in a global `[env]`. | must |
| FR-014 | THE SYSTEM SHALL NOT declare `sources`/`outputs` on build tasks, so a restored `target/` cannot make a task skip a needed rebuild. | must |
| FR-015 | THE binding test tasks (`test:python`, `test:nodejs`) SHALL set `FY_BIN` to the debug `fy` binary, with `.exe` on Windows (verified on windows-latest, run 41342007315); the `coverage:*` tasks run on Linux only and set it without `.exe`. | must |
| FR-016 | THE tasks `build:python` and `build:nodejs` SHALL depend on `build:fy`, and the test and coverage tasks SHALL depend only on their own build task, so `fy` and each extension build once and not concurrently. | must |
| FR-064 | THE `build:python` task SHALL delete `python/fast_yaml/_core*.so` and `_core*.pyd` between `uv sync` and `maturin develop`, keeping `_core.pyi`, because a stale extension of another ABI tag shadows the fresh build (#946). | must |
| FR-065 | THE `test:nodejs` task SHALL run `cargo test -p fast-yaml-nodejs --lib --features test-panic` and then `pnpm test`, with `RUSTFLAGS="-D warnings"`, so the Rust unit tests of the binding crate, which every workspace-wide test and coverage task excludes, fail the `Test NodeJS` job (#976). | must |

### 3.3 CI integration

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-020 | EACH migrated job SHALL install tools with `jdx/mise-action` pinned to a full commit SHA, `cache: false`, `version: 2026.10.25` (the mise release the lockfiles were generated with; Dependabot does not bump it, so change all occurrences together and keep it equal to that release), and an `install_args` list limited to the tools the job uses, or `install: false` when the job needs no mise-managed tool (`Lint (rust)`, `Unsafe Allowances`, `Release Scripts`). | must |
| FR-021 | THE workflow SHALL set `MISE_TASK_RUN_AUTO_INSTALL=false` at workflow level so a tool missing from `install_args` fails the job. | must |
| FR-022 | THE `MISE_SAFE=1` setting SHALL apply to every install step that installs tools and to no other step, because safe mode disables `mise run`; the `install: false` steps (`Lint (rust)`, `Unsafe Allowances`, `Release Scripts`) do not set it. Verified on Linux, macOS and Windows (run 41342007315). | must |
| FR-023 | WHEN a matrix leg needs a non-default tool version, THE workflow SHALL select it through `MISE_ENV` set from the leg's `mise-env` field, and SHALL leave `MISE_ENV` unset (not empty) for default legs. `test-python` sets it as job env (always non-empty); `test-nodejs` exports it through `$GITHUB_ENV` in a step before the setup action, only when the field is non-empty. The behavior of an empty `MISE_ENV` is `[unverified in real CI]`, which is why it is avoided. | must |
| FR-024 | THE `changes` job SHALL treat `.config/mise/**` as a CI-relevant path, and root tool configuration (`**/clippy.toml`, `.cargo/**`, `deny.toml`, `.config/nextest.toml`, `rust-toolchain*`, `**/rustfmt.toml`) and `fuzz/**` SHALL run the Rust jobs (#790); `scripts/check-node-package.mjs` runs the Node.js jobs. | must |
| FR-025 | NEW CI jobs SHALL call `mise run <task>` instead of a `setup-*` action followed by inline commands. | must |
| FR-026 | THE `CI Success` job (`ci-success`) SHALL remain the only required check and SHALL list every gating job in `needs`, including `changes`; other job names MAY change. `changes` and `secrets` MUST have result `success`: `skipped` and `cancelled` fail `CI Success`, because a non-successful `changes` skips every dependent job. The other jobs keep the success-or-skipped rule. | must |
| FR-027 | WHEN a job selects a Python or Node.js version, THE job SHALL assert after setup that the interpreter in use has the matrix version (`uv python find` in `python/`; `node --version`), so an ignored `MISE_ENV` or a uv-downloaded Python fails the job. The assertion steps run through mise shims on Windows (verified, run 41342007315). | must |
| FR-028 | THE steps that report an independent failure class (SARIF, Verify Clippy, `doc` in `Lint (rust)`; the format step in `Python Quality Checks`) SHALL run under `if: ${{ !cancelled() }}`, so one push reports every failed class; the job still fails. | should |

| FR-029 | THE `Test Rust (windows-latest)` leg SHALL run `mise run lint:clippy-windows` (`cargo clippy -p fast-yaml-core -p fast-yaml-linter -p fast-yaml-parallel -p fast-yaml-cli --all-targets --all-features -- -D warnings`) after the tests, under `if: ${{ !cancelled() && runner.os == 'Windows' }}`, so `cfg(windows)` code is clippy-linted on the platform that compiles it. WHEN the task runs on any other host, THE task SHALL lint for `--target x86_64-pc-windows-gnu`, so it checks `cfg(windows)` code or fails; this needs that rustup target and the mingw-w64 C compiler, and the msvc target is not used because it cannot build the `alloca` dev-dependency off Windows. The scope is the non-FFI workspace crates (#698, #966). | must |
| FR-034 | `rust-version` in `[workspace.package]` of the root `Cargo.toml` SHALL be the only version the MSRV check reads: the `msrv` task runs `cargo hack check --rust-version --workspace --all-targets --all-features --locked`, which checks each package on the toolchain of its `rust-version` (major.minor, latest patch) and installs it if absent. The `msrv` job (`Check MSRV`) installs stable through `dtolnay/rust-toolchain` and cargo-hack through `install_args: github:taiki-e/cargo-hack`, and neither the job nor the task names a version. `fuzz/Cargo.toml` declares none. WHEN the MSRV changes, THE MAINTAINER SHALL change `rust-version` and, in the same PR, every hand-written copy in documentation, specs and the bug report template, found with `git grep -nF '<old major.minor>'` (history such as `CHANGELOG.md` and `changes/archive/` excepted). The value stays quoted in YAML, where an unquoted `1.100` is the number 1.1 (#916). `[unverified in real CI]` | must |
| FR-035 | THE `Unsafe Allowances` job (`unsafe-allow`) SHALL run `mise run lint:unsafe-allow` (`scripts/check-unsafe-allow.sh` and its `--self-test`, which rejects mutated copies of the tree: forbid turned into allow, allow moved to a wider item, hyphenated spelling, `cap-lints`, `#[path]` and `include!` of a Markdown file, a dependency on `fuzz/`, a crate without workspace lints; `install: false`) on every push, pull request and scheduled run, without a `changes` filter, so a diff touching only `nodejs/`, `scripts/` or workflows is checked; `ci-success` SHALL list it in `needs` and require the result `success` (`skipped` fails), as for `changes`. The script contract is in [[009-limits-security/spec]] FR-035; `lint:unsafe-allow` is part of the `lint` aggregate and so of `mise run ci`. `.github/CODEOWNERS` SHALL name the owners of `scripts/check-unsafe-allow.sh`, `scripts/unsafe-allow.allowlist`, `.config/mise/`, `.github/workflows/` and itself; owner review is enforced only once the `master` ruleset enables "Require review from Code Owners", which is currently NOT enabled (see [[009-limits-security/spec]] FR-035). | must |

### 3.4 Security

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-030 | THE `[env]` section of any mise config SHALL NOT contain secrets; the files are committed. | must |
| FR-031 | THE workflow SHALL keep `permissions: contents: read` at top level and `persist-credentials: false` on checkout. | must |
| FR-036 | THE `Lint (rust)` job SHALL run `mise run lint:clippy-wasm` (`cargo clippy -p fast-yaml-parallel --lib --all-features --target wasm32-wasip1 -- -D warnings`) with the `wasm32-wasip1` target installed by `dtolnay/rust-toolchain`, so the `cfg(not(any(unix, windows)))` fallback branches are clippy-linted (#698). The task is also listed in FR-010. | must |
| FR-037 | EVERY `jdx/mise-action` step SHALL pass `sha256` of the mise binary matching `version`, the SHA256 of the extracted `mise` / `mise.exe` binary (not the archive hash listed for `.tar.gz`/`.zip` assets in the release `SHASUMS256.txt`; obtain it by extracting the release archive and hashing the binary), held in the workflow-level `MISE_SHA256_LINUX_X64`, `MISE_SHA256_MACOS_ARM64` and `MISE_SHA256_WINDOWS_X64` variables; matrix jobs select the value by `runner.os`. A mise version bump MUST update the three hashes together with every `version:` (#693). | must |
| FR-038 | THE `.github/dependabot.yml` entries for `cargo`, `pip` (`/python`) and `npm` (`/nodejs`, which covers the pnpm lockfile) SHALL set `cooldown: default-days: 7`, so a freshly published release is not proposed for a week. Dependabot opens the PR only after the cooldown, so `dependabot-automerge.yml` (which acts on already opened PRs) cannot bypass it; security updates are not delayed by cooldown (#693). | must |
| FR-057 | THE `.github/dependabot.yml` cargo entry SHALL define a group `jsonschema-referencing` (patterns `jsonschema*` and `referencing`; update-types major, minor, patch), declared before the catch-all `rust-minor-patch` group because Dependabot assigns a dependency to the first matching group, so the lockstep-released crates are bumped in one PR (#866). | must |
| FR-032 | ALL actions SHALL be pinned to a full commit SHA with a version comment. | must |
| FR-033 | THE lockfiles SHALL be reviewed like code: a lock diff that changes a version or checksum not mentioned in the PR is a review blocker. | should |
| FR-039 | THE workspace lint table (`[workspace.lints.clippy]` in `Cargo.toml`) SHALL set `allow_attributes_without_reason = "warn"`, which `lint:clippy` and `lint:clippy-windows` (run with `-D warnings`) turn into a failure, so every `#[allow]` and `#[expect]` carries a `reason`; `#[expect(..., reason)]` is used wherever the lint fires reliably; `unsafe_code` items use `#[expect(unsafe_code, reason = "...")]` where the lint fires, the Windows-only `win_acl` module included (checked by `lint:clippy-windows` on Windows), and the `lint:unsafe-allow` allowlist pins those attributes (#698, #715, #725, #727, #958). | must |
| FR-040 | THE repository SHALL set `build.warnings = "deny"` in `.cargo/config.toml` so compiler warnings fail local builds as `-D warnings` does in CI; `cargo check --config 'build.warnings="warn"'` is the documented work-in-progress escape hatch, and the key needs cargo 1.97 or newer (the MSRV 1.100 satisfies it) (#734). The one exception is `.github/workflows/release.yml`, which SHALL set `CARGO_BUILD_WARNINGS=warn` at workflow level: the GNU ld 4.8.5 of the manylinux2014 aarch64 cross image emits a `linker_messages` warning that would otherwise fail the wheel build. Other CI workflows and local builds still deny (#904). | must |
| FR-041 | `lint:clippy-hack` SHALL also run `cargo hack check --locked --feature-powerset --workspace --exclude fast-yaml --exclude fast-yaml-nodejs`, so manifest lints and a build without dev-dependencies are covered (#776). | must |
| FR-042 | Node.js installs in tasks and workflows SHALL use `pnpm install --frozen-lockfile`, and Python syncs `uv sync --locked` (#791, #817). | must |
| FR-043 | THE job `Codecov Upload` (`codecov-upload`) SHALL be the only `ci.yml` job with `id-token: write`: the three coverage jobs only archive their reports, and this job downloads them and uploads each through OIDC (`use_oidc: true`, `disable_search: true`, `plugins: noop`, `fail_ci_if_error: false`) without a repository token. It runs when at least one coverage job succeeded and is not part of `ci-success` (#825). `[unverified in real CI]` |
| FR-044 | THE job `test-rust` (ubuntu, stable) SHALL check out `yaml/yaml-test-suite` at `data-2022-01-17` and run `mise run test:yaml-suite`, the ignored parallel-loading parity tests of `fast-yaml-parallel` ([[005-batch-parallel/spec]] FR-027). `[unverified in real CI]` |
| FR-045 | Release builds SHALL fail on a stale `Cargo.lock`: maturin wheel builds and the `fy` binary build pass `--locked`; the sdist and npm jobs run `cargo metadata --locked` first, because `maturin sdist` and `napi build` do not take it (#828). `[unverified in real CI]` |
| FR-054 | THE `Secret Scan` job SHALL run `mise run secrets` (gitleaks over the whole history, `.github/gitleaks.toml`) without a `changes` filter; the allowlist is limited by path and pattern to reviewed false positives (#818). | must |
| FR-055 | THE `Python Quality Checks` job SHALL run `mise run audit:python` (`uv audit` of `python/uv.lock`); it lives in that job rather than in `Security Audit` (#818). | must |
| FR-056 | THE `deny` task SHALL also check advisories of the `fuzz/` workspace with its lockfile in sync; `deny.toml` SHALL ban `ring` (with a user-approved license exception `MIT-0` for `borrow-or-share`), deny wildcard requirements (path dependencies of unpublished crates excepted) and unknown registries or git sources (#817, #818). | must |
| FR-046 | THE fuzz workflow SHALL fail on an out-of-sync `fuzz/Cargo.lock` and run `parse`, `parse_parallel`, `format`, `lint`, `validate_differential`, `format_options`, `lint_config`, `convert_json` and `schema_cost` (pattern-budget ratios; seeds in `scripts/fuzz-seed-corpus.sh`) (#758, #818, #877). `.config/nextest.toml` SHALL give `schema_scan_cost` `threads-required = 'num-cpus'` (timing test) and `budget_tests` a 60 s x 3 `slow-timeout`. | must |
| FR-047 | THE release workflow SHALL use no build caches, SHALL declare workflow permissions per job in the labeling and automerge workflows, and SHALL pin `maturin` to `1.16.*`; the job `check-node-dist` SHALL pack the npm tarball, verify that it holds exactly the seven release binaries and both license texts and exports no test hooks, and hand that tarball to `publish-nodejs` (which publishes it through FR-062), so a defect in it stops every registry (#814, #817, #910). | must |
| FR-048 | THE `Test NodeJS` leg for Node 24 on Linux SHALL run `mise run check:node-package` (#820). | must |
| FR-049 | THE `Test Python` matrix SHALL cover 3.12 (the abi3 floor) on Linux, 3.15 on Linux, macOS and Windows, and free-threaded 3.15t and 3.14t on Linux (each with an assertion that the interpreter is built without the GIL; the workflow derives the free-threaded version from the matrix), and `Test NodeJS` SHALL cover 22, 24 and 26 on Linux (#789, #771, #904). The Python legs passed in main push run 51163441941. | must |
| FR-050 | THE release workflow SHALL build the wheels in one job, `build-python-wheels`, with one maturin step over a platform by interpreter matrix (3.12, 3.14t, 3.15; no 3.14t on Windows), one interpreter per leg, because maturin given several at once builds a `cp312-cp312` wheel instead of abi3: `cp312-abi3` and `cp315-abi3.abi3t` wheels for Linux (glibc and musl, x86_64 and aarch64), macOS (x86_64, arm64) and Windows, and `cp314-cp314t` wheels for Linux and macOS (#919). THE job `smoke-python-wheel` SHALL run `scripts/smoke-wheels.sh` on all seven platforms (musl in a uv Alpine image pinned by digest) on 3.12, 3.14, 3.14t, 3.15 and 3.15t (no 3.14t on Windows): the script installs the wheel, asserts its ABI tag (3.12 and 3.14: `cp312-abi3`; 3.14t: `cp314-cp314t`; 3.15 and 3.15t: `cp315-abi3.abi3t`), because `cp312-abi3` also installs on 3.15 and would hide a broken abi3t wheel, and parses a document (#904, #913). The script SHALL work in a fresh temporary directory that it removes on exit and SHALL have a `--self-test` of negative cases with a stub `uv` (#932). `[unverified in real CI]` | must |
| FR-051 | BEFORE publishing to PyPI THE release workflow SHALL fail, in the job `check-python-dist` (`scripts/check-python-dist.sh`, with a `--self-test` of negative cases), unless `dist/` holds exactly one wheel for every expected ABI and platform, the sdist `fastyaml_rs-<version>.tar.gz`, and no other file (#906). The set is 20 wheels: `cp312-abi3`, `cp314-cp314t` and `cp315-abi3.abi3t` for `manylinux*` x86_64 and aarch64, `musllinux_1_2` x86_64 and aarch64, `macosx_*` x86_64 and arm64, and `win_amd64`, without `cp314-cp314t` on Windows. The minimum glibc and macOS versions in the platform tags are not asserted. `<version>` is compared as is (no pre-release mapping): the tag without `v`, or in a dry run (FR-052) `project.version` of `python/pyproject.toml`. EVERY publishing job (`publish-crates`, `publish-python`, `publish-nodejs`) SHALL need the job `release-gate`, which needs `extract-version`, `verify-tests`, `check-python-dist`, `smoke-python-wheel`, `smoke-python-sdist`, `check-node-dist` and `build-cli-binaries` (#910, #928, #931). `check-python-dist` SHALL upload the distributions it checked as the artifact `python-dist`, and `publish-python` and the GitHub release assets SHALL take the Python files only from it (#935). `[unverified in real CI]`: the script was exercised locally. | must |
| FR-052 | THE release workflow SHALL offer a dry run that publishes nothing, triggered by `workflow_dispatch` and by a `pull_request` that changes `.github/workflows/release.yml`, `.cargo/config.toml`, `Cargo.toml`, `Cargo.lock`, `python/Cargo.toml`, `python/pyproject.toml`, `nodejs/package.json`, `scripts/release-version.sh`, `scripts/check-python-dist.sh`, `scripts/smoke-wheels.sh` or `scripts/publish-npm.sh` (#911). It runs `extract-version`, `verify-tests`, `build-python-wheels`, `build-python-sdist`, `smoke-python-wheel`, `smoke-python-sdist`, `check-python-dist`, `build-nodejs`, `check-node-dist`, `build-cli-binaries` and `release-gate` (#928, #931). `publish-crates`, `publish-python`, `publish-nodejs`, `create-github-release` and `verify-release` SHALL run only on a push of a `v*` tag (`github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')`), so a dispatch on a tag does not publish and a dry run has no job with `id-token: write` or `contents: write`. A newer PR dry run of the same ref SHALL cancel the one in progress (`cancel-in-progress: ${{ github.event_name == 'pull_request' }}`); a tag release or a dispatched run is never cancelled. The dry run is not part of `CI Success`, so its result on a PR MUST be read before merge (#904). `[unverified in real CI]`; `workflow_dispatch` has not been tried. | must |
| FR-053 | THE job `extract-version` SHALL run `scripts/release-version.sh` in every run and fail, before any build or publishing job starts, IF the Cargo workspace version or the version of `nodejs/package.json` differs from `project.version` of `python/pyproject.toml`; on a `v*` tag it SHALL also fail IF `project.version` differs from the tag without `v` (compared as is, the same rule as FR-051) OR is not plain `X.Y.Z`, so a pre-release or post-release tag cannot be released, because maturin respells such versions in wheel names (#904, #913). It SHALL also fail unless `UV_VERSION` of `release.yml` and `version` of the `setup-uv` step of `yaml-test-suite-xfail-bootstrap.yml` each appear exactly once, quoted, and equal the single uv of `.config/mise/mise.lock`, whatever the spelling of a further pin (#941), and unless `release.yml` names exactly one uv image as FR-063 requires (#951). `[unverified in real CI]` | must |
| FR-058 | THE job `Release Scripts` (`release-scripts`) SHALL run `mise run test:release-scripts` (the `--self-test` of `scripts/release-version.sh`, `scripts/check-python-dist.sh`, `scripts/smoke-wheels.sh` and `scripts/publish-npm.sh`; `install: false`) and `scripts/release-version.sh refs/heads/main` on the real tree (FR-053, FR-063) without a `changes` filter; `ci-success` SHALL list it in `needs` and require the result `success` (#913). `[unverified in real CI]` | must |
| FR-059 | THE `.cargo/config.toml` SHALL set `[registry] global-min-publish-age = "7 days"`, so dependency resolution skips crate versions younger than a week, as the Dependabot cooldown does (FR-038); locked versions are kept, and an urgent update overrides it with `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`. THE `publish-crates` job of `release.yml` (each crate depends on one published seconds earlier) SHALL set that variable to `allow`, and no other job or task SHALL. THE `semver` task SHALL take its baseline from the nearest `v*` tag (`--baseline-rev`), not from the registry, so it needs no exception, and the `security` job SHALL check out the full history (`fetch-depth: 0`) (#918). | must |
| FR-060 | THE job `verify-release` SHALL fail unless the released version of each published package answers, with retries: the four crates on crates.io (requested with an identifying `User-Agent`), `fastyaml-rs` on PyPI and `fastyaml-rs` on npm (#909, #929). `[unverified in real CI]`: the steps were run locally against the real registries. | must |
| FR-061 | THE job `smoke-python-sdist` of `release.yml` SHALL install the built sdist with `pip` into a clean virtual environment, without a repository checkout, and parse a document, so platforms without a wheel have an installable sdist before anything is published (#931). `[unverified in real CI]`; the install was run locally on macOS. | must |
| FR-062 | THE `publish-nodejs` job SHALL publish through `scripts/publish-npm.sh DIR` (it checks out the repository for the script), so a repeated run of a tag can finish a release (#930): the directory MUST hold exactly one tarball; a registry answer of 404 for `name/version` publishes it; 200 skips publishing, with a message when `dist.integrity` equals that of the tarball and a `::warning::` with both values otherwise (a rebuilt native binary need not be bit-identical); any other status, or an unreachable registry after retries, fails the job. The script has a `--self-test` (FR-058). `[unverified in real CI]` | must |
| FR-063 | EVERY `astral-sh/setup-uv` step in `release.yml` and `yaml-test-suite-xfail-bootstrap.yml` SHALL pin `version` to the uv of `.config/mise/mise.lock` (0.14.0; `UV_VERSION` in `release.yml`); Dependabot does not bump it, so THE MAINTAINER SHALL change it by hand with the lock; `scripts/release-version.sh` checks `UV_VERSION` and the bootstrap pin (FR-053), but not a `setup-uv` step without any `version`, nor a literal version in a step of `release.yml`. The musl smoke leg runs the uv of its digest-pinned Alpine image instead (#936): `release.yml` SHALL name exactly one uv image, counting every registry and a reference by digest only or with neither tag nor digest, and it SHALL be `ghcr.io/astral-sh/uv:<uv of the lock>-alpine` with a sha256 digest, which `scripts/release-version.sh` checks (#951). The gate cannot tell whether the digest belongs to the tag, and Docker runs what the digest names, so THE MAINTAINER SHALL change tag and digest together (`docker buildx imagetools inspect ghcr.io/astral-sh/uv:<version>-alpine` prints the digest). | must |

## 4. Key entities

| Entity | Description |
|--------|-------------|
| `.config/mise/config.toml` | Default tools (Node.js 24, Python 3.12, pnpm, uv, cargo tools) and all tasks. |
| `.config/mise/config.<env>.toml`, `.config/mise/mise.<env>.lock` | Single-tool overrides selected by `MISE_ENV` (`py312`, `py315`, `py315t`, `py314t`, `node22`, `node26`) with their own locks. |
| `.config/mise/mise.lock` | Per-platform checksums for the default tools. |
| `install_args` | Per-job tool subset passed to the setup action. |

## 5. Edge cases and error handling

- A tool listed in a task but not in the job's `install_args` fails with a missing-tool error (FR-021), not a silent install.
- A `package.json` change without the matching `nodejs/pnpm-lock.yaml` update fails the install (FR-042).
- `mise run test:python` without `YAML_TEST_SUITE_PATH` runs the binding tests but skips the full yaml-test-suite; CI checks out `yaml/yaml-test-suite` at `data-2022-01-17` in `Test Python` and `Python Coverage`, so the CI leg runs more than the default local run.
- On `test-nodejs` default legs `MISE_ENV` is unset, not empty; an empty value set at job level was avoided because its parsing is unverified.
- A version-leg name with a dot writes into `.config/mise/mise.lock` instead of its own file (documented mise behavior; not tested in this repository).

### Assumptions

- Contributors may not have mise; plain `cargo`, `pnpm` and `uv` stay supported.
- GitHub-hosted runners, including Windows, provide `bash` for the assertion steps.
- The aqua and github registries and their release checksums are trusted; the lockfile detects change, not initial compromise.
- `minimum_release_age` (24 h default) applies only when locking `latest` tools; `latest` pins are refreshed by hand (`mise outdated`).

## 6. Success criteria

| ID | Metric | Target |
|----|--------|--------|
| SC-001 | `mise install --locked` succeeds for the default config and for each of `py312`, `py315`, `py315t`, `py314t`, `node22`, `node26` on `linux-x64`, `linux-arm64`, `macos-arm64` and `windows-x64`. Verified in run 41342007315: default config on `linux-x64`, `macos-arm64`, `windows-x64`; `node22` on `linux-x64` (its Python legs have since been replaced, #789, #904); `py312`, `py315`, `py315t`, `py314t` and `node26` are not yet verified in CI. `linux-arm64` is exercised by no job `[unverified in real CI]`. | 100% |
| SC-002 | Each task's command equals the command of the replaced step in the pre-#669 workflow (`git show 7c225ab:.github/workflows/ci.yml`), per FR-011, and every migrated job is green on main | 100% |
| SC-003 | Median wall time of the CI run over the first 10 green runs on main after merge vs the median of the last 10 green runs before PR #669 (both recorded in #668) | <= baseline + 10% |
| SC-004 | `mise run ci` passes on a clean checkout of any commit whose `Lint (rust)`, `Test *` and `Security Audit` jobs pass (coverage, MSRV, `clippy-hack` and the other omissions of section 8 item 5 are outside the gate) | 100% |

SC-003 baseline of 600 s (range 523-1084 s): median of the last 10 fully green push runs of `ci.yml` on `main` before PR #669, read with `gh run list --workflow ci.yml --branch main` (wall time `createdAt` to `updatedAt`, runs 38398852139 to 41334052624). The working file `.local/testing/mise-baseline.md` is a local, untracked artifact; the figures and the post-migration measurements are recorded in issue #668. SC-001 is measured as stated above; SC-002 is verified by inspection. Post-migration result (recorded 2026-11-15, issue #675): median **541 s** over the first 10 green main push runs from merge run 41340199400 to 42726800602 (range 489-871 s), 9.8% below the 600 s baseline and under the 660 s limit, so SC-003 holds. Per-run data:

| Run | Event | Wall time (s) | Note |
|---|---|---|---|
| 41340199400 | push | 871 | merge run, cold cache |
| 41342007315 | push | 526 | |
| 41353278831 | push | 503 | |
| 41358485109 | push | 564 | |
| 41365238335 | push | 489 | |
| 41447851666 | push | 535 | |
| 41454980811 | push | 547 | |
| 42721093533 | push | 507 | |
| 42722724154 | push | 706 | |
| 42726800602 | push | 550 | |

Events are not mixed: push runs only. Only one green `schedule` run exists after the migration (42428637201, 456 s), so no schedule median is computed. Adding the next green push run (43647665119, 600 s) gives 11 runs with a median of 547 s. Longest jobs by median over the 10 runs: Test Python (windows) 418 s, Test Python (macos) 321 s, Test Python (ubuntu, 3.14) 292 s, Python Coverage 290 s, Test Python (ubuntu, 3.10) 268 s, Test Rust (windows) 247 s; the critical path is the Python test legs. Flakiness in the window (13 push runs from 41340199400 to 43647665119 plus one `schedule` run; no reruns, every run has attempt 1): 2 failed push runs, 41446451223 (`Test Rust (windows)`) and 41449473393 (`Code Coverage`), both on the wall-clock test `fast-yaml-linter::ignore_file_limits a_megabyte_of_repeated_names_loads_fast` (panic at `ignore_file_limits.rs:262`), a timing assertion unrelated to mise, tracked in #723; 0 cancelled runs. Run 43655857743 was still in progress at measurement time and is excluded.

## 7. Agent boundaries

### Always (without asking)
- Regenerate all lockfiles for all four platforms after any tool change.
- Add a task for every new check and call it from CI through `mise run`.
- Update `CONTRIBUTING.md` and this spec when tasks or legs change.

### Ask first
- Adding a tool outside the `aqua:` and `github:` backends.
- Putting any value in `[env]`.
- Setting `MISE_SAFE` at job level or enabling `cache: true`.

### Never
- Commit a lockfile generated for fewer platforms than FR-002.
- Replace rustup toolchains with a mise Rust tool without a spec change.
- Rename `CI Success` or drop a job from its `needs` as a side effect of a tooling change.

## 8. Open questions / Known deviations

| # | Pri | Topic | Observed | Question |
|---|-----|-------|----------|----------|
| 1 | P2 | Windows legs | The `windows-x64` lock entries and the tasks run on Windows (`test:rust`, `test:python`, `test:nodejs`, `release:nodejs` with their `build:*` dependencies) passed in main push run 41342007315. Their commands use `cd x && y`, which mise runs through the Windows shell. `lint:python` (`( ... \|\| true) &&`) and `audit:nodejs` (a multi-line `{ ...; }` block) are POSIX-only and run on Linux only; `coverage:*` hard-codes `FY_BIN` without `.exe` for the same reason. | **Resolved:** keep the Windows legs; give a task a per-OS `shell` or `run` only if one fails. See [[cross-feature-open-questions]] X-16. |
| 2 | P2 | `MISE_SAFE` in CI | Install under `MISE_SAFE=1` with `--locked` added by the setup action passed on Linux, macOS and Windows in run 41342007315. CONTRIBUTING.md states the same. | **Resolved:** keep `MISE_SAFE` on install steps. |
| 3 | P3 | `clippy-sarif`, `sarif-fmt` | Installed by `taiki-e/install-action`: no mise registry entry, and `github:` entries of one repository with different tag prefixes collide in the lockfile. | Revisit when the registry or lock format supports them. |
| 4 | P3 | MSRV and Rust toolchains | All Rust toolchains (including the MSRV one, which cargo-hack installs through rustup) stay outside mise; the `msrv` job runs the check through the `msrv` mise task (FR-034). The release build check stays on rustup only. | Pin Rust in mise only if rustup and mise can share one toolchain definition without drift. |
| 5 | P3 | `mise run ci` coverage | The local gate omits coverage, `lint:clippy-hack`, `test:core-no-arena`, `audit:nodejs`, `semver`, `release:nodejs`, MSRV and SARIF. | [NEEDS CLARIFICATION: accept, or add a fuller aggregate task?] **Proposed:** accept; CONTRIBUTING.md lists the omissions. |
| 6 | P2 | Caches | `cache: false` plus removed `setup-node` pnpm-store and `setup-uv` caches make downloads cold on every run; rust-cache keys for the Python legs and the powerset changed. | Accepted: the cold merge run took 871 s, and the 9 warm green push runs after it have a median of 535 s, and the 10-run median is 541 s (SC-003, issue #675); no downloads are cached. |
| 7 | P3 | pnpm lockfile drift | **Resolved** (#791): tasks and workflows install with `--frozen-lockfile`. | None. |
| 8 | P3 | Fork PRs | Behavior of the setup action under fork-PR token restrictions is `[unverified in real CI]`. | [NEEDS CLARIFICATION: check on the first fork PR.] **Proposed:** keep `MISE_SAFE` on installs and `permissions: contents: read`; no change unless it fails. |
| 9 | P1 | Pilot decision | Issue #665 asks for a before/after measurement table (CI time, setup-step count, workflow lines) and an adopt, partial or abandon decision with a follow-up for other repositories. Both are tracked in issue #668 (follow-up of #665). | **Decision (issue #675): adopt partially.** SC-003 holds (median 541 s vs the 600 s baseline, limit 660 s; section 6) and the Windows and macOS legs pass on main. Rust toolchains stay on rustup (item 4). The rollout for other repositories is tracked in #724. |
| 10 | P2 | Platforms beyond Linux x64 | `linux-arm64` is installed by no CI job; the `macos-latest` legs (Test Rust, Test Python, Test NodeJS, NodeJS Build) install on `macos-arm64` and passed in run 41342007315. | [NEEDS CLARIFICATION: keep or drop the `linux-arm64` lock entries?] **Proposed:** keep them for local Linux arm64 development. |
| 11 | P3 | `ci-success` needs `changes` | **Resolved** by issue #670: `changes` is in `needs` and must be `success` (FR-026). | None. |
| 12 | P3 | Assertion steps on Windows | The version assertions use `shell: bash` and mise shims; the Windows assertion steps passed in run 41342007315. | **Resolved.** |
| 13 | P3 | Non-blocking failures | `mypy` is blocking (#788). `semver` still ends with `\|\| true`, so its failure is not a separate warning annotation. | Accept. |
| 14 | P3 | Remaining release hardening | The unused `CODECOV_TOKEN` secret awaits deletion by a maintainer (#855); the installer checks only a same-origin checksum. Locked release builds (#828), Codecov OIDC (#825) and npm publishing through OIDC with no `NPM_TOKEN` reference (#838) are done; the last is first exercised by the next release. | open, #855, #816 |
| 15 | P2 | Release workflow (#904, #910, #919, #928-#932, #935) | The `test-python` legs passed in main push run 51163441941, and a dry run of the previous `release.yml` built and checked the Python distributions (run 51160261306). The restructured workflow (wheel matrix, seven smoke platforms, sdist smoke, `check-node-dist`, `fy` binaries in the dry run, `release-gate`) has not run in CI; the musl smoke leg was not run locally; `publish-*` and `verify-release` run only on a tag. `setup-python` `3.15t` is not used by the matrix. | Read the dry run of the PR before merge. |
| 16 | P3 | Free-threaded version assertion | `uv python find` (FR-027) ignores `UV_PYTHON`; the free-threaded legs pass it because the installed interpreter is the only uv-managed one. | Pass the version to `uv python find` if a leg ever installs two. Since #953 the default, `py312` and `py315` legs set `UV_PYTHON` too (FR-006), so next to a newer uv-managed interpreter `uv python find` can report one that `uv sync` does not use; check with `uv venv` or `uv sync`. |
| 17 | P3 | Dependabot and the publish-age cooldown (#918) | The Dependabot cargo image currently has cargo 1.99 (dependabot-core `cargo/Dockerfile`, read 2026-12-22), which ignores `global-min-publish-age`, so a check right after merge shows nothing. Once the image moves to cargo 1.100, a security update to a version younger than 7 days is expected to fail, contrary to the intent of FR-038. The manual override of FR-059 is the fallback. | [NEEDS CLARIFICATION: re-check when the Dependabot image has cargo 1.100.] |
| 18 | P4 | `node26` lockfile | **Resolved** (#926): locks Node.js 26.15.1. | None. |

### Resolution of the open questions of issue #665

| Question in #665 | Resolution |
|---|---|
| Does mise coexist with `dtolnay/rust-toolchain` for nightly and MSRV? | Not attempted: Rust stays on rustup (item 4). |
| `cargo:` or `aqua:` for cargo tools? | `aqua:` then `github:` (FR-005). |
| Is mise-action plus rust-cache faster or slower? | No regression: median 541 s vs the 600 s baseline (SC-003, issue #675). |
| Do `sources`/`outputs` caches speed up the NAPI and maturin builds? | Not adopted (FR-014): correctness over speed; unmeasured. |
| Do Windows and macOS work with the same config? | Yes: verified in main push run 41342007315 (items 1 and 10). |

### Rollback

mise is additive for contributors. To revert, restore the pre-#669 workflow steps (`setup-*`, `taiki-e/install-action`, inline commands) and delete `.config/mise/`; the `changes` filter entry `.config/mise/**` goes with it. No product code depends on mise.

### Deviations from issue #665

`python = 3.12` and `node = 24` match the issue.

| Issue #665 proposed | Implemented | Reason |
|---|---|---|
| `mise.toml` and `mise.lock` at the repository root | `.config/mise/config.toml`, `.config/mise/mise.lock` and per-leg files | Keeps the root clean; mise reads `.config/mise/` |
| Lock platforms `linux-x64`, `linux-arm64`, `macos-arm64` | `windows-x64` added | Windows legs run in the CI matrix |
| Parallel `mise-ci` job and at least 10 comparison runs before migrating | No `mise-ci` job; the jobs were migrated directly | User decision; measurement moved to issue #668 |
| Provisional task names | Final names in FR-010 (for example `fmt:check:rust`, `lint:clippy`, `coverage:*`, `build:*`) | Tasks map one to one to CI jobs |
| `sources`/`outputs` on heavy tasks | None (FR-014) | A restored `target/` could skip a needed rebuild |
| `minimum_release_age` left at the default | Not configured in any mise file | Versions come from the lockfile; the setting is irrelevant with `--locked` |
| `cargo:` or `aqua:` backend to be decided | `aqua:` then `github:` (FR-005) | Checksums without source builds |
| Mypy and semver as `continue-on-error` steps | `semver` ends with `\|\| true`; mypy is blocking since #788 (item 13) | Mypy passes strictly |

## 9. See also

- [[constitution]] — quality gate (principle 9)
- [[cross-feature-open-questions]] — X-16 (Windows) and X-17 (adoption decision)
- [[010-ci-tooling/plan|Plan]] — job-to-task map and design decisions
- `CONTRIBUTING.md` — contributor workflow
