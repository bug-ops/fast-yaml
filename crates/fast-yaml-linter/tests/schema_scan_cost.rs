//! The bytes that the model charges for patterns, formats and the other keywords that read a
//! value against the time validation takes (#872, #877, #879, #881).
//!
//! A family whose time per charged byte is far above that of plain `pattern`s on strings is
//! undercounted: the model would let a file through that takes far longer than the budget implies.
#![cfg(feature = "schema")]

use std::cell::Cell;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fast_yaml_linter::{LintConfig, Linter, SchemaFile};
use serde_json::{Value, json};

const FEW: usize = 2;
const MANY: usize = 10;
const DRAFT_07: &str = "http://json-schema.org/draft-07/schema#";
const KEYS: usize = 4_000;
const KEY_LEN: usize = 256;
/// Allowed time per charged byte, as a multiple of the time of a string against a `pattern`.
const SLOWER_THAN_STRINGS: f64 = 5.0;

/// What a loaded machine adds to a time per byte, which hides a rate that small: only a family
/// charged orders of magnitude too little is caught.
const NOISE_NS_PER_BYTE: f64 = 100.0;

/// Measurements of a family before it is taken to be charged too little.
const ATTEMPTS: usize = 3;

/// The families measured so far against the strings.
struct Families<S> {
    /// Measures nanoseconds per byte of a string against a `pattern`.
    strings: S,
    on_strings: f64,
    too_slow: Vec<String>,
}

impl<S: Fn() -> f64> Families<S> {
    fn new(strings: S) -> Self {
        let on_strings = strings();
        Self {
            strings,
            on_strings,
            too_slow: Vec::new(),
        }
    }

    /// Records `family` if it is too slow every time of [`ATTEMPTS`]. A loaded machine can make
    /// one measurement slow, so that family alone is measured again, against new strings.
    fn check(&mut self, family: &str, taken: impl Fn() -> f64) {
        let mut on_strings = self.on_strings;
        for attempt in 1.. {
            let taken = taken();
            if taken <= (on_strings * SLOWER_THAN_STRINGS).max(NOISE_NS_PER_BYTE) {
                return;
            }
            if attempt == ATTEMPTS {
                self.too_slow.push(format!(
                    "{family}: {taken} ns/unit, strings {on_strings} ns/byte"
                ));
                return;
            }
            on_strings = (self.strings)();
        }
    }
}

/// The best of three times `yaml` takes to lint with `schema`.
fn lint_time(dir: &Path, schema: &Value, yaml: &str) -> Duration {
    let path = dir.join("s.json");
    std::fs::write(&path, schema.to_string()).unwrap();
    let text = schema.to_string().chars().take(200).collect::<String>();
    let schema = SchemaFile::new(&path).confined_to(dir).load().unwrap();
    let linter = Linter::with_config(LintConfig::new().with_schema(Arc::new(schema)));
    (0..3)
        .map(|_| {
            let started = Instant::now();
            let found = linter.lint(yaml).unwrap();
            let elapsed = started.elapsed();
            if let Some(error) = found.iter().find(|d| d.code.as_str() == "schema") {
                let message = error.message.chars().take(300).collect::<String>();
                panic!("{text}: {message}");
            }
            elapsed
        })
        .min()
        .unwrap()
}

/// Nanoseconds per byte that one more pattern is charged: the same document, so that parsing and
/// the other rules cancel out.
fn rate(
    dir: &Path,
    schema: impl Fn(usize) -> Value,
    yaml: &str,
    charged_per_pattern: usize,
) -> f64 {
    let few = lint_time(dir, &schema(FEW), yaml);
    let many = lint_time(dir, &schema(MANY), yaml);
    many.saturating_sub(few).as_secs_f64() * 1e9
        / f64::from(u32::try_from((MANY - FEW) * charged_per_pattern).unwrap())
}

fn all_of(pattern: &str, count: usize) -> Value {
    json!({"allOf": vec![json!({"pattern": pattern}); count]})
}

fn keyed_document() -> String {
    let mut yaml = String::new();
    for i in 0..KEYS {
        writeln!(yaml, "x{i:0>width$}: 1", width = KEY_LEN - 1).unwrap();
    }
    yaml
}

/// A keyword that reads a string, a string it accepts, and the units it is charged per byte.
fn keywords(text: usize) -> Vec<(Value, String, usize)> {
    let fill = |prefix: &str, unit: &str, suffix: &str| {
        let count = text.saturating_sub(prefix.len() + suffix.len()) / unit.len();
        format!("{prefix}{}{suffix}", unit.repeat(count))
    };
    let format = |name: &str| json!({"format": name});
    // An address this long is refused, after the whole of it was parsed
    let refused = |name: &str| json!({"not": {"format": name}});
    // `[  `, then `{"a":{}},` repeated, then `1 ]`, each a multiple of three bytes
    let base64_of_objects = fill("WyAg", "eyJhIjp7fX0s", "MSBd");
    vec![
        (
            format("date-time"),
            fill("2020-01-01T00:00:00.", "1", "Z"),
            1,
        ),
        (refused("email"), fill("a@", "a.", "a"), 4),
        (format("uri"), fill("http://[::1]/", "%41", ""), 4),
        (format("uri-reference"), fill("", "a", ""), 4),
        (format("iri"), fill("http:", "é", ""), 4),
        (format("json-pointer"), fill("", "/a", ""), 4),
        (format("uri-template"), fill("{", "a,", "a}"), 4),
        (
            json!({"contentEncoding": "base64"}),
            fill("", "AAAAAAAA", ""),
            1,
        ),
        (
            json!({"contentMediaType": "application/json"}),
            fill("[", "{\"a\":{\"a\":{}}},", "1]"),
            64,
        ),
        (
            json!({"contentMediaType": "application/json", "contentEncoding": "base64"}),
            base64_of_objects,
            65,
        ),
        // Counted: the bytes do not decide whether there are enough code points
        (json!({"minLength": text / 2}), fill("", "a", ""), 1),
        (json!({"const": fill("", "a", "")}), fill("", "a", ""), 1),
    ]
}

/// The time of what one more `keyword` reads of two strings, per unit it is charged, in a schema
/// of the dialect `meta`.
fn keyword_rate(dir: &Path, meta: &str, keyword: &Value, text: &str, weight: usize) -> f64 {
    let yaml = format!("- '{text}'\n- '{text}'\n");
    rate(
        dir,
        |count| json!({"$schema": meta, "items": {"allOf": vec![keyword.clone(); count]}}),
        &yaml,
        2 * text.len() * weight,
    )
}

/// A meta-schema that makes `format` an assertion, as the drafts that have `uuid` do only when a
/// dialect asks: the URI of the file written to `dir`.
fn asserting_meta_schema(dir: &Path) -> String {
    let path = dir.join("meta.json");
    let vocabulary = |name: &str| format!("https://json-schema.org/draft/2020-12/vocab/{name}");
    let meta = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$vocabulary": {
            vocabulary("core"): true,
            vocabulary("applicator"): true,
            vocabulary("format-assertion"): true
        }
    });
    std::fs::write(&path, meta.to_string()).unwrap();
    let path = path.canonicalize().unwrap();
    // Windows canonical paths are verbatim and use backslashes
    let path = path.to_string_lossy();
    let path = path.trim_start_matches(r"\\?\").replace('\\', "/");
    format!("file:///{}", path.trim_start_matches('/'))
}

/// A format that is charged nothing, since it refuses a long string at once: its time per byte of
/// a 1 MiB string of `unit`.
fn uncharged_format_rate(dir: &Path, name: &str, unit: &str) -> f64 {
    let meta = asserting_meta_schema(dir);
    let schema = dir.join("s.json");
    let asserted = json!({"$schema": meta, "items": {"format": name}});
    std::fs::write(&schema, asserted.to_string()).unwrap();
    let loaded = SchemaFile::new(&schema).confined_to(dir).load().unwrap();
    let linter = Linter::with_config(LintConfig::new().with_schema(Arc::new(loaded)));
    let found = linter.lint("- '!'\n").unwrap();
    assert!(
        found.iter().any(|d| d.code.as_str() == "schema"),
        "{name} is not checked"
    );
    let text = unit.repeat(1 << 19);
    let refused = json!({"not": {"format": name}});
    keyword_rate(dir, &meta, &refused, &text, 1)
}

/// `format: regex` remembers the last strings it parsed, so each is parsed once however often it
/// is checked: the parse of one, per unit it is charged.
fn regex_rate(dir: &Path, text: usize) -> f64 {
    let pattern = "\\p{L}".repeat(text / 5);
    let yaml = format!("- '{pattern}'\n");
    let few = lint_time(dir, &json!({"$schema": DRAFT_07, "items": {}}), &yaml);
    let parsed = json!({"$schema": DRAFT_07, "items": {"format": "regex"}});
    let many = lint_time(dir, &parsed, &yaml);
    many.saturating_sub(few).as_secs_f64() * 1e9
        / f64::from(u32::try_from(pattern.len() * 16).unwrap())
}

/// `uniqueItems` over objects that differ only in their last member, charged two units per byte
/// of their strings and keys and per 16th of each node.
fn unique_rate(dir: &Path) -> f64 {
    let item = |i: usize| {
        let members: Vec<String> = (0..500).map(|k| format!("k{k}: 0")).collect();
        format!("- {{{}, z: {i}}}\n", members.join(", "))
    };
    let yaml: String = (0..15).map(item).collect();
    let bytes: usize = 15 * ((0..500).map(|k| format!("k{k}").len()).sum::<usize>() + 1);
    let nodes = 1 + 15 * 502;
    rate(
        dir,
        |count| json!({"allOf": vec![json!({"uniqueItems": true}); count]}),
        &yaml,
        2 * (bytes + 16 * nodes),
    )
}

/// `const` against the array it expects, 1 MiB of strings, referenced so that the schema holds it
/// once: a unit per byte and per node.
fn container_const_rate(dir: &Path, text: usize) -> f64 {
    let items = vec!["a".repeat(text / 16); 16];
    let yaml = format!("- {}\n", items.join("\n- "));
    let expected = json!(items);
    rate(
        dir,
        |count| {
            json!({
                "$schema": DRAFT_07,
                "allOf": vec![json!({"$ref": "#/definitions/c"}); count],
                "definitions": {"c": {"const": expected}}
            })
        },
        &yaml,
        (text / 16) * 16 + 17,
    )
}

/// A mixed `enum` with 16 string options as long as the value, which share all but their last
/// bytes with it, so that each is read whole: a unit per byte and string option.
fn mixed_enum_rate(dir: &Path, text: usize) -> f64 {
    let value = "a".repeat(text);
    let mut options: Vec<Value> = (10..25)
        .map(|i| json!(format!("{}{i}", &value[2..])))
        .collect();
    options.push(json!(1));
    options.push(json!(value));
    let values = 8;
    rate(
        dir,
        |count| {
            json!({
                "$schema": DRAFT_07,
                "items": {"allOf": vec![json!({"$ref": "#/definitions/e"}); count]},
                "definitions": {"e": {"enum": options}}
            })
        },
        &format!("- {value}\n").repeat(values),
        values * 16 * text,
    )
}

/// The names a `format: regex` string declares and refers to are compared with each other: the
/// parse of one, per unit of the quadratic charge.
fn regex_name_rate(dir: &Path, pattern: &str) -> f64 {
    let yaml = format!("- '{pattern}'\n");
    let few = lint_time(dir, &json!({"$schema": DRAFT_07, "items": {}}), &yaml);
    let parsed = json!({"$schema": DRAFT_07, "items": {"format": "regex"}});
    let many = lint_time(dir, &parsed, &yaml);
    let names = pattern.matches("(?<").count() + pattern.matches("\\k").count();
    let others = pattern.matches(['(', '\\']).count();
    let charged = names * (16 * others + pattern.len() / 16);
    many.saturating_sub(few).as_secs_f64() * 1e9 / f64::from(u32::try_from(charged).unwrap())
}

/// Named groups in a row, nested and referred to, with long names, and referred to after many
/// other constructs.
fn regex_name_patterns() -> [String; 4] {
    let (mut flat, mut nested, mut references) = (String::new(), String::new(), String::new());
    for i in 0..3000 {
        write!(flat, "(?<a{i}>x)").unwrap();
        if i < 1500 {
            write!(nested, "(?<a{i}>").unwrap();
            write!(references, "\\k<a{i}>").unwrap();
        }
    }
    let nested = format!("{nested}{}{references}", ")".repeat(1500));
    let prefix = "p".repeat(2000);
    let mut long = String::new();
    for i in 0..600 {
        write!(long, "(?<{prefix}{i}>x)").unwrap();
    }
    let referred = format!("{}(?<a>x){}", "(?=)".repeat(3000), "\\k<a>".repeat(3000));
    [flat, nested, long, referred]
}

/// The time of what one more `keyword` reads of two integers of `digits`, per unit.
fn number_rate(dir: &Path, keyword: &Value, digits: usize, weight: usize) -> f64 {
    let integer = "3".repeat(digits);
    rate(
        dir,
        |count| json!({"$schema": DRAFT_07, "items": {"allOf": vec![keyword.clone(); count]}}),
        &format!("- {integer}\n- {integer}\n"),
        2 * digits * weight,
    )
}

/// `uniqueItems` over long integers that differ in their last digit.
fn unique_number_rate(dir: &Path) -> f64 {
    let (count, digits) = (15, 4000);
    let mut yaml = String::new();
    for i in 0..count {
        writeln!(yaml, "- {}{i:02}", "7".repeat(digits - 2)).unwrap();
    }
    rate(
        dir,
        |count| json!({"allOf": vec![json!({"uniqueItems": true}); count]}),
        &yaml,
        2 * (count * digits + 16 * (count + 1)),
    )
}

/// The families added after the string patterns: a word boundary with a large NFA, every keyword
/// that reads a string, `uniqueItems`, and `const` and `enum` of long values.
fn measure_keywords(dir: &Path, text: usize, families: &mut Families<impl Fn() -> f64>) {
    // A large NFA is charged one unit per state, for a search that keeps few of them active
    let letters = "é".repeat(text / 16);
    let states = 300;
    families.check("large word boundary", || {
        rate(
            dir,
            |count| {
                let patterns: Vec<Value> = (0..count)
                    .map(|i| json!({"pattern": format!(r"^[\p{{L}}]+\b|Q{i}")}))
                    .collect();
                json!({"items": {"allOf": patterns}})
            },
            &format!("- {letters}\n- {letters}\n"),
            2 * letters.len() * states,
        )
    });
    for (keyword, value, weight) in keywords(text) {
        let name = keyword.to_string().chars().take(80).collect::<String>();
        families.check(&name, || {
            keyword_rate(dir, DRAFT_07, &keyword, &value, weight)
        });
    }
    // A pair of length bounds counts every string, whatever the bounds are
    let long = "a".repeat(1 << 20);
    let pair = json!({"minLength": 1, "maxLength": long.len()});
    families.check("minLength with maxLength", || {
        keyword_rate(dir, DRAFT_07, &pair, &long, 1)
    });
    for (name, unit) in [
        ("date", "1-"),
        ("hostname", "a."),
        ("ipv4", "1."),
        ("ipv6", "1:"),
        ("uuid", "a-"),
    ] {
        families.check(name, || uncharged_format_rate(dir, name, unit));
    }
    families.check("format regex", || regex_rate(dir, text));
    families.check("uniqueItems", || unique_rate(dir));
    families.check("uniqueItems of integers", || unique_number_rate(dir));
    for pattern in regex_name_patterns() {
        families.check("format regex names", || regex_name_rate(dir, &pattern));
    }
    for (keyword, weight) in [
        (json!({"multipleOf": 3}), 16),
        (json!({"type": "integer"}), 8),
        (json!({"minimum": 1}), 1),
        (json!({"not": {"const": 1}}), 1),
    ] {
        let name = keyword.to_string();
        families.check(&name, || number_rate(dir, &keyword, 100_000, weight));
    }
    families.check("multipleOf of 1 MiB digits", || {
        number_rate(dir, &json!({"multipleOf": 3}), 1 << 20, 16)
    });
    families.check("container const", || container_const_rate(dir, 1 << 20));
    families.check("mixed enum", || mixed_enum_rate(dir, 1 << 17));
}

/// Member names looked up among `properties` names that agree in length and both ends, so that
/// each comparison reads a name whole: per unit charged for a lookup.
fn name_lookup_rate(dir: &Path) -> f64 {
    const NAMES: usize = 2000;
    const MEMBERS: usize = 4000;
    const LEN: usize = 64;
    let name = |i: usize| format!("{}{i:08}{}", "n".repeat(8), "n".repeat(LEN - 16));
    let properties: serde_json::Map<String, Value> =
        (0..NAMES).map(|i| (name(i), json!({}))).collect();
    let mut yaml = String::new();
    for i in NAMES..NAMES + MEMBERS {
        writeln!(yaml, "{}: 1", name(i)).unwrap();
    }
    // One unit and one for every 8 names, and the bytes past the first 16 of each name by 32
    let per_lookup = 1 + NAMES / 8 + NAMES * (LEN - 16) / 32;
    rate(
        dir,
        |count| {
            let part = |i: usize| json!({"title": i.to_string(), "properties": properties});
            json!({"allOf": (0..count).map(part).collect::<Vec<_>>()})
        },
        &yaml,
        MEMBERS * per_lookup,
    )
}

#[test]
fn every_scan_costs_about_what_it_is_charged() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let text = 1 << 20;
    let strings = format!("- {}\n- {}\n", "a".repeat(text), "b".repeat(text));
    let mut families = Families::new(|| {
        rate(
            dir,
            |count| json!({"items": all_of("^[a-z]*$", count)}),
            &strings,
            2 * text,
        )
    });

    let keyed = keyed_document();
    let keys = KEYS * KEY_LEN;
    // A key is also tested again by `additionalProperties`, to see whether a pattern covered it
    families.check("patternProperties", || {
        rate(
            dir,
            |count| {
                let patterns: serde_json::Map<String, Value> = (0..count)
                    .map(|i| (format!("^y{i}[a-z]*$"), json!({})))
                    .collect();
                json!({"patternProperties": patterns, "additionalProperties": {}})
            },
            &keyed,
            2 * keys,
        )
    });
    families.check("propertyNames", || {
        rate(
            dir,
            |count| json!({"propertyNames": all_of("^x[0-9]*$", count)}),
            &keyed,
            keys,
        )
    });
    // Letters that make a search try both branches of a pattern with a large DFA, the largest the
    // loader accepts
    let letters: String = (0..text)
        .map(|i| if (i * 7 + i / 5) % 3 == 0 { 'a' } else { 'b' })
        .collect();
    // The only match is at the end, so that the whole text is searched
    let branching = format!("- {letters}abbbbbbbbbc\n- {letters}abbbbbbbbbc\n");
    families.check("large DFA", || {
        rate(
            dir,
            |count| {
                let patterns: Vec<Value> = (0..count)
                    .map(|i| json!({"pattern": format!("[ab]*a[ab]{{9}}(?:c|q{i})")}))
                    .collect();
                json!({"items": {"allOf": patterns}})
            },
            &branching,
            2 * text,
        )
    });
    // A Unicode word boundary makes the DFA quit on a byte outside ASCII, and the search then runs
    // on the NFA: charged 64 times a byte (`NFA_SEARCH_WEIGHT`). The only match is at the end.
    let short = text / 16;
    let spaced = "a b ".repeat(short / 4);
    let boundary = format!("- \u{e9}{spaced}a 0\n- \u{e9}{spaced}a 0\n");
    families.check("word boundary", || {
        rate(
            dir,
            |count| {
                let patterns: Vec<Value> = (0..count)
                    .map(|i| json!({"pattern": format!(r"\b(?:a |b ){{1,8}}0|Q{i}")}))
                    .collect();
                json!({"items": {"allOf": patterns}})
            },
            &boundary,
            2 * short * 64,
        )
    });
    measure_keywords(dir, text / 16, &mut families);
    families.check("member name lookups", || name_lookup_rate(dir));
    assert!(families.too_slow.is_empty(), "{:#?}", families.too_slow);
}

#[test]
fn only_the_family_that_was_too_slow_is_measured_again() {
    let measured = [0; 3].map(Cell::new);
    // Slow for the first `slow` measurements of `family`
    let taken = |family: usize, slow: usize| {
        let count = &measured[family];
        count.set(count.get() + 1);
        if count.get() <= slow { f64::MAX } else { 0.0 }
    };
    let strings = Cell::new(0);
    let mut families = Families::new(|| {
        strings.set(strings.get() + 1);
        1.0
    });
    families.check("fast", || taken(0, 0));
    families.check("slow once", || taken(1, 1));
    families.check("slow", || taken(2, usize::MAX));

    assert_eq!(measured.map(Cell::into_inner), [1, 2, ATTEMPTS]);
    // Once, then before each further measurement
    assert_eq!(strings.get(), 1 + 1 + (ATTEMPTS - 1));
    assert_eq!(families.too_slow.len(), 1);
    assert!(families.too_slow[0].starts_with("slow: "));
}
