---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[014-schema-validation/spec]]"
---

# Delta: p2-p4-issue-batch (#893 #894 #896 #858 #898 #899 #901 #900 #871)

## ADDED

None.

## MODIFIED

### FR-008

- Old: | FR-008 | For a schema of a **discovered** config THE SYSTEM SHALL check each file before listing errors, in this order, and report a refusal as one `schema` error at 1:1 (`schema validation refused: <reason> (discovered config); pass --config or --schema`): (a) more than 50,000,000 applications (the visits of marking walks included, see Budget arithmetic) summed over the documents of the file, refused without validating; (b) more than 2,000,000 applications summed over the documents, or (c) a retained-bytes estimate above 1 GiB for any one document, both refused only if a document does not match (checked without building errors), with `the file does not match the schema, and listing why needs more than N schema applications` or `N bytes of errors`. A stream with no document is not validated. `--schema` and `--config` schemas are never refused (#832, #839). | must |
- New: | FR-008 | For a schema of a **discovered** config THE SYSTEM SHALL check each file before listing errors, in this order, and report a refusal as one `schema` error at 1:1 (`schema validation refused: <reason> (discovered config); pass --config or --schema`): (a) more than 50,000,000 applications (the visits of marking walks and composed `allOf` member names included, see Budget arithmetic) summed over the documents of the file, refused without validating; (b) more than 2,000,000 applications summed over the documents, (c) listing the errors once would take more than 25,000,000 applications or 256 MiB of scanned bytes, where a failing `anyOf` or `oneOf` applies everything below it once more (#893), or (d) a retained-bytes estimate above 1 GiB for any one document, all refused only if a document does not match (checked without building errors), with `the file does not match the schema, and listing why needs more than N schema applications` or `N bytes of errors`. WHEN only the composed names take a file over a file budget, the reason is `the `allOf` branches of the schema list too many member names`. A stream with no document is not validated. `--schema` and `--config` schemas are never refused (#832, #839). | must |

### FR-008a

- Old: | FR-008a | The scan budget of FR-008 SHALL charge, summed over the file and times its weight, what keywords read of a value, rescans by `unevaluated*` included (#872, #873, #879, #878). **Strings and keys**: `pattern`, `patternProperties`, `propertyNames` (weight 1; max(64, NFA states) for a Unicode word-boundary pattern); `format` (`regex` 16; `email`, `uri`, `uri-reference`, `uri-template`, `iri`, `iri-reference`, `json-pointer`, `relative-json-pointer` 4; `date-time`, `duration`, `time` 1; `date`, `hostname`, `ipv4`, `ipv6`, `uuid` 0); `contentEncoding` base-N 1; `contentMediaType: application/json` 64; a string `const` 1; an `enum` of strings (and `null`) 1, a mixed `enum` once per string option; a lone `minLength` or `maxLength` 1 only where `jsonschema` counts code points, a pair of both on every string. `format: regex` additionally charges, per name (`(?<` and `\k`), 16 x its `(` and `\` count plus a sixteenth of its length. **Containers**: `uniqueItems` 2 x (string and key bytes + 16 x nodes); a `const` or `enum` option that is an array or object, bytes + nodes. **Integers beyond 64 bits**, per digit: `multipleOf` 16, `type: integer` 8, each bound and numeric `const`/`enum` option 1. More than 512 MiB refuses the file before validating (`the file needs more than 536870912 bytes scanned by pattern, format and other length-dependent checks`); an invalid file is scanned a second time to list its errors, so it is refused above 256 MiB. | must |
- New: | FR-008a | The scan budget of FR-008 SHALL charge, summed over the file and times its weight, what keywords read of a value, rescans by `unevaluated*` included (#872, #873, #879, #878). **Member names** (#894): each member of a mapping costs, for each time an applied subschema with `properties` looks it up, one unit and one more per 8 names listed there; a name longer than 16 bytes also costs one unit per 32 bytes it may be compared with in full. **Strings and keys**: `pattern`, `patternProperties`, `propertyNames` (weight 1; max(64, NFA states) for a Unicode word-boundary pattern); `format` (`regex` 16; `email`, `uri`, `uri-reference`, `uri-template`, `iri`, `iri-reference`, `json-pointer`, `relative-json-pointer` 4; `date-time`, `duration`, `time` 1; `date`, `hostname`, `ipv4`, `ipv6`, `uuid` 0); `contentEncoding` base-N 1; `contentMediaType: application/json` 64; a string `const` 1; an `enum` of strings (and `null`) 1, a mixed `enum` once per string option; a lone `minLength` or `maxLength` 1 only where `jsonschema` counts code points, a pair of both on every string. `format: regex` additionally charges, per name (`(?<` and `\k`), 16 x its `(` and `\` count plus a sixteenth of its length. **Containers**: `uniqueItems` 2 x (string and key bytes + 16 x nodes); a `const` or `enum` option that is an array or object, bytes + nodes. **Integers beyond 64 bits**, per digit: `multipleOf` 16, `type: integer` 8, each bound and numeric `const`/`enum` option 1. More than 512 MiB refuses the file before validating (`the file needs more than 536870912 bytes scanned by pattern, format and other length-dependent checks`); listing the errors of an invalid file reads the values again, and once more for each failing `anyOf` or `oneOf` above them, so it is refused when listing once would scan more than 256 MiB (#893). | must |

### Budget arithmetic: what is bounded

- Old: What is bounded: the counted subschema applications and marking visits, for `is_valid`, and for `iter_errors` on **valid** documents. It is not a time bound, and nothing is claimed for listing the errors of an invalid document (#893) or for member-name lookups that are not charged (#894). The rules follow jsonschema 0.66.1; re-measure on a bump (`counted_applications_stay_within_the_charge` checks applications only, pinned schemas guard the visits).
- New: What is bounded: the counted subschema applications, marking visits and member-name lookups in `properties`, for `is_valid` and for `iter_errors` on valid documents; listing the errors of a document that does not match is charged with a second model, which applies a subschema once more for each failing `anyOf` or `oneOf` above it (#893). Both file budgets also count composing `allOf` member names, once per file. It is not a time bound. The rules follow jsonschema 0.66.1; re-measure on a bump (`counted_applications_stay_within_the_charge` checks applications only, pinned schemas guard the visits).

### Open item: listing not charged (#893)

- Old: Listing the errors of an invalid document repeats work of failing `anyOf`/`oneOf` that is not charged, so real work grows with combinator depth (#893).
- New: The per-error memory constant (#921) is not re-measured on jsonschema 0.66.1, and the manifest accepts any 0.66.x although the budget models 0.66.1 (#922).

### Open item: member names not charged (#894)

- Old: The contributions path and closed objects look up and compare member names once per part, which is not charged, so an accepted schema can take tens of seconds on a few MB (#894).
- New: The result of validation can vary between runs when two referenced files declare one id (#923).

## REMOVED

None.

## Deviations

None.
