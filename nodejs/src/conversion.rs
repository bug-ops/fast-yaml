//! Type conversion between Rust YAML values and JavaScript objects.
//!
//! This module provides bidirectional conversion utilities for translating
//! between `fast_yaml_core::Value` and NAPI-RS JavaScript values.

use fast_yaml_core::{
    BigInt, DumpBudget, DumpDocument, DumpError, Failure, Float, HostShape, HostTracker,
    HostWalker, Step, Value, walk_host,
};
use napi::{Result as NapiResult, bindgen_prelude::*};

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
/// - `Object` → `Value::Mapping` of its own enumerable string keys, in `Object.keys` order
/// - `Set` → `Value::Set` (a `!!set`)
/// - `Map` → `Value::Mapping`
/// - `Date` → `Value::String` holding its ISO 8601 form
/// - iterable (generator, `map.values()`, an object with `Symbol.iterator`) → `Value::Sequence`
/// - boxed `String`, `Number`, `Boolean`, `BigInt` → the primitive value
///
/// A `Set` or `Map` is recognised by its `Symbol.toStringTag`, so one from another realm works
/// too. An object that claims the tag without being one is an error. A cycle through a value
/// becomes an anchor and an alias.
///
/// An object is plain when its prototype is `null` or the `Object.prototype` of any realm. An
/// object that is not plain and has no own enumerable string key is an error, because an empty
/// mapping would silently drop its state.
///
/// # Errors
///
/// Returns an error if the JavaScript value contains non-serializable types (including binary
/// data, `RegExp`, `Error`, `WeakMap`, `WeakSet`, `WeakRef`, `Promise`, boxed `Symbol`, async
/// iterables and invalid `Date`s, which would otherwise be emitted lossily), a string or key with a
/// lone surrogate (named by its UTF-16 position), an instance without own enumerable properties, an
/// object that claims to be a `Set` or `Map` without being one, two `Set` members or `Map` keys are
/// the same YAML value, a cycle runs through one, or converting it would exceed `budget`.
pub fn js_to_yaml(
    env: Env,
    js_value: Unknown,
    budget: &mut DumpBudget,
) -> NapiResult<DumpDocument> {
    JsDumper::new(env).convert(js_value, budget)
}

/// Converts the documents of one stream, so an iterator shared by two of them is refused too.
pub struct JsDumper<'a>(JsHost<'a>);

impl<'a> JsDumper<'a> {
    /// A converter that has read no iterator yet.
    pub const fn new(env: Env) -> Self {
        Self(JsHost {
            env,
            keyed: KeyedCollections::new(env),
        })
    }

    /// Converts one document, like [`js_to_yaml`].
    ///
    /// # Errors
    ///
    /// Like [`js_to_yaml`].
    pub fn convert(
        &mut self,
        js_value: Unknown<'a>,
        budget: &mut DumpBudget,
    ) -> NapiResult<DumpDocument> {
        walk_host(&mut self.0, JsItem::Value(js_value), budget)
    }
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
    source: Source<'a>,
}

/// An object's `Symbol.iterator` method.
type IteratorMethod<'a> = Function<'a, (), Unknown<'a>>;

#[derive(Clone, Copy)]
enum Source<'a> {
    Array,
    Keyed(KeyedKind),
    Iterable(IteratorMethod<'a>),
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

impl<'a> JsHost<'a> {
    /// The own enumerable string properties of an object as `[k, v, k, v, ...]`, in
    /// `Object.keys` order.
    fn object_members(
        &mut self,
        object: Object<'a>,
        budget: &mut DumpBudget,
    ) -> Walk<Vec<JsItem<'a>>> {
        let names = self.keyed.own_keys(object).map_err(Failure::Host)?;
        let len = names.get_array_length().map_err(Failure::Host)?;
        // Asked for every empty object: Node-API reports a `Proxy`'s prototype as `null`.
        if len == 0 {
            self.keyed.require_plain(object).map_err(Failure::Host)?;
        }
        // Each member costs a key node and a value node.
        budget.charge_nodes((len as usize).saturating_mul(2))?;
        let mut children = Vec::with_capacity(len as usize * 2);
        for i in 0..len {
            let key: Unknown = names.get_element(i).map_err(Failure::Host)?;
            let name = read_text(key).map_err(Failure::Host)?;
            budget.charge(name.len())?;
            // By `key`, not `name`: a C string ends at NUL.
            let value: Unknown = object.get_property(key).map_err(Failure::Host)?;
            children.push(JsItem::Key(name));
            children.push(JsItem::Value(value));
        }
        Ok(children)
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
                ObjectKind::Keyed(kind @ KeyedKind::Set) => (HostShape::Set, Source::Keyed(kind)),
                ObjectKind::Keyed(kind @ KeyedKind::Map) => {
                    (HostShape::Mapping, Source::Keyed(kind))
                }
                ObjectKind::Iterable(method) => (HostShape::Sequence, Source::Iterable(method)),
                ObjectKind::Boxed => {
                    let primitive = self.keyed.unbox(object).map_err(Failure::Host)?;
                    let js_type = primitive.get_type().map_err(Failure::Host)?;
                    return Ok(Step::Scalar(scalar(primitive, js_type, budget)?));
                }
                ObjectKind::Date => {
                    let text = self.keyed.iso_string(object).map_err(Failure::Host)?;
                    budget.charge(text.len())?;
                    return Ok(Step::Scalar(Value::String(text)));
                }
                ObjectKind::Plain => (HostShape::Mapping, Source::Object),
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
            Source::Iterable(method) => Ok(self
                .keyed
                .drain(object, method, budget)?
                .into_iter()
                .map(JsItem::Value)
                .collect()),
            Source::Object => self.object_members(object, budget),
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
            let text = read_text(value).map_err(Failure::Host)?;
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

/// Reads a JavaScript string, refusing a lone surrogate: it has no UTF-8 form, and Node-API would
/// silently replace it with U+FFFD.
fn read_text(value: Unknown) -> NapiResult<String> {
    let text = String::from_unknown(value)?;
    // Only a replacement can hide a lone surrogate, so other strings are read once.
    if text.contains(char::REPLACEMENT_CHARACTER)
        && let Some(lone) = LoneSurrogate::find(&Utf16String::from_unknown(value)?)
    {
        return Err(lone.rejection());
    }
    Ok(text)
}

/// An unpaired UTF-16 surrogate and where it stands in its string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LoneSurrogate {
    code: u16,
    /// Index in UTF-16 code units, as JavaScript counts.
    position: usize,
}

impl LoneSurrogate {
    /// The first unpaired surrogate of `units`.
    fn find(units: &[u16]) -> Option<Self> {
        let mut position = 0;
        for unit in char::decode_utf16(units.iter().copied()) {
            match unit {
                Ok(decoded) => position += decoded.len_utf16(),
                Err(error) => {
                    return Some(Self {
                        code: error.unpaired_surrogate(),
                        position,
                    });
                }
            }
        }
        None
    }

    fn rejection(self) -> napi::Error {
        napi::Error::from_reason(format!(
            "cannot serialize to YAML: a string holds a lone surrogate U+{:04X} at position {}",
            self.code, self.position
        ))
    }
}

/// Which keyed built-in a `Symbol.toStringTag` names.
#[derive(Debug, Clone, Copy)]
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
    WeakMap,
    WeakSet,
    WeakRef,
    Promise,
    Symbol,
    AsyncIterator,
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
            Self::WeakMap => "WeakMap",
            Self::WeakSet => "WeakSet",
            Self::WeakRef => "WeakRef",
            Self::Promise => "Promise",
            Self::Symbol => "Symbol",
            Self::AsyncIterator => "AsyncIterator",
        }
    }

    fn rejection(self) -> napi::Error {
        napi::Error::from_reason(format!(
            "cannot serialize to YAML: a JavaScript {} has no YAML representation",
            self.name()
        ))
    }
}

/// How a non-array object is dumped.
enum ObjectKind<'a> {
    Keyed(KeyedKind),
    Iterable(IteratorMethod<'a>),
    Boxed,
    Date,
    Plain,
}

/// What the JS brand probe found.
#[derive(Debug)]
enum Brand {
    Keyed(KeyedKind),
    Boxed,
    Date,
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
            "WeakMap" => Ok(Self::Unsupported(Unsupported::WeakMap)),
            "WeakSet" => Ok(Self::Unsupported(Unsupported::WeakSet)),
            "WeakRef" => Ok(Self::Unsupported(Unsupported::WeakRef)),
            "Promise" => Ok(Self::Unsupported(Unsupported::Promise)),
            "Symbol" => Ok(Self::Unsupported(Unsupported::Symbol)),
            "AsyncIterator" => Ok(Self::Unsupported(Unsupported::AsyncIterator)),
            "Boxed" => Ok(Self::Boxed),
            "Date" => Ok(Self::Date),
            "None" => Ok(Self::None),
            other => Err(napi::Error::from_reason(format!(
                "internal error: unknown object brand {other:?}"
            ))),
        }
    }
}

impl Brand {
    /// The built-in's name, for one that is writable only through its brand.
    const fn writable_name(&self) -> Option<&'static str> {
        match self {
            Self::Keyed(kind) => Some(kind.name()),
            Self::Date => Some("Date"),
            Self::Boxed => Some("boxed primitive"),
            Self::Unsupported(_) | Self::None => None,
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

/// JavaScript run once per dump to capture the intrinsics that brand-check objects.
///
/// `size` and `entries` brand-check their receiver through the built-in `size` getter, so an
/// object that only claims the tag throws a `TypeError`, a real `Set` or `Map` from any realm
/// works, and the user's own `size`, `length` and `Symbol.iterator` are never consulted. `entries`
/// takes at most `size` steps of the built-in iterator. `brand` reports which built-in, if any,
/// an object is an instance of (`'Set'`, `'Map'`, `'Boxed'`, `'Date'`, an unrepresentable
/// built-in, or `'None'`), whatever its `Symbol.toStringTag` says; `emptyBrand` does the same for
/// an object without own keys, also probing for a `WeakRef` whose tag is gone with its prototype.
/// `isoString` returns the ISO 8601 form of a `Date` through the built-ins, never its own methods,
/// and `null` for an invalid one. `unbox` returns the primitive
/// of a boxed object. `drain` takes at most `max` items of an iterator, fewer once their strings are large, and `close` calls its `return`. `keys` is `Object.keys`. `instanceName` returns `null` for a plain object (a `null` prototype, or the `Object.prototype` of any realm), else the name of the prototype's own `constructor`, falling back to `object`; it asks `Object.getPrototypeOf`, so a `Proxy` answers for its target, and reads through property descriptors, so no user getter runs. Without `node:util` (Node 22.0-22.2), only same-realm objects are recognised.
const KEYED_INTRINSICS: &str = r"(() => {
  const apply = Reflect.apply;
  const keys = Object.keys;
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
  const protoOf = Object.getPrototypeOf;
  const localPrototype = Object.prototype;
  const inherits = (proto, object) => apply(Object.prototype.isPrototypeOf, proto, [object]);
  const { getOwnPropertyDescriptor, hasOwn } = Object;
  const dataOf = (object, key) => {
    const descriptor = getOwnPropertyDescriptor(object, key);
    if (descriptor && hasOwn(descriptor, 'value')) return descriptor.value;
  };
  const instanceName = (object) => {
    const proto = protoOf(object);
    if (proto === null || proto === localPrototype) return null;
    const constructor = dataOf(proto, 'constructor');
    const name = typeof constructor === 'function' ? dataOf(constructor, 'name') : undefined;
    if (name === 'Object' && protoOf(proto) === null
      && dataOf(constructor, 'prototype') === proto) return null;
    return typeof name === 'string' && name !== '' ? name : 'object';
  };
  const asyncIteratorPrototype = protoOf(protoOf((async function* () {}).prototype));
  const boxes = [String, Number, Boolean, BigInt, Symbol].map((box) => box.prototype);
  const valueOfs = boxes.map((proto) => proto.valueOf);
  const unbox = (object) => {
    for (let i = 0; i < boxes.length; i++) {
      if (!types && !inherits(boxes[i], object)) continue;
      try {
        return { value: apply(valueOfs[i], object, []) };
      } catch {}
    }
  };
  const opaque = [
    ['WeakMap', types?.isWeakMap, WeakMap.prototype],
    ['WeakSet', types?.isWeakSet, WeakSet.prototype],
    ['Promise', types?.isPromise, Promise.prototype],
    ['WeakRef', undefined, WeakRef.prototype],
  ];
  const { getTime, toISOString } = Date.prototype;
  const isDate = types?.isDate ?? ((object) => {
    try {
      apply(getTime, object, []);
      return true;
    } catch {
      return false;
    }
  });
  const { deref } = WeakRef.prototype;
  // `deref` is the only brand test of a `WeakRef`, and it throws, slowly, for anything else.
  const isWeakRef = (object) => {
    try {
      apply(deref, object, []);
      return true;
    } catch {
      return false;
    }
  };
  const brandOf = (object) => {
    if (isView(object)) {
      if (isBuffer(object)) return 'Buffer';
      return apply(typedArrayName, object, []) === undefined ? 'DataView' : 'TypedArray';
    }
    if (inherits(asyncIteratorPrototype, object)) return 'AsyncIterator';
    const tag = object[Symbol.toStringTag];
    if (tag === 'AsyncGenerator') return 'AsyncIterator';
    if (!types || types.isBoxedPrimitive(object)) {
      const boxed = unbox(object);
      if (boxed) return typeof boxed.value === 'symbol' ? 'Symbol' : 'Boxed';
    }
    for (let i = 0; i < opaque.length; i++) {
      const [name, is, proto] = opaque[i];
      if (is ? is(object) : inherits(proto, object)) return name;
    }
    if (tag === 'WeakRef' && isWeakRef(object)) return 'WeakRef';
    if (isDate(object)) return 'Date';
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
  const read = new WeakSet();
  const { has, add } = WeakSet.prototype;
  return {
    claim: (iterator) => {
      if (apply(has, read, [iterator])) return false;
      apply(add, read, [iterator]);
      return true;
    },
    objectPrototype: Object.prototype,
    keys,
    instanceName,
    brand: brandOf,
    emptyBrand: (object) => {
      const brand = brandOf(object);
      return brand === 'None' && protoOf(object) !== localPrototype && isWeakRef(object)
        ? 'WeakRef' : brand;
    },
    isoString: (object) => {
      const time = apply(getTime, object, []);
      return Number.isNaN(time) ? null : apply(toISOString, object, []);
    },
    unbox: (object) => unbox(object).value,
    close: (iterator) => {
      try {
        const close = iterator.return;
        if (typeof close === 'function') apply(close, iterator, []);
      } catch {}
    },
    drain: (iterator, next, max) => {
      const items = [];
      let units = 0;
      let done = false;
      while (items.length < max && units < 4194304) {
        const step = apply(next, iterator, []);
        if (step === null || (typeof step !== 'object' && typeof step !== 'function')) {
          throw new TypeError('cannot serialize to YAML: an iterator returned a non-object result');
        }
        if (step.done) {
          done = true;
          break;
        }
        const value = step.value;
        if (typeof value === 'string') units += value.length;
        items.push(value);
      }
      return { items, units, done };
    },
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

/// Handles needed to recognise and read special objects, fetched on the first plain object.
struct KeyedHandles<'a> {
    to_string_tag: Unknown<'a>,
    iterator_symbol: Unknown<'a>,
    async_iterator_symbol: Unknown<'a>,
    object_prototype: Unknown<'a>,
    keys: Function<'a, FnArgs<(Object<'a>,)>, Object<'a>>,
    instance_name: Function<'a, FnArgs<(Object<'a>,)>, Option<String>>,
    brand: BrandProbe<'a>,
    empty_brand: BrandProbe<'a>,
    unbox: Function<'a, FnArgs<(Object<'a>,)>, Unknown<'a>>,
    iso_string: Function<'a, FnArgs<(Object<'a>,)>, Option<String>>,
    size: Function<'a, FnArgs<(bool, Object<'a>)>, f64>,
    entries: Function<'a, FnArgs<(bool, Object<'a>, f64)>, Object<'a>>,
    drain: Drain<'a>,
    claim: Function<'a, FnArgs<(Object<'a>,)>, bool>,
    close: Function<'a, FnArgs<(Object<'a>,)>, ()>,
}

/// A JavaScript function naming the built-in an object is.
type BrandProbe<'a> = Function<'a, FnArgs<(Object<'a>,)>, String>;

/// The iterator, its `next` and the most items to take.
type Drain<'a> = Function<'a, FnArgs<(Object<'a>, Unknown<'a>, u32)>, Object<'a>>;

/// Chunked because a napi call per item is slow; overshoot past the node limit stays below this.
const DRAIN_CHUNK: u32 = 4096;

/// Recognises special objects across realms: by built-in brand when the prototype is not the
/// plain `Object.prototype` (a subclass may override `Symbol.toStringTag`), else `Set` and `Map`
/// by the tag.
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
                iterator_symbol: symbol.get_named_property("iterator")?,
                async_iterator_symbol: symbol.get_named_property("asyncIterator")?,
                object_prototype: intrinsics.get_named_property("objectPrototype")?,
                keys: intrinsics.get_named_property("keys")?,
                instance_name: intrinsics.get_named_property("instanceName")?,
                brand: intrinsics.get_named_property("brand")?,
                empty_brand: intrinsics.get_named_property("emptyBrand")?,
                unbox: intrinsics.get_named_property("unbox")?,
                iso_string: intrinsics.get_named_property("isoString")?,
                size: intrinsics.get_named_property("size")?,
                entries: intrinsics.get_named_property("entries")?,
                drain: intrinsics.get_named_property("drain")?,
                claim: intrinsics.get_named_property("claim")?,
                close: intrinsics.get_named_property("close")?,
            });
        }
        self.handles
            .as_ref()
            .ok_or_else(|| napi::Error::from_reason("internal error: missing Set/Map handles"))
    }

    fn unbox(&mut self, object: Object<'a>) -> NapiResult<Unknown<'a>> {
        self.handles()?.unbox.call(FnArgs::from((object,)))
    }

    fn own_keys(&mut self, object: Object<'a>) -> NapiResult<Object<'a>> {
        // `apply`, not `call`: an exception of a proxy trap reaches the caller unchanged.
        self.handles()?.keys.apply(object, FnArgs::from((object,)))
    }

    /// Refuses an object without own keys that is a built-in or not plain, naming its type.
    fn require_plain(&mut self, object: Object<'a>) -> NapiResult<()> {
        let handles = self.handles()?;
        let brand = read_brand(&handles.empty_brand, object)?;
        if let Brand::Unsupported(unsupported) = brand {
            return Err(unsupported.rejection());
        }
        let name = match brand.writable_name() {
            // Its prototype was replaced by the plain one.
            Some(name) => name.to_owned(),
            None => match handles
                .instance_name
                .apply(object, FnArgs::from((object,)))?
            {
                Some(name) => name,
                None => return Ok(()),
            },
        };
        Err(napi::Error::from_reason(format!(
            "cannot serialize to YAML: a JavaScript {name} instance has no own enumerable \
             properties"
        )))
    }

    fn iso_string(&mut self, object: Object<'a>) -> NapiResult<String> {
        self.handles()?
            .iso_string
            .call(FnArgs::from((object,)))?
            .ok_or_else(|| {
                napi::Error::from_reason(
                    "cannot serialize to YAML: an invalid Date has no YAML representation",
                )
            })
    }

    fn kind(&mut self, object: Object<'a>) -> NapiResult<ObjectKind<'a>> {
        if object.is_error()? {
            return Err(Unsupported::Error.rejection());
        }
        let env = self.env;
        let handles = self.handles()?;
        let prototype = object.get_prototype()?;
        // A `null` prototype, which is also what Node-API reports for a `Proxy`, hides no brand.
        if !env.strict_equals(prototype, handles.object_prototype)? {
            match read_brand(&handles.brand, object)? {
                Brand::Keyed(kind) => return Ok(ObjectKind::Keyed(kind)),
                Brand::Boxed => return Ok(ObjectKind::Boxed),
                Brand::Date => return Ok(ObjectKind::Date),
                Brand::Unsupported(unsupported) => return Err(unsupported.rejection()),
                Brand::None => {}
            }
        }
        self.kind_by_tag(object)
    }

    fn kind_by_tag(&mut self, object: Object<'a>) -> NapiResult<ObjectKind<'a>> {
        let tag: Unknown = object.get_property(self.handles()?.to_string_tag)?;
        if tag.get_type()? == ValueType::String {
            let tag: String = FromNapiValue::from_unknown(tag)?;
            match tag.as_str() {
                "Set" => return Ok(ObjectKind::Keyed(KeyedKind::Set)),
                "Map" => return Ok(ObjectKind::Keyed(KeyedKind::Map)),
                _ => {}
            }
        }
        let method: Unknown = object.get_property(self.handles()?.iterator_symbol)?;
        if method.get_type()? != ValueType::Function {
            let method: Unknown = object.get_property(self.handles()?.async_iterator_symbol)?;
            return if method.get_type()? == ValueType::Function {
                Err(Unsupported::AsyncIterator.rejection())
            } else {
                Ok(ObjectKind::Plain)
            };
        }
        Ok(ObjectKind::Iterable(FromNapiValue::from_unknown(method)?))
    }

    /// Iterates `iterable` to its end, charging each chunk of items before the next is taken.
    /// The items stay in JavaScript until the iterator ends, so an endless one stays cheap.
    fn drain(
        &mut self,
        iterable: Object<'a>,
        method: IteratorMethod<'a>,
        budget: &mut DumpBudget,
    ) -> Walk<Vec<Unknown<'a>>> {
        let iterator = method.apply(iterable, ()).map_err(Failure::Host)?;
        if iterator.get_type().map_err(Failure::Host)? != ValueType::Object {
            return Err(Failure::Host(napi::Error::from_reason(
                "cannot serialize to YAML: Symbol.iterator returned a non-object",
            )));
        }
        let iterator: Object = FromNapiValue::from_unknown(iterator).map_err(Failure::Host)?;
        let next: Unknown = iterator.get_named_property("next").map_err(Failure::Host)?;
        let handles = self.handles().map_err(Failure::Host)?;
        if !handles
            .claim
            .call(FnArgs::from((iterator,)))
            .map_err(Failure::Host)?
        {
            return Err(DumpError::ConsumedIterator.into());
        }
        let mut chunks = Vec::new();
        // Strings are charged when visited; this copy refuses them before all are held.
        let mut held = *budget;
        loop {
            // `apply`, not `call`: an exception of the iterator reaches the caller unchanged.
            let step = handles
                .drain
                .apply(iterator, FnArgs::from((iterator, next, DRAIN_CHUNK)))
                .map_err(Failure::Host)?;
            let chunk: Object = step.get_named_property("items").map_err(Failure::Host)?;
            let len = chunk.get_array_length().map_err(Failure::Host)?;
            // A string has at least one byte of UTF-8 per UTF-16 unit.
            let units: u32 = step.get_named_property("units").map_err(Failure::Host)?;
            let done: bool = step.get_named_property("done").map_err(Failure::Host)?;
            let charged = budget
                .charge_nodes(len as usize)
                .and_then(|()| held.charge(units as usize));
            if let Err(limit) = charged {
                if !done {
                    handles
                        .close
                        .call(FnArgs::from((iterator,)))
                        .map_err(Failure::Host)?;
                }
                return Err(limit.into());
            }
            chunks.push((chunk, len));
            if done {
                break;
            }
        }
        chunks
            .into_iter()
            .flat_map(|(chunk, len)| (0..len).map(move |i| chunk.get_element(i)))
            .collect::<NapiResult<_>>()
            .map_err(Failure::Host)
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
        // The built-in getter throws only for a receiver that is not one, a `Proxy` included.
        let size = handles
            .size
            .call(FnArgs::from((is_map, object)))
            .map_err(|_| {
                napi::Error::from_reason(format!(
                    "cannot serialize to YAML: an object tagged {name} is not a {name} \
                     (incompatible receiver)",
                    name = kind.name()
                ))
            })?;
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

/// Runs a brand probe; `apply`, so an exception of a proxy trap reaches the caller unchanged.
fn read_brand<'a>(probe: &BrandProbe<'a>, object: Object<'a>) -> NapiResult<Brand> {
    Brand::try_from(probe.apply(object, FnArgs::from((object,)))?.as_str())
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
        assert_matches!(Brand::try_from("Set"), Ok(Brand::Keyed(KeyedKind::Set)));
        assert_matches!(Brand::try_from("Map"), Ok(Brand::Keyed(KeyedKind::Map)));
        assert_matches!(Brand::try_from("None"), Ok(Brand::None));
        assert_matches!(
            Brand::try_from("Buffer"),
            Ok(Brand::Unsupported(Unsupported::Buffer))
        );
        assert_matches!(Brand::try_from("Boxed"), Ok(Brand::Boxed));
        assert_matches!(Brand::try_from("Date"), Ok(Brand::Date));
        assert!(Brand::try_from("Unknown").is_err());
    }

    #[test]
    fn lone_surrogate_is_found_by_utf16_position() {
        let find = |units: &[u16]| LoneSurrogate::find(units).map(|l| (l.code, l.position));
        assert_eq!(find(&[0xD800]), Some((0xD800, 0)));
        assert_eq!(find(&[0x61, 0xDC00]), Some((0xDC00, 1)));
        assert_eq!(find(&[0xD83D, 0xDE00, 0xDBFF, 0x61]), Some((0xDBFF, 2)));
        assert_eq!(find(&[0xD83D, 0xDE00, 0xFFFD]), None);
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
}
