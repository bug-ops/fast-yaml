//! Type conversion between Rust YAML values and JavaScript objects.
//!
//! This module provides bidirectional conversion utilities for translating
//! between `fast_yaml_core::Value` and NAPI-RS JavaScript values.

use fast_yaml_core::value::quote_key;
use fast_yaml_core::{
    BigInt, DumpBudget, DumpDocument, DumpError, Failure, Float, HostShape, HostTracker,
    HostWalker, Step, Value, walk_host,
};
use napi::{Result as NapiResult, bindgen_prelude::*};
use std::collections::HashSet;

/// Sets `key` on `object`; `__proto__` is defined as an own property so it cannot replace the prototype.
fn set_own(env: Env, object: &mut Object, key: &str, value: Unknown) -> NapiResult<()> {
    if key == "__proto__" {
        return object
            .define_properties(&[Property::new().with_name(&env, key)?.with_value(&value)]);
    }
    object.set(key, value)
}

/// Convert a YAML value to a JavaScript value.
///
/// Handles all YAML 1.2.2 Core Schema types including special float values.
///
/// # Type Mapping
///
/// - `Value::Null` → `null`
/// - `Value::Bool` → `boolean`
/// - `Value::Int` → `number`
/// - `Value::BigInt` (beyond `i64`) → decimal `string`
/// - `Value::Float` → `number`
/// - `Value::String` → `string`
/// - `Value::Sequence` → `Array`
/// - `Value::Mapping` → `Object`
///
/// # Errors
///
/// Returns an error if conversion fails or encounters invalid YAML values.
pub fn yaml_to_js<'env>(env: &'env Env, yaml: &Value) -> NapiResult<Unknown<'env>> {
    match yaml {
        Value::Null => Null.into_unknown(env),
        Value::Bool(b) => (*b).into_unknown(env),
        Value::Int(i) => (*i).into_unknown(env),
        Value::BigInt(big) => big.canonical().into_unknown(env),
        Value::Float(f) => f.get().into_unknown(env),
        Value::String(s) => s.as_str().into_unknown(env),

        Value::Sequence(arr) => {
            let arr_len = u32::try_from(arr.len()).map_err(|_| {
                napi::Error::from_reason("array too large for JavaScript (max 2^32 elements)")
            })?;

            // Pre-allocate JavaScript array with known capacity to avoid reallocation.
            // NAPI-RS env.create_array(len) hints to V8 the final array size, enabling
            // efficient memory allocation and reducing overhead for large arrays.
            let mut js_array = env.create_array(arr_len)?;
            for (i, item) in arr.iter().enumerate() {
                let js_value = yaml_to_js(env, item)?;
                let idx = u32::try_from(i)
                    .map_err(|_| napi::Error::from_reason("array index too large"))?;
                js_array.set(idx, js_value)?;
            }
            js_array.into_unknown(env)
        }

        Value::Set(set) => {
            let mut js_obj = Object::new(env)?;
            let mut seen = collision_table(set.iter(), set.len());
            for member in set {
                let key_str = yaml_key_to_string(member)?;
                record_property(seen.as_mut(), &key_str)?;
                set_own(*env, &mut js_obj, &key_str, Null.into_unknown(env)?)?;
            }
            js_obj.into_unknown(env)
        }

        Value::Mapping(map) => {
            let mut js_obj = Object::new(env)?;
            let mut seen = collision_table(map.keys(), map.len());
            for (k, v) in map {
                let key_str = yaml_key_to_string(k)?;
                record_property(seen.as_mut(), &key_str)?;
                let js_value = yaml_to_js(env, v)?;
                set_own(*env, &mut js_obj, &key_str, js_value)?;
            }
            js_obj.into_unknown(env)
        }
    }
}

/// Allocates a table of property names only when a key is not a string.
///
/// The loader already rejects keys that share a property name; this guards values built some
/// other way, and string-only keys cannot collide.
fn collision_table<'a>(
    mut keys: impl Iterator<Item = &'a Value>,
    capacity: usize,
) -> Option<HashSet<String>> {
    keys.any(|key| !matches!(key, Value::String(_)))
        .then(|| HashSet::with_capacity(capacity))
}

/// Records a property name, failing when an earlier distinct YAML key produced it as well.
///
/// With no table every key is a string, so a name can only repeat as the same key, which the
/// mapping has already collapsed.
fn record_property(seen: Option<&mut HashSet<String>>, name: &str) -> NapiResult<()> {
    if let Some(seen) = seen
        && !seen.insert(name.to_owned())
    {
        return Err(napi::Error::from_reason(format!(
            "distinct YAML keys convert to the same JavaScript property {}",
            quote_key(name)
        )));
    }
    Ok(())
}

/// Convert a YAML key to a string for use as JavaScript object property.
///
/// YAML keys can be any type, but JavaScript object keys must be strings.
fn yaml_key_to_string(yaml: &Value) -> NapiResult<String> {
    yaml.key_text()
        .map(std::borrow::Cow::into_owned)
        .ok_or_else(|| {
            napi::Error::from_reason(
                "YAML complex keys (sequences or mappings as keys) are not supported as JavaScript object keys",
            )
        })
}

/// Converts a JavaScript value into a document ready to emit, charging `budget`.
///
/// # Type Mapping
///
/// - `null`, `undefined` → `Value::Null`
/// - `boolean` → `Value::Bool`
/// - `number` (integer) → `Value::Int`
/// - `number` (float) → `Value::Float`
/// - `string` → `Value::String`
/// - `Array` → `Value::Sequence`
/// - `Object` → `Value::Mapping`
/// - `Set` → `Value::Set` (a `!!set`)
/// - `Map` → `Value::Mapping`
///
/// A `Set` or `Map` is recognised by its `Symbol.toStringTag`, so one from another realm works
/// too. An object that claims the tag without being one is an error. A cycle through a value
/// becomes an anchor and an alias.
///
/// # Errors
///
/// Returns an error if the JavaScript value contains non-serializable types (including binary
/// data, `RegExp` and `Error` objects, which would otherwise be emitted lossily), two `Set` members
/// or `Map` keys are the same YAML value, a cycle runs through one, or converting it would
/// exceed `budget`.
pub fn js_to_yaml(
    env: Env,
    js_value: Unknown,
    budget: &mut DumpBudget,
) -> NapiResult<DumpDocument> {
    let mut host = JsHost {
        env,
        keyed: KeyedCollections::new(env),
    };
    walk_host(&mut host, JsItem::Value(js_value), budget)
}

type Walk<T> = std::result::Result<T, Failure<napi::Error>>;

/// A node to convert: a value, or a property name already read as text.
#[derive(Clone)]
enum JsItem<'a> {
    Value(Unknown<'a>),
    Key(String),
}

struct JsHost<'a> {
    env: Env,
    keyed: KeyedCollections<'a>,
}

/// A container object and how its children are read.
struct JsContainer<'a> {
    object: Object<'a>,
    source: Source,
}

#[derive(Clone, Copy)]
enum Source {
    Array,
    Keyed(KeyedKind),
    Object,
}

/// JavaScript run once per cyclic dump: the objects open on the walk's stack, by identity.
const TRACKER_INTRINSICS: &str = r"(() => {
  const depths = new Map();
  const open = [];
  const { get, set } = Map.prototype;
  const drop = Map.prototype.delete;
  return {
    enter: (object) => {
      const depth = get.call(depths, object);
      if (depth !== undefined) return depth;
      set.call(depths, object, open.length);
      open.push(object);
      return -1;
    },
    leave: () => {
      drop.call(depths, open.pop());
    },
  };
})()";

struct JsTracker<'a> {
    enter: Function<'a, FnArgs<(Object<'a>,)>, i32>,
    leave: Function<'a, (), ()>,
}

impl<'a> HostTracker<Object<'a>> for JsTracker<'a> {
    type Error = napi::Error;

    fn enter(&mut self, object: &Object<'a>) -> NapiResult<Option<usize>> {
        let depth = self.enter.call(FnArgs::from((*object,)))?;
        Ok(usize::try_from(depth).ok())
    }

    fn leave(&mut self) -> NapiResult<()> {
        self.leave.call(())
    }
}

impl<'a> HostWalker for JsHost<'a> {
    type Item = JsItem<'a>;
    type Container = JsContainer<'a>;
    type Key = Object<'a>;
    type Error = napi::Error;
    type Tracker = JsTracker<'a>;

    fn classify(
        &mut self,
        item: JsItem<'a>,
        budget: &mut DumpBudget,
    ) -> Walk<Step<JsContainer<'a>>> {
        let value = match item {
            // charged when the property was read
            JsItem::Key(key) => return Ok(Step::Scalar(Value::String(key))),
            JsItem::Value(value) => value,
        };
        let js_type = value.get_type().map_err(Failure::Host)?;
        if js_type != ValueType::Object {
            return Ok(Step::Scalar(scalar(value, js_type, budget)?));
        }
        let object: Object = FromNapiValue::from_unknown(value).map_err(Failure::Host)?;
        let (shape, source) = if object.is_array().map_err(Failure::Host)? {
            (HostShape::Sequence, Source::Array)
        } else {
            match self.keyed.kind(object).map_err(Failure::Host)? {
                Some(kind @ KeyedKind::Set) => (HostShape::Set, Source::Keyed(kind)),
                Some(kind @ KeyedKind::Map) => (HostShape::Mapping, Source::Keyed(kind)),
                None => (HostShape::Mapping, Source::Object),
            }
        };
        Ok(Step::Container(shape, JsContainer { object, source }))
    }

    fn children(
        &mut self,
        container: JsContainer<'a>,
        budget: &mut DumpBudget,
    ) -> Walk<Vec<JsItem<'a>>> {
        let JsContainer { object, source } = container;
        match source {
            Source::Array => {
                let len: u32 = object.get_array_length().map_err(Failure::Host)?;
                budget.charge_nodes(len as usize)?;
                (0..len)
                    .map(|i| object.get_element(i).map(JsItem::Value))
                    .collect::<NapiResult<_>>()
                    .map_err(Failure::Host)
            }
            Source::Keyed(kind) => Ok(self
                .keyed
                .entries(object, kind, budget)?
                .into_iter()
                .map(JsItem::Value)
                .collect()),
            Source::Object => object_members(object, budget),
        }
    }

    fn key(&self, container: &JsContainer<'a>) -> Object<'a> {
        container.object
    }

    fn tracker(&mut self) -> NapiResult<JsTracker<'a>> {
        let intrinsics: Object = self.env.run_script(TRACKER_INTRINSICS)?;
        Ok(JsTracker {
            enter: intrinsics.get_named_property("enter")?,
            leave: intrinsics.get_named_property("leave")?,
        })
    }

    fn dump_error(error: DumpError) -> napi::Error {
        napi::Error::from_reason(error.to_string())
    }
}

/// The enumerable properties of a plain object as `[k, v, k, v, ...]`.
fn object_members<'a>(object: Object<'a>, budget: &mut DumpBudget) -> Walk<Vec<JsItem<'a>>> {
    let names = object.get_property_names().map_err(Failure::Host)?;
    let len = names.get_array_length().map_err(Failure::Host)?;
    // Each member costs a key node and a value node.
    budget.charge_nodes((len as usize).saturating_mul(2))?;
    let mut children = Vec::with_capacity(len as usize * 2);
    for i in 0..len {
        let name: Unknown = names.get_element(i).map_err(Failure::Host)?;
        let name: String = FromNapiValue::from_unknown(name).map_err(Failure::Host)?;
        budget.charge(name.len())?;
        let value: Unknown = object.get_named_property(&name).map_err(Failure::Host)?;
        children.push(JsItem::Key(name));
        children.push(JsItem::Value(value));
    }
    Ok(children)
}

/// Converts anything but an object, charging its text.
fn scalar(value: Unknown, js_type: ValueType, budget: &mut DumpBudget) -> Walk<Value> {
    Ok(match js_type {
        ValueType::Null | ValueType::Undefined => Value::Null,
        ValueType::Boolean => {
            Value::Bool(FromNapiValue::from_unknown(value).map_err(Failure::Host)?)
        }
        ValueType::Number => {
            number_to_scalar(FromNapiValue::from_unknown(value).map_err(Failure::Host)?)
        }
        ValueType::BigInt => {
            let digits = value
                .coerce_to_string()
                .and_then(|text| text.into_utf8()?.into_owned())
                .map_err(Failure::Host)?;
            budget.charge(digits.len())?;
            bigint_to_scalar(&digits).map_err(Failure::Host)?
        }
        ValueType::String => {
            let text: String = FromNapiValue::from_unknown(value).map_err(Failure::Host)?;
            budget.charge(text.len())?;
            Value::String(text)
        }
        _ => {
            return Err(Failure::Host(napi::Error::from_reason(format!(
                "cannot serialize JavaScript value of type {js_type:?} to YAML"
            ))));
        }
    })
}

/// Which keyed built-in a `Symbol.toStringTag` names.
#[derive(Clone, Copy)]
enum KeyedKind {
    Set,
    Map,
}

/// A built-in object with no faithful YAML form.
#[derive(Debug, Clone, Copy)]
enum Unsupported {
    Buffer,
    TypedArray,
    DataView,
    ArrayBuffer,
    SharedArrayBuffer,
    RegExp,
    Error,
}

impl Unsupported {
    const fn name(self) -> &'static str {
        match self {
            Self::Buffer => "Buffer",
            Self::TypedArray => "TypedArray",
            Self::DataView => "DataView",
            Self::ArrayBuffer => "ArrayBuffer",
            Self::SharedArrayBuffer => "SharedArrayBuffer",
            Self::RegExp => "RegExp",
            Self::Error => "Error",
        }
    }

    fn rejection(self) -> napi::Error {
        napi::Error::from_reason(format!(
            "cannot serialize to YAML: a JavaScript {} has no YAML representation",
            self.name()
        ))
    }
}

/// What the JS brand probe found: a keyed collection, an unrepresentable built-in, or neither.
enum Brand {
    Keyed(KeyedKind),
    Unsupported(Unsupported),
    None,
}

impl TryFrom<&str> for Brand {
    type Error = napi::Error;

    fn try_from(name: &str) -> NapiResult<Self> {
        match name {
            "Set" => Ok(Self::Keyed(KeyedKind::Set)),
            "Map" => Ok(Self::Keyed(KeyedKind::Map)),
            "Buffer" => Ok(Self::Unsupported(Unsupported::Buffer)),
            "TypedArray" => Ok(Self::Unsupported(Unsupported::TypedArray)),
            "DataView" => Ok(Self::Unsupported(Unsupported::DataView)),
            "ArrayBuffer" => Ok(Self::Unsupported(Unsupported::ArrayBuffer)),
            "SharedArrayBuffer" => Ok(Self::Unsupported(Unsupported::SharedArrayBuffer)),
            "RegExp" => Ok(Self::Unsupported(Unsupported::RegExp)),
            "None" => Ok(Self::None),
            other => Err(napi::Error::from_reason(format!(
                "internal error: unknown object brand {other:?}"
            ))),
        }
    }
}

impl KeyedKind {
    const fn name(self) -> &'static str {
        match self {
            Self::Set => "Set",
            Self::Map => "Map",
        }
    }

    /// Nodes charged per entry: a member, or a key and a value.
    const fn nodes_per_entry(self) -> usize {
        match self {
            Self::Set => 1,
            Self::Map => 2,
        }
    }
}

/// JavaScript run once per dump to capture the `Set`, `Map` and binary-data intrinsics.
///
/// `size` and `entries` brand-check their receiver through the built-in `size` getter, so an
/// object that only claims the tag throws a `TypeError`, a real `Set` or `Map` from any realm
/// works, and the user's own `size`, `length` and `Symbol.iterator` are never consulted. `entries`
/// takes at most `size` steps of the built-in iterator. `brand` reports which built-in, if any,
/// an object is an instance of (`'Set'`, `'Map'`, an unrepresentable built-in, or `'None'`),
/// whatever its `Symbol.toStringTag` says.
const KEYED_INTRINSICS: &str = r"(() => {
  const apply = Reflect.apply;
  const sizeOf = (proto) => Object.getOwnPropertyDescriptor(proto, 'size').get;
  const sizes = [sizeOf(Set.prototype), sizeOf(Map.prototype)];
  const openers = [Set.prototype.values, Map.prototype.entries];
  const nexts = [new Set().values().next, new Map().entries().next];
  const isView = ArrayBuffer.isView;
  const isBuffer = Buffer.isBuffer;
  const getterOf = (proto, name) => Object.getOwnPropertyDescriptor(proto, name).get;
  const probes = [
    ['ArrayBuffer', getterOf(ArrayBuffer.prototype, 'byteLength')],
    ['SharedArrayBuffer', getterOf(SharedArrayBuffer.prototype, 'byteLength')],
  ];
  const regExpSource = getterOf(RegExp.prototype, 'source');
  const typedArrayName = getterOf(Object.getPrototypeOf(Uint8Array.prototype), Symbol.toStringTag);
  // The probes below throw for every other object, which is slow, so ask first where possible.
  const types = process.getBuiltinModule?.('node:util').types;
  const predicates = types && [types.isAnyArrayBuffer, types.isRegExp, types.isSet, types.isMap];
  const brandOf = (object) => {
    if (isView(object)) {
      if (isBuffer(object)) return 'Buffer';
      return apply(typedArrayName, object, []) === undefined ? 'DataView' : 'TypedArray';
    }
    if (predicates && !predicates.some((is) => is(object))) return 'None';
    for (let i = 0; i < 2; i++) {
      try {
        apply(probes[i][1], object, []);
        return probes[i][0];
      } catch {}
    }
    try {
      apply(regExpSource, object, []);
      return 'RegExp';
    } catch {}
    const names = ['Set', 'Map'];
    for (let i = 0; i < 2; i++) {
      try {
        apply(sizes[i], object, []);
        return names[i];
      } catch {}
    }
    return 'None';
  };
  return {
    objectPrototype: Object.prototype,
    brand: brandOf,
    size: (isMap, object) => apply(sizes[+isMap], object, []),
    entries: (isMap, object, size) => {
      const iterator = apply(openers[+isMap], object, []);
      const out = [];
      for (let i = 0; i < size; i++) {
        const step = apply(nexts[+isMap], iterator, []);
        if (step.done) break;
        if (isMap) out.push(step.value[0], step.value[1]);
        else out.push(step.value);
      }
      return out;
    },
  };
})()";

/// Handles needed to recognise and read a `Set` or `Map`, fetched on the first plain object.
struct KeyedHandles<'a> {
    to_string_tag: Unknown<'a>,
    object_prototype: Unknown<'a>,
    brand: Function<'a, FnArgs<(Object<'a>,)>, String>,
    size: Function<'a, FnArgs<(bool, Object<'a>)>, f64>,
    entries: Function<'a, FnArgs<(bool, Object<'a>, f64)>, Object<'a>>,
}

/// Recognises `Set` and `Map` objects across realms: by built-in brand when the prototype is not
/// the plain `Object.prototype` (a subclass may override `Symbol.toStringTag`), else by the tag.
struct KeyedCollections<'a> {
    env: Env,
    handles: Option<KeyedHandles<'a>>,
}

impl<'a> KeyedCollections<'a> {
    const fn new(env: Env) -> Self {
        Self { env, handles: None }
    }

    fn handles(&mut self) -> NapiResult<&KeyedHandles<'a>> {
        if self.handles.is_none() {
            let global = self.env.get_global()?;
            let symbol: Function<Unknown, Unknown> = global.get_named_property("Symbol")?;
            let intrinsics: Object = self.env.run_script(KEYED_INTRINSICS)?;
            self.handles = Some(KeyedHandles {
                to_string_tag: symbol.get_named_property("toStringTag")?,
                object_prototype: intrinsics.get_named_property("objectPrototype")?,
                brand: intrinsics.get_named_property("brand")?,
                size: intrinsics.get_named_property("size")?,
                entries: intrinsics.get_named_property("entries")?,
            });
        }
        self.handles
            .as_ref()
            .ok_or_else(|| napi::Error::from_reason("internal error: missing Set/Map handles"))
    }

    fn kind(&mut self, object: Object<'a>) -> NapiResult<Option<KeyedKind>> {
        if object.is_error()? {
            return Err(Unsupported::Error.rejection());
        }
        let env = self.env;
        let handles = self.handles()?;
        let prototype = object.get_prototype()?;
        let plain = prototype.get_type()? == ValueType::Null
            || env.strict_equals(prototype, handles.object_prototype)?;
        if !plain {
            let brand = Brand::try_from(handles.brand.call(FnArgs::from((object,)))?.as_str())?;
            match brand {
                Brand::Keyed(kind) => return Ok(Some(kind)),
                Brand::Unsupported(unsupported) => return Err(unsupported.rejection()),
                Brand::None => {}
            }
        }
        self.kind_by_tag(object)
    }

    fn kind_by_tag(&mut self, object: Object<'a>) -> NapiResult<Option<KeyedKind>> {
        let tag: Unknown = object.get_property(self.handles()?.to_string_tag)?;
        if tag.get_type()? != ValueType::String {
            return Ok(None);
        }
        let tag: String = FromNapiValue::from_unknown(tag)?;
        Ok(match tag.as_str() {
            "Set" => Some(KeyedKind::Set),
            "Map" => Some(KeyedKind::Map),
            _ => None,
        })
    }

    /// Reads the members of a `Set`, or the flattened keys and values of a `Map`, charging the
    /// budget from the built-in `size` before anything is copied.
    fn entries(
        &mut self,
        object: Object<'a>,
        kind: KeyedKind,
        budget: &mut DumpBudget,
    ) -> Walk<Vec<Unknown<'a>>> {
        let count = self.declared_size(object, kind).map_err(Failure::Host)?;
        budget.charge_nodes(count.saturating_mul(kind.nodes_per_entry()))?;
        self.read_entries(object, kind, count)
            .map_err(Failure::Host)
    }

    fn declared_size(&mut self, object: Object<'a>, kind: KeyedKind) -> NapiResult<usize> {
        let is_map = matches!(kind, KeyedKind::Map);
        let handles = self.handles()?;
        let size = handles.size.call(FnArgs::from((is_map, object)))?;
        if !(size.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&size)) {
            return Err(napi::Error::from_reason(format!(
                "cannot serialize to YAML: a {} reports an invalid size",
                kind.name()
            )));
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "size is checked integral within 0..=u32::MAX before the cast"
        )]
        let count = size as usize;
        Ok(count)
    }

    fn read_entries(
        &mut self,
        object: Object<'a>,
        kind: KeyedKind,
        count: usize,
    ) -> NapiResult<Vec<Unknown<'a>>> {
        let is_map = matches!(kind, KeyedKind::Map);
        #[expect(
            clippy::cast_precision_loss,
            reason = "count came from an f64 holding an integer within 0..=u32::MAX"
        )]
        let size = count as f64;
        let handles = self.handles()?;
        let list = handles.entries.call(FnArgs::from((is_map, object, size)))?;
        let len = list.get_array_length()?;
        if len as usize > count.saturating_mul(kind.nodes_per_entry()) {
            return Err(napi::Error::from_reason(format!(
                "cannot serialize to YAML: a {} yielded more entries than its size",
                kind.name()
            )));
        }
        (0..len).map(|i| list.get_element(i)).collect()
    }
}

/// Integral numbers within the exact `f64` range become integers; the rest stay floats.
fn number_to_scalar(num: f64) -> Value {
    // Safe integer range for f64 is -(2^53) to 2^53
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_992.0; // 2^53
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the value is range-checked before the cast"
    )]
    if num.fract() == 0.0
        && num.is_finite()
        && num.abs() <= MAX_SAFE_INTEGER
        && !(num == 0.0 && num.is_sign_negative())
    {
        return Value::Int(num as i64);
    }
    // Float value (including inf, -inf, nan, and -0, which must keep its sign)
    Value::Float(Float::new(num))
}

/// Decimal text of a JavaScript `BigInt`: an `Int` when it fits `i64`, a `BigInt` beyond.
fn bigint_to_scalar(digits: &str) -> NapiResult<Value> {
    digits
        .parse()
        .map(Value::Int)
        .or_else(|_| BigInt::parse(digits).map(Value::BigInt).ok_or(()))
        .map_err(|()| napi::Error::from_reason("cannot serialize BigInt to YAML"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;

    #[test]
    fn brand_names_convert_and_unknown_is_an_error() {
        assert!(matches!(
            Brand::try_from("Set"),
            Ok(Brand::Keyed(KeyedKind::Set))
        ));
        assert!(matches!(
            Brand::try_from("Map"),
            Ok(Brand::Keyed(KeyedKind::Map))
        ));
        assert!(matches!(Brand::try_from("None"), Ok(Brand::None)));
        assert!(matches!(
            Brand::try_from("Buffer"),
            Ok(Brand::Unsupported(Unsupported::Buffer))
        ));
        assert!(Brand::try_from("WeakSet").is_err());
    }

    #[test]
    fn negative_zero_stays_a_float() {
        assert_matches!(number_to_scalar(-0.0), Value::Float(f) if f.get().is_sign_negative());
        assert_matches!(number_to_scalar(0.0), Value::Int(0));
    }

    #[test]
    fn bigint_digits_split_at_i64() {
        assert_matches!(
            bigint_to_scalar("-9223372036854775808"),
            Ok(Value::Int(i64::MIN))
        );
        assert_matches!(
            bigint_to_scalar("9223372036854775808"),
            Ok(Value::BigInt(_))
        );
        assert_matches!(
            bigint_to_scalar("-9223372036854775809"),
            Ok(Value::BigInt(_))
        );
    }

    #[test]
    fn test_yaml_key_to_string() {
        assert_eq!(
            yaml_key_to_string(&Value::String("test".to_string())).unwrap(),
            "test"
        );
        assert_eq!(yaml_key_to_string(&Value::Int(42)).unwrap(), "42");
        assert_eq!(yaml_key_to_string(&Value::Bool(true)).unwrap(), "true");
        assert_eq!(yaml_key_to_string(&Value::Null).unwrap(), "null");
    }
}
