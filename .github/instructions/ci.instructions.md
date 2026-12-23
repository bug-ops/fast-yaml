---
applyTo:
  - ".github/workflows/**"
  - ".github/*.yml"
---

# CI/CD Instructions

## GitHub Actions
- Pin every action to a full commit SHA with the version in a trailing comment
- Jobs run tools through `mise run <task>` (see CONTRIBUTING.md)
- Set `timeout-minutes` on all jobs
- Use `permissions` block with minimal scope
- Cache Rust builds with `Swatinem/rust-cache@v2`

## Required Checks
- Format: `cargo +nightly fmt --all -- --check`
- Lint: `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- Test: `cargo nextest run --workspace --all-features --exclude fast-yaml --exclude fast-yaml-nodejs`
- Security: `cargo deny check`

## Secrets
- Use OIDC/Trusted Publishing when possible
- Never log secrets, use `***` masking
