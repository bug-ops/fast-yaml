//! JSON to YAML conversion, the body of `fy convert yaml`.

use std::fmt;

use fast_yaml_core::limits::{DumpBudget, MaxDumpNodes, MaxOutputBytes};
use fast_yaml_core::{BigInt, EmitError, Emitter, Float, LimitKind, Mapping, Value};
use serde::de::{DeserializeSeed, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};
use thiserror::Error;

/// Values and keys one JSON document may hold; lower than the dump default to bound memory.
const MAX_JSON_NODES: MaxDumpNodes = MaxDumpNodes::new(4 * 1024 * 1024);

/// Indentation one document may emit; nesting multiplies it far beyond the input size.
const MAX_JSON_INDENT: MaxOutputBytes = MaxOutputBytes::new(256 * 1024 * 1024);

/// The key under which `serde_json` hands over a number that is not a `u64` or `i64`.
const NUMBER_TOKEN: &str = "$serde_json::private::Number";

/// Why [`json_to_yaml`] could not convert a document.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum JsonToYamlError {
    /// The document holds more values and keys than the cap.
    #[error("JSON input holds more than {max} values and keys")]
    TooManyNodes {
        /// The cap on values and keys.
        max: MaxDumpNodes,
    },

    /// Nesting would make the indentation of the YAML exceed the cap.
    #[error("JSON input is nested too deeply: its YAML indentation would exceed {max} bytes")]
    TooMuchIndentation {
        /// The cap on indentation bytes.
        max: MaxOutputBytes,
    },

    /// The input is not one JSON document, or holds a number that cannot be represented.
    #[error("Failed to parse JSON")]
    Parse(#[source] serde_json::Error),

    /// The document cannot be written as YAML.
    #[error("Failed to emit YAML")]
    Emit(#[source] EmitError),
}

/// Converts one JSON document to YAML, ignoring a leading byte order mark.
///
/// Memory is bounded by two caps, checked while the document is read: 4 Mi (4,194,304) values and
/// keys, and 256 MiB of indentation implied by their nesting.
///
/// # Errors
///
/// Returns a [`JsonToYamlError`] naming which of parsing, the caps or emitting failed.
///
/// # Examples
///
/// ```
/// use fast_yaml_cli::convert::json_to_yaml;
///
/// assert_eq!(json_to_yaml(r#"{"a": 1}"#)?, "a: 1\n");
/// # Ok::<(), fast_yaml_cli::convert::JsonToYamlError>(())
/// ```
pub fn json_to_yaml(input: &str) -> Result<String, JsonToYamlError> {
    let value = parse_json(fast_yaml_core::strip_bom(input), MAX_JSON_NODES)?;
    Emitter::emit_str(&value).map_err(JsonToYamlError::Emit)
}

/// Reads one JSON document straight into a [`Value`] within both caps.
fn parse_json(text: &str, max: MaxDumpNodes) -> Result<Value, JsonToYamlError> {
    let mut budget = DumpBudget::new(MAX_JSON_INDENT, max);
    let mut exhausted = None;
    let mut json = serde_json::Deserializer::from_str(text);
    let seed = ValueSeed {
        nodes: Nodes {
            budget: &mut budget,
            exhausted: &mut exhausted,
        },
        depth: 0,
    };
    let parsed = seed
        .deserialize(&mut json)
        .and_then(|value| json.end().map(|()| value));
    match exhausted {
        Some(LimitKind::DumpNodes(max)) => Err(JsonToYamlError::TooManyNodes { max }),
        Some(_) => Err(JsonToYamlError::TooMuchIndentation {
            max: MAX_JSON_INDENT,
        }),
        None => parsed.map_err(JsonToYamlError::Parse),
    }
}

/// Node count shared by the seeds of one document.
struct Nodes<'a> {
    budget: &'a mut DumpBudget,
    exhausted: &'a mut Option<LimitKind>,
}

impl Nodes<'_> {
    const fn reborrow(&mut self) -> Nodes<'_> {
        Nodes {
            budget: self.budget,
            exhausted: self.exhausted,
        }
    }

    /// Charges one node that is indented `indent` bytes in block style.
    fn charge<E: serde::de::Error>(&mut self, indent: usize) -> Result<(), E> {
        self.budget
            .charge_nodes(1)
            .and_then(|()| self.budget.charge(indent))
            .map_err(|limit| {
                *self.exhausted = Some(limit);
                E::custom(limit)
            })
    }
}

/// Builds one [`Value`] and everything below it.
struct ValueSeed<'a> {
    nodes: Nodes<'a>,
    depth: usize,
}

impl ValueSeed<'_> {
    const fn child(&mut self) -> ValueSeed<'_> {
        ValueSeed {
            nodes: self.nodes.reborrow(),
            depth: self.depth + 1,
        }
    }

    /// Charges the value this seed builds.
    fn charge<E: serde::de::Error>(&mut self) -> Result<(), E> {
        let indent = 2 * self.depth.saturating_sub(1);
        self.nodes.charge(indent)
    }
}

impl<'de> DeserializeSeed<'de> for ValueSeed<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(mut self, deserializer: D) -> Result<Value, D::Error> {
        self.charge()?;
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ValueSeed<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(Value::Int(value))
    }

    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Value, E> {
        if let Ok(int) = i64::try_from(value) {
            return Ok(Value::Int(int));
        }
        BigInt::parse(&value.to_string())
            .map(Value::BigInt)
            .ok_or_else(|| E::custom(format_args!("Unsupported JSON number: {value}")))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(Value::String(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(self.child())? {
            items.push(item);
        }
        Ok(Value::Sequence(items))
    }

    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<Value, A::Error> {
        let mut entries = Mapping::new();
        let mut key = map.next_key::<String>()?;
        if key.as_deref() == Some(NUMBER_TOKEN) {
            match map.next_value_seed(TokenValueSeed(self.child()))? {
                TokenValue::Number(raw) => return number_to_value(&raw).map_err(A::Error::custom),
                TokenValue::User(value) => {
                    self.nodes.charge(0)?;
                    entries.insert(Value::String(NUMBER_TOKEN.to_owned()), value);
                    key = map.next_key()?;
                }
            }
        }
        while let Some(name) = key {
            self.nodes.charge(0)?;
            let value = map.next_value_seed(self.child())?;
            entries.insert(Value::String(name), value);
            key = map.next_key()?;
        }
        Ok(Value::Mapping(entries))
    }
}

/// What follows a first key equal to [`NUMBER_TOKEN`].
enum TokenValue {
    /// The spelling of a number that `serde_json` hands over as such a map.
    Number(String),
    /// The value of a key the document itself holds.
    User(Value),
}

/// Tells the two apart by how the value arrives: only `serde_json`'s number channel passes an
/// owned `String`; text of the input comes borrowed or as `&str`.
struct TokenValueSeed<'a>(ValueSeed<'a>);

impl<'de> DeserializeSeed<'de> for TokenValueSeed<'_> {
    type Value = TokenValue;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<TokenValue, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl TokenValueSeed<'_> {
    /// Charges the value only once it is known to be one of the document.
    fn user<E: serde::de::Error>(mut self, value: Value) -> Result<TokenValue, E> {
        self.0.charge()?;
        Ok(TokenValue::User(value))
    }
}

impl<'de> Visitor<'de> for TokenValueSeed<'_> {
    type Value = TokenValue;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_string<E>(self, value: String) -> Result<TokenValue, E> {
        Ok(TokenValue::Number(value))
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<TokenValue, E> {
        self.user(Value::Null)
    }

    fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<TokenValue, E> {
        self.user(Value::Bool(value))
    }

    fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<TokenValue, E> {
        self.user(Value::Int(value))
    }

    fn visit_u64<E: serde::de::Error>(mut self, value: u64) -> Result<TokenValue, E> {
        self.0.charge()?;
        self.0.visit_u64(value).map(TokenValue::User)
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<TokenValue, E> {
        self.user(Value::String(value.to_owned()))
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, seq: A) -> Result<TokenValue, A::Error> {
        self.0.charge()?;
        self.0.visit_seq(seq).map(TokenValue::User)
    }

    fn visit_map<A: MapAccess<'de>>(mut self, map: A) -> Result<TokenValue, A::Error> {
        self.0.charge()?;
        self.0.visit_map(map).map(TokenValue::User)
    }
}

/// Converts the original spelling of a JSON number, so that `1.0` stays a float.
fn number_to_value(raw: &str) -> Result<Value, String> {
    let number: serde_json::Number = raw.parse().map_err(|_| "Invalid JSON number")?;
    let unsupported = || format!("Unsupported JSON number: {raw}");
    Ok(if raw.contains(['.', 'e', 'E']) {
        number
            .as_f64()
            .ok_or_else(|| format!("Float value out of representable range: {raw}"))?;
        Value::Float(Float::parse(raw).ok_or_else(unsupported)?)
    } else if let Some(int) = number.as_i64() {
        Value::Int(int)
    } else {
        Value::BigInt(BigInt::parse(raw).ok_or_else(unsupported)?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Value, JsonToYamlError> {
        parse_json(text, MAX_JSON_NODES)
    }

    #[test]
    fn json_node_count_covers_values_and_keys() {
        // object, "a", array, 1, -2.5e3, true, "]{\\\"", null
        let text = r#"{"a": [1, -2.5e3, true, "]{\\\"", null]}"#;
        assert!(parse_json(text, MaxDumpNodes::new(8)).is_ok());
        let err = parse_json(text, MaxDumpNodes::new(7)).unwrap_err();
        assert_eq!(
            err.to_string(),
            "JSON input holds more than 7 values and keys"
        );
    }

    #[test]
    fn default_node_cap_rejects_a_long_array_of_empty_objects() {
        let text = format!("[{}{{}}]", "{},".repeat(MAX_JSON_NODES.get()));
        let err = json_to_yaml(&text).unwrap_err();
        assert!(err.to_string().contains("more than 4194304"), "{err}");
    }

    #[test]
    fn deep_nesting_cannot_multiply_the_output() {
        let items = "{},".repeat(2 << 20);
        let text = format!("{}{items}{{}}{}", "[".repeat(100), "]".repeat(100));
        let err = json_to_yaml(&text).unwrap_err();
        assert!(err.to_string().contains("nested too deeply"), "{err}");
    }

    #[test]
    fn trailing_text_and_deep_nesting_are_parse_errors() {
        for text in ["{} {}", "[1,]", &"[".repeat(200)] {
            let err = parse(text).unwrap_err();
            assert_eq!(err.to_string(), "Failed to parse JSON", "{text}");
        }
    }

    #[test]
    fn duplicate_keys_keep_the_first_position_and_the_last_value() {
        assert_eq!(
            json_to_yaml(r#"{"a": 1, "b": 2, "a": 3}"#).unwrap(),
            "a: 3\nb: 2\n"
        );
    }

    fn parse_json_number(raw: &str) -> Value {
        parse(raw).unwrap()
    }

    #[test]
    fn json_integers_beyond_i64_keep_exact_digits() {
        for raw in [
            "9223372036854775808",
            "18446744073709551615",
            "-9223372036854775809",
            "123456789012345678901234567890",
        ] {
            assert_eq!(
                parse_json_number(raw),
                Value::BigInt(BigInt::parse(raw).unwrap())
            );
        }
    }

    #[test]
    fn json_integers_within_i64_stay_integers() {
        assert_eq!(
            parse_json_number("9223372036854775807"),
            Value::Int(i64::MAX)
        );
        assert_eq!(
            parse_json_number("-9223372036854775808"),
            Value::Int(i64::MIN)
        );
    }

    #[test]
    fn json_float_keeps_its_spelling_in_yaml() {
        assert_eq!(
            Emitter::emit_str(&parse_json_number(r#"{"a": 1.0e+5, "b": 2.50, "c": 7}"#)).unwrap(),
            "a: 1.0e+5\nb: 2.50\nc: 7\n"
        );
    }
}
