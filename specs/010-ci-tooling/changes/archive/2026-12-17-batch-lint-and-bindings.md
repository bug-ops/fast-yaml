---
tags:
  - sdd
  - delta
created: 2026-12-17
status: merged
related:
  - "[[010-ci-tooling/spec]]"
---

# Delta: batch-lint-and-bindings (#838)

## ADDED

None.

## MODIFIED

No requirement rows; table entries changed:

- Old: 14 | P3 | Remaining release hardening | `release.yml` still references `NPM_TOKEN` although npm trusted publishing is in use; the unused `CODECOV_TOKEN` secret awaits deletion by a maintainer; the installer checks only a same-origin checksum. Locked release builds (#828) and Codecov OIDC (#825) are done. | open, #838, #816
- New: 14 | P3 | Remaining release hardening | The unused `CODECOV_TOKEN` secret awaits deletion by a maintainer (#855); the installer checks only a same-origin checksum. Locked release builds (#828), Codecov OIDC (#825) and npm publishing through OIDC with no `NPM_TOKEN` reference (#838) are done; the last is first exercised by the next release. | open, #855, #816

## REMOVED

None.

## Deviations

None.
