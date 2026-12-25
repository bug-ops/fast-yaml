---
tags:
  - sdd
  - delta
created: 2026-12-25
status: merged
related:
  - "[[014-schema-validation/spec]]"
---

# Delta: schema-load-stability (#975 #980)

## MODIFIED

- FR-004: a panic of the validator build is a `SchemaError::Compile`, in `fy lint` and `fy lsp` alike (#980).
- FR-009: the recovery bound on the files read again after a failed build is 64 MiB instead of 4 MiB for a `--schema` or `--config` schema, and stays 4 MiB for a discovered one; above it neither the id check nor the second build runs (#975).
- FR-010, FR-011: the second build and the files the resolver is missing count against the recovery bound; 4 MiB now limits only the search for the reference to report.
- Section 5 known limits: pointer schemas fail at random only above the recovery bound; a discovered schema above 4 MiB (not fixed by #975, #985); the cost and peak memory of recovering a failing schema.
