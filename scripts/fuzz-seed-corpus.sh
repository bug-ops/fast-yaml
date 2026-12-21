#!/usr/bin/env bash
# Seeds fuzz/corpus/<target> from the YAML fixtures in the repository.
# Usage: scripts/fuzz-seed-corpus.sh   (run from the repository root)
set -euo pipefail

for target in parse format lint parse_parallel format_options lint_config; do
    dir="fuzz/corpus/${target}"
    mkdir -p "${dir}"
    find tests/fixtures crates -path '*fixtures*' \( -name '*.yaml' -o -name '*.yml' \) -type f -print0 |
        while IFS= read -r -d '' file; do
            cp "${file}" "${dir}/$(printf '%s' "${file}" | tr '/' '_')"
        done
done

mkdir -p fuzz/corpus/convert_json
printf '%s' '{"a": [1, 2.5, true, null], "b": {"c": "yes"}}' > fuzz/corpus/convert_json/sample.json

# schema_cost: a pattern, a NUL byte, then the text it is matched against
mkdir -p fuzz/corpus/schema_cost
printf '%s\0%s' '^[a-z]*$' 'abcdef' > fuzz/corpus/schema_cost/anchored
printf '%s\0%s' '[ab]*a[ab]{12}c' 'abbabaabbaabab' > fuzz/corpus/schema_cost/large_dfa
printf '%s\0%s' '[[][a-z]{300}x' 'abc' > fuzz/corpus/schema_cost/ecma_class
printf '%s\0%s' '^(?=[a-z])[a-z]{200}$' 'abc' > fuzz/corpus/schema_cost/lookahead
printf '%s\0%s' '\p{L}{4}x' 'abcd' > fuzz/corpus/schema_cost/property_class
printf '%s\0%s0' '^[a-z]{1000}0$' "$(printf 'a%.0s' $(seq 1000))" > fuzz/corpus/schema_cost/long_counted
