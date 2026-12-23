// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the keywords that read a value cost, per unit of what the value holds, as jsonschema
//! 0.66.1 implements them: measure again (`tests/schema_scan_cost.rs`) when it is bumped.

use serde_json::{Map, Value as Json};

use super::patterns;

/// Units of scanning what one value holds: with the walks that rescan it from the values around
/// it, which the static bound charges, and with none of them, which is the most one read of it can
/// cost a meter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Charge {
    pub(super) walked: usize,
    pub(super) once: usize,
}

impl Charge {
    /// `units` of `walks` walks and of none.
    pub(super) fn of(walks: usize, units: impl Fn(usize) -> usize) -> Self {
        Self {
            walked: units(walks),
            once: units(0),
        }
    }

    pub(super) const fn plus(self, other: Self) -> Self {
        Self {
            walked: self.walked.saturating_add(other.walked),
            once: self.once.saturating_add(other.once),
        }
    }
}

/// Units of a node of an array that `uniqueItems` hashes or compares, beyond its text.
pub(super) const NODE_UNITS: usize = 16;
/// `uniqueItems` hashes every item, and compares every pair of up to 15.
const UNIQUE_WEIGHT: usize = 2;
/// Parsing the ECMA regular expression of `format: regex`.
const REGEX_WEIGHT: usize = 16;
/// Per pair of a named group or `\k` and a `(` or `\` of a `format: regex` string: the parser
/// compares each name with every open group and every earlier name.
const REGEX_PAIR_WEIGHT: usize = 16;
/// `multipleOf` divides the digits of a long integer.
const MULTIPLE_OF_WEIGHT: usize = 16;
/// `type: integer` reads the digits of a long integer as an integer and as a float.
const INTEGER_WEIGHT: usize = 8;
/// Parsing the JSON of `contentMediaType`, which builds the whole value.
const JSON_WEIGHT: usize = 64;
/// The formats that parse the whole string.
const PARSED_WEIGHT: usize = 4;

/// A `minLength` or `maxLength` that stands alone in its schema. Both in one schema are checked
/// by `LengthRangeValidator`, whose `validate` and `collect_errors` call `string_length`
/// unconditionally (jsonschema 0.66.1, `src/keywords/min_length.rs:110` and `:130`), so a pair
/// counts the code points of every string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum LengthBound {
    Min(u64),
    Max(u64),
}

impl LengthBound {
    /// Whether the code points of a string of `len` bytes are counted: the condition of
    /// `string_length_within` for `serde_json::Value`, jsonschema-value 0.66.1
    /// (`src/serde_json.rs`), which `MinLengthValidator` and `MaxLengthValidator` call. A counted
    /// string is shorter than four bytes per unit of the limit, so charging its length charges
    /// `min(len, 4 * limit)`.
    pub(super) const fn counts(self, len: usize) -> bool {
        let (min, max) = match self {
            Self::Min(min) => (min, u64::MAX),
            Self::Max(max) => (0, max),
        };
        let bytes = len as u64;
        // A code point takes one to four bytes
        let fewest = bytes.div_ceil(4);
        bytes >= min && fewest <= max && !(min <= fewest && bytes <= max)
    }
}

/// The limit of `keyword`. One written as a float is accepted by the validator too.
fn length_limit(schema: &Map<String, Json>, keyword: &str) -> Option<u64> {
    let value = schema.get(keyword)?;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a saturating cast of a bound"
    )]
    let limit = value.as_u64().or_else(|| value.as_f64().map(|f| f as u64));
    limit
}

/// Units read of each unit of a value, by the kind of value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Reads {
    /// Per byte of a string.
    pub string: usize,
    /// Once more per byte of a string whose code points a lone length bound counts.
    pub length: Option<LengthBound>,
    /// Per byte of the strings and keys and [`NODE_UNITS`] per node of an array: `uniqueItems`.
    pub unique: usize,
    /// Per byte of the strings and keys of an array: a `const` or `enum` compared with it.
    pub sequence: usize,
    /// The same of an object.
    pub mapping: usize,
    /// Per digit of an integer too long for 64 bits, which is parsed again at each application.
    pub number: usize,
    /// How many times `format: regex` parses a string, for [`regex_pairs`].
    pub regex: usize,
}

impl Reads {
    /// What the keywords of `schema` other than `patternProperties` read.
    pub(super) fn of(schema: &Map<String, Json>) -> Self {
        let (mut string, mut sequence, mut mapping) = (compared(schema), 0, 0);
        let text = |keyword| schema.get(keyword).and_then(Json::as_str);
        string += text("pattern").map_or(0, patterns::scan_weight);
        string += text("format").map_or(0, format_weight);
        string += match text("contentEncoding") {
            Some("base64" | "base64url" | "base32" | "base32hex" | "base16") => 1,
            _ => 0,
        };
        if text("contentMediaType") == Some("application/json") {
            string += JSON_WEIGHT;
        }
        for option in options(schema) {
            match option {
                Json::Array(_) => sequence += 1,
                Json::Object(_) => mapping += 1,
                _ => {}
            }
        }
        let unique = if schema.get("uniqueItems") == Some(&Json::Bool(true)) {
            UNIQUE_WEIGHT
        } else {
            0
        };
        let lengths = (
            length_limit(schema, "minLength"),
            length_limit(schema, "maxLength"),
        );
        let length = match lengths {
            (Some(_), Some(_)) => {
                string += 1;
                None
            }
            (Some(min), None) => Some(LengthBound::Min(min)),
            (None, max) => max.map(LengthBound::Max),
        };
        Self {
            string,
            length,
            unique,
            sequence,
            mapping,
            number: number_weight(schema),
            regex: usize::from(text("format") == Some("regex")),
        }
    }
}

/// Units the quadratic part of `format: regex` costs for `text`, beyond its bytes.
pub(super) fn regex_pairs(text: &str) -> usize {
    let names = text.matches("(?<").count() + text.matches("\\k").count();
    if names == 0 {
        return 0;
    }
    let others = text
        .bytes()
        .filter(|byte| matches!(byte, b'(' | b'\\'))
        .count();
    // And the bytes of the names compared
    let compared = others
        .saturating_mul(REGEX_PAIR_WEIGHT)
        .saturating_add(text.len() / 16);
    names.saturating_mul(compared)
}

/// The formats and keywords that read a number read its digits: the bounds and `const` and `enum`
/// once, the others as their weights say.
fn number_weight(schema: &Map<String, Json>) -> usize {
    let is_integer = |kind: &Json| kind == "integer";
    let integer = schema.get("type").is_some_and(|kind| {
        is_integer(kind)
            || kind
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(is_integer))
    });
    let bounds = ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"]
        .into_iter()
        .filter(|keyword| schema.get(*keyword).is_some_and(Json::is_number))
        .count();
    let divided = schema.contains_key("multipleOf");
    let options = options(schema).filter(|option| option.is_number()).count();
    usize::from(integer) * INTEGER_WEIGHT
        + usize::from(divided) * MULTIPLE_OF_WEIGHT
        + bounds
        + options
}

/// The values `const` and `enum` compare the instance with.
fn options(schema: &Map<String, Json>) -> impl Iterator<Item = &Json> {
    let listed = schema.get("enum").and_then(Json::as_array);
    schema
        .get("const")
        .into_iter()
        .chain(listed.into_iter().flatten())
}

/// How often one byte of a string is compared by `const` and `enum`.
fn compared(schema: &Map<String, Json>) -> usize {
    let expected = usize::from(schema.get("const").is_some_and(Json::is_string));
    let listed = schema
        .get("enum")
        .and_then(Json::as_array)
        .map_or(0, |listed| {
            let strings = listed.iter().filter(|option| option.is_string()).count();
            // An `enum` of strings (and `null`) is looked up; any other compares each option
            if listed
                .iter()
                .all(|option| option.is_string() || option.is_null())
            {
                strings.min(1)
            } else {
                strings
            }
        });
    expected + listed
}

/// The formats jsonschema checks without its `idna` feature (`builtin_format`), whatever the
/// draft, since a dialect can assert them.
fn format_weight(format: &str) -> usize {
    match format {
        "regex" => REGEX_WEIGHT,
        "email"
        | "iri"
        | "iri-reference"
        | "json-pointer"
        | "relative-json-pointer"
        | "uri"
        | "uri-reference"
        | "uri-template" => PARSED_WEIGHT,
        "date-time" | "duration" | "time" => 1,
        // `date`, `hostname`, `ipv4`, `ipv6` and `uuid` reject a long string at once
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reads(schema: &Json) -> Reads {
        Reads::of(schema.as_object().unwrap())
    }

    #[test]
    fn a_string_is_read_by_every_keyword_that_takes_its_length() {
        let string = |schema| reads(&schema).string;
        assert_eq!(string(serde_json::json!({"type": "string"})), 0);
        assert_eq!(string(serde_json::json!({"format": "date"})), 0);
        assert_eq!(
            string(serde_json::json!({"format": "email"})),
            PARSED_WEIGHT
        );
        assert_eq!(string(serde_json::json!({"format": "regex"})), REGEX_WEIGHT);
        assert_eq!(string(serde_json::json!({"format": "int32"})), 0);
        assert_eq!(string(serde_json::json!({"contentEncoding": "base64"})), 1);
        assert_eq!(
            string(serde_json::json!({"contentMediaType": "application/json"})),
            JSON_WEIGHT
        );
        assert_eq!(string(serde_json::json!({"const": "a"})), 1);
        assert_eq!(string(serde_json::json!({"enum": ["a", "b", null]})), 1);
        assert_eq!(string(serde_json::json!({"enum": ["a", "b", 1]})), 2);
    }

    #[test]
    fn code_points_are_counted_only_where_the_bytes_do_not_decide() {
        let bound = |schema| reads(&schema).length.unwrap();
        let most = bound(serde_json::json!({"maxLength": 100}));
        assert!(!most.counts(100) && most.counts(101) && most.counts(400) && !most.counts(401));
        let least = bound(serde_json::json!({"minLength": 100.0}));
        assert!(!least.counts(99) && least.counts(100) && least.counts(396) && !least.counts(397));
    }

    #[test]
    fn a_pair_of_length_bounds_reads_every_string() {
        let pair = reads(&serde_json::json!({"minLength": 1, "maxLength": 2}));
        assert_eq!((pair.string, pair.length), (1, None));
    }

    #[test]
    fn a_long_integer_is_read_by_every_numeric_keyword() {
        let number = |schema| reads(&schema).number;
        assert_eq!(number(serde_json::json!({"type": "number"})), 0);
        assert_eq!(
            number(serde_json::json!({"type": "integer"})),
            INTEGER_WEIGHT
        );
        assert_eq!(
            number(serde_json::json!({"multipleOf": 3, "minimum": 1, "maximum": 9})),
            MULTIPLE_OF_WEIGHT + 2
        );
        assert_eq!(number(serde_json::json!({"exclusiveMaximum": true})), 0);
        assert_eq!(number(serde_json::json!({"enum": [1, 2, "a"]})), 2);
    }

    #[test]
    fn only_a_regex_with_names_is_quadratic() {
        assert_eq!(regex_pairs(r"^\d{3}\(\d+\)$"), 0);
        assert_eq!(regex_pairs("(?<a>x)(?<b>y)"), 2 * 2 * REGEX_PAIR_WEIGHT);
        assert_eq!(regex_pairs(r"(?<a>x)\k<a>"), 2 * 2 * REGEX_PAIR_WEIGHT);
    }

    #[test]
    fn a_container_is_read_by_unique_items_and_compared_constants() {
        let schema = serde_json::json!({"uniqueItems": true, "enum": [[1], [2], {"a": 1}, "x"]});
        let reads = reads(&schema);
        assert_eq!(
            (reads.unique, reads.sequence, reads.mapping),
            (UNIQUE_WEIGHT, 2, 1)
        );
    }
}
