---
tags:
  - sdd
  - delta
created: 2026-12-23
status: merged
related:
  - "[[008-nodejs-api/spec]]"
---

# Delta: p4-issue-batch (#725)

## ADDED

None.

## MODIFIED

### Known deviation: `unsafe_code` scope

- Old: | `unsafe_code` scope (#678) | The `to_static` helper is an `unsafe fn` and, with `resolve`, carries the item-level allowance in `parallel.rs`; `rule_input.rs` keeps a module-level `#![allow(unsafe_code)]` for raw napi access, each block with a SAFETY comment; the `lint:unsafe-allow` CI task compares every occurrence with an exact allowlist | none |
- New: | `unsafe_code` scope (#678, #725) | The `to_static` helper is an `unsafe fn` and, with `resolve`, carries an item-level `#[expect(unsafe_code)]` in `parallel.rs`; `rule_input.rs` keeps a module-level `#![expect(unsafe_code)]` for raw napi access, each block with a SAFETY comment; the `lint:unsafe-allow` CI task compares every occurrence with an exact allowlist | none |

## REMOVED

None.

## Deviations

None.
