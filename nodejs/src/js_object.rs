//! Conversion of loaded YAML scalars into JavaScript values, and the rules for property names.

use fast_yaml_core::Value;
use napi::{Result as NapiResult, bindgen_prelude::*};

/// Sets `key` on `object`; `__proto__` is defined as an own property so it cannot replace the prototype.
pub fn set_own(env: Env, object: &mut Object, key: &str, value: Unknown) -> NapiResult<()> {
    if key == "__proto__" {
        return object
            .define_properties(&[Property::new().with_name(&env, key)?.with_value(&value)]);
    }
    object.set(key, value)
}

/// Converts a YAML scalar to a JavaScript value.
///
/// - `Value::Null` → `null`
/// - `Value::Bool` → `boolean`
/// - `Value::Int` → `number`
/// - `Value::BigInt` (beyond `i64`) → decimal `string`
/// - `Value::Float` → `number`
/// - `Value::String` → `string`
///
/// # Errors
///
/// Returns an error if the value cannot be created, or is a collection, which the loader builds
/// itself.
pub fn scalar_to_js<'env>(env: &'env Env, scalar: &Value) -> NapiResult<Unknown<'env>> {
    match scalar {
        Value::Null => Null.into_unknown(env),
        Value::Bool(b) => (*b).into_unknown(env),
        Value::Int(i) => (*i).into_unknown(env),
        Value::BigInt(big) => big.canonical().into_unknown(env),
        Value::Float(f) => f.get().into_unknown(env),
        Value::String(s) => s.as_str().into_unknown(env),
        Value::Sequence(_) | Value::Mapping(_) | Value::Set(_) => {
            Err(napi::Error::from_reason("a collection is not a scalar"))
        }
    }
}

/// The error of a sequence or mapping used as a key, which a JavaScript object cannot hold.
pub fn complex_key_error() -> napi::Error {
    napi::Error::from_reason(
        "YAML complex keys (sequences or mappings as keys) are not supported as JavaScript object keys",
    )
}
