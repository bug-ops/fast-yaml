---
tags:
  - sdd
  - delta
created: 2026-12-23
status: merged
related:
  - "[[014-schema-validation/spec]]"
---

# Delta: schema-error-order (#959)

## ADDED

### FR-011

| FR-011 | WHEN a schema does not load because several of its references fail THE SYSTEM SHALL report the same one on every run (#959), provided the referenced files total at most 4 MiB (counted as in FR-009): of the `$ref`s whose target cannot be retrieved, that of the URI that sorts first; WHEN the build stopped at a `$ref`, `$id` or `$schema` that is no URI reference, the failure of the one whose file, then text, sorts first, wherever a JSON pointer leads to it among the files read up to the failure. Above 4 MiB the first is not sought, and the reference reported may differ from run to run. Known limit, tracked with the single-fragment crawl of Section 5 (#962): the total counts only the files the second read reached, so where two JSON pointers lead into one file, some runs take a schema over 4 MiB as under it and crawl it again, at 3 to 4 times the CPU and the same peak memory. A `$ref` that only a JSON pointer leads to in another file is reported as the build meets it, not by URI order. A `$schema` that cannot be retrieved is ignored, so it is never the one reported for a `$ref`. To find a retrieval failure every referenced file is read and the registry is crawled again a number of times logarithmic in the references that fail; nothing is compiled. Two files that declare different unknown `$schema`s are outside this requirement (#964). | must |

- Scenario for FR-011.
- Section 5 known limit: a file referred to by several pointers under non-subschema keywords is crawled for one of them only.
