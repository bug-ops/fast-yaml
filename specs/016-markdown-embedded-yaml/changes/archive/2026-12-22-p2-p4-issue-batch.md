---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[016-markdown-embedded-yaml/spec]]"
---

# Delta: p2-p4-issue-batch (#893 #894 #896 #858 #898 #899 #901 #900 #871)

## ADDED

None.

## MODIFIED

### FR-006

- Old: | FR-006 | Lint SHALL treat each block as its own source with `document-start`, `document-end` and `schema` off; a `# yamllint disable-file` reaches only its block; a syntax error becomes a `syntax` diagnostic of that block and the other blocks are still linted. |
- New: | FR-006 | Lint SHALL treat each block as its own source with `document-start`, `document-end` and `schema` off; a `# yamllint disable-file` reaches only its block; a syntax error becomes a `syntax` diagnostic of that block and the other blocks are still linted; the diagnostic of a block over a raisable parser limit names the option that raises it ([[006-cli-contract/spec]] FR-022, #901). |

## REMOVED

None.

## Deviations

None.
