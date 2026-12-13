//! Conversion of [`Value`] to the JSON data model, shared by `fy convert` and the linter.

use std::borrow::Cow;

use thiserror::Error;

use crate::value::{Float, Value, quote_key};

/// Why a value has no JSON form.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum JsonError {
    /// An integer too large for the JSON number reader.
    #[error("invalid big integer '{text}'")]
    BigInt {
        /// The integer in decimal.
        text: String,
        /// Why it was refused.
        #[source]
        source: serde_json::Error,
    },

    /// Infinity or NaN.
    #[error(
        "YAML value '{0}' cannot be represented in JSON (JSON does not support infinity/NaN). Consider replacing with a numeric sentinel value."
    )]
    NonFinite(Float),

    /// A mapping key or set member that is not a scalar.
    #[error(
        "Unsupported YAML map key type: only scalar keys (string, number, boolean, null) can be converted to JSON"
    )]
    UnsupportedKey,

    /// Distinct YAML keys, such as `1` and `"1"`, that are one JSON key.
    #[error(
        "distinct YAML keys convert to the same JSON key {} (for example `1` and `\"1\"`, `true` and `\"true\"`, or `1` and `1.0`)",
        quote_key(.0)
    )]
    DuplicateKey(String),
}

/// Coerce a YAML scalar key to its string representation for JSON output.
///
/// JSON only supports string keys. Scalar YAML keys are converted to their canonical string
/// form: null -> "null", bool -> "true"/"false", integers and floats -> their decimal form.
fn yaml_key_to_string(key: &Value) -> Result<String, JsonError> {
    key.key_text()
        .map(Cow::into_owned)
        .ok_or(JsonError::UnsupportedKey)
}

/// Inserts `value` under `key`, failing when distinct YAML keys produced the same JSON key.
fn insert_unique(
    map: &mut serde_json::Map<String, serde_json::Value>,
    key: String,
    value: serde_json::Value,
) -> Result<(), JsonError> {
    if map.contains_key(&key) {
        return Err(JsonError::DuplicateKey(key));
    }
    map.insert(key, value);
    Ok(())
}

/// Converts `value` to the JSON data model; a `!!set` becomes an object of `null` members.
///
/// # Errors
///
/// Returns [`JsonError`] for a non-finite float, a non-scalar key or two keys that are one JSON
/// key.
///
/// # Examples
///
/// ```
/// use fast_yaml_core::{Parser, value_to_json};
///
/// let value = Parser::parse_str("a: [1, true]")?.expect("one document");
/// assert_eq!(value_to_json(&value)?.to_string(), r#"{"a":[1,true]}"#);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn value_to_json(value: &Value) -> Result<serde_json::Value, JsonError> {
    use serde_json::Value as JValue;

    Ok(match value {
        Value::Null => JValue::Null,
        Value::Bool(b) => JValue::Bool(*b),
        Value::Int(i) => JValue::Number((*i).into()),
        Value::BigInt(big) => JValue::Number(
            big.canonical()
                .parse::<serde_json::Number>()
                .map_err(|source| JsonError::BigInt {
                    text: big.canonical().to_string(),
                    source,
                })?,
        ),
        Value::Float(f) => serde_json::Number::from_f64(f.get())
            .map(JValue::Number)
            .ok_or_else(|| JsonError::NonFinite(f.clone()))?,
        Value::String(s) => JValue::String(s.clone()),
        Value::Sequence(arr) => {
            let json_arr: Result<Vec<_>, _> = arr.iter().map(value_to_json).collect();
            JValue::Array(json_arr?)
        }
        Value::Mapping(map) => {
            let mut json_map = serde_json::Map::new();
            for (k, v) in map {
                insert_unique(&mut json_map, yaml_key_to_string(k)?, value_to_json(v)?)?;
            }
            JValue::Object(json_map)
        }
        Value::Set(set) => {
            let mut json_map = serde_json::Map::new();
            for member in set {
                insert_unique(&mut json_map, yaml_key_to_string(member)?, JValue::Null)?;
            }
            JValue::Object(json_map)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BigInt, Parser};

    #[test]
    fn big_int_becomes_json_number() {
        for (text, expected) in [
            ("+99999999999999999999", "99999999999999999999"),
            ("-99999999999999999999", "-99999999999999999999"),
            (
                "000000000000000000000123456789012345678901",
                "123456789012345678901",
            ),
            ("0xFFFFFFFFFFFFFFFFFFFF", "1208925819614629174706175"),
        ] {
            let value = Value::BigInt(BigInt::parse(text).unwrap());
            let json = value_to_json(&value).unwrap();
            assert_eq!(serde_json::to_string(&json).unwrap(), expected);
        }
    }

    #[test]
    fn oversized_hex_text_stays_json_string() {
        let over_cap = format!("0x1{}", "0".repeat(3571));
        let Some(Value::String(text)) = Parser::parse_str(&over_cap).unwrap() else {
            panic!("string expected");
        };
        assert_eq!(
            value_to_json(&Value::String(text)).unwrap(),
            serde_json::Value::String(over_cap)
        );
    }

    #[test]
    fn test_value_to_json_simple() {
        let yaml = "name: test";
        let value = Parser::parse_str(yaml).unwrap().unwrap();
        let json = value_to_json(&value).unwrap();

        assert_eq!(json["name"], "test");
    }

    #[test]
    fn test_value_to_json_null_key() {
        let yaml = "null: value";
        let value = Parser::parse_str(yaml).unwrap().unwrap();
        let json = value_to_json(&value).unwrap();
        assert_eq!(json["null"], "value");
    }

    #[test]
    fn test_value_to_json_bool_key() {
        let yaml = "true: yes_value";
        let value = Parser::parse_str(yaml).unwrap().unwrap();
        let json = value_to_json(&value).unwrap();
        assert_eq!(json["true"], "yes_value");
    }

    #[test]
    fn test_value_to_json_integer_key() {
        let yaml = "42: answer";
        let value = Parser::parse_str(yaml).unwrap().unwrap();
        let json = value_to_json(&value).unwrap();
        assert_eq!(json["42"], "answer");
    }

    fn json_of(yaml: &str) -> Result<serde_json::Value, JsonError> {
        value_to_json(&Parser::parse_str(yaml).unwrap().unwrap())
    }

    #[test]
    fn distinct_yaml_keys_with_the_same_json_key_are_an_error() {
        for yaml in [
            "1: a\n1.0: b\n",
            "1: a\n'1': b\n",
            "true: a\n'true': b\n",
            "null: a\n'null': b\n",
            "0x10: a\n'16': b\n",
            "99999999999999999999: a\n'99999999999999999999': b\n",
        ] {
            let err = json_of(yaml).unwrap_err().to_string();
            assert!(err.contains("same JSON key"), "{yaml:?}: {err}");
        }
    }

    #[test]
    fn spellings_of_one_yaml_key_are_not_a_collision() {
        let json = json_of("+99999999999999999999: a\n99999999999999999999: b\n").unwrap();
        assert_eq!(json.to_string(), r#"{"99999999999999999999":"b"}"#);
        assert!(json_of("1: a\n2: b\n'3': c\n").is_ok());
    }
}
