//! A second bound on what validating a file against a confined schema costs, taken from what the
//! validator reads, for a file that the static model of [`super::cost`] puts over the bound of
//! applications or of scanned bytes.
//!
//! The model charges each value with every schema that can apply at its path, while jsonschema
//! reaches far fewer: it keeps a memo of `$ref` targets and reads nothing below a schema that
//! failed. [`Metered`] hands a validator the document one read at a time, each paid from a
//! [`Meter`] of units. A validator out of units reads only nulls and nothing, so it stops.
//!
//! The work is at most the units taken times `P`, the largest static charge of one value with no
//! outer walk. A value is reached only by a read from its parent, which brings each subschema to it
//! once at most, and a document root, which no read reaches, pays a unit of its own. What is done
//! on a value for one such arrival is what `P` counts. Reads alone would bound nothing: conditions
//! checked on one value again and again read nothing.
//!
//! In the same way the bytes scanned are at most the units taken times `S`, the most that one value
//! and its key are scanned for with no outer walk: a scan of a value follows a read of it, and one
//! of its key the read of its member.
//!
//! This relies on how jsonschema 0.66.1 reaches the values of a document (`version_tests.rs`).

use std::borrow::Cow;
use std::cell::Cell;
use std::ops::ControlFlow;
use std::panic::{self, AssertUnwindSafe};
use std::sync::OnceLock;
use std::thread;

use fast_yaml_core::{Value, value_to_json};
use jsonschema::json::{Array, Json, Node, NodeIdentity, Object, SerdeJson};
use jsonschema::{JsonType, PatternCache, Registry, Retrieve, Uri, Validator};
use serde_json::{Map, Value as Document};

use super::confined_patterns;

/// The units that the reads of one file are paid from.
#[derive(Debug)]
struct Meter {
    /// `None` once a read could not be paid.
    left: Cell<Option<usize>>,
}

impl Meter {
    const fn new(units: usize) -> Self {
        Self {
            left: Cell::new(Some(units)),
        }
    }

    /// Takes one unit; `false` once there are none, which ends all reading.
    fn take(&self) -> bool {
        self.left
            .set(self.left.get().and_then(|left| left.checked_sub(1)));
        !self.is_exhausted()
    }

    /// Whether a read was refused, so that what the validator then answered means nothing.
    const fn is_exhausted(&self) -> bool {
        self.left.get().is_none()
    }

    #[cfg(test)]
    const fn left(&self) -> Option<usize> {
        self.left.get()
    }
}

/// The representation of a document as the validator reads it through a [`Meter`].
pub(super) struct Metered;

/// A value of a document. Without a meter, which only [`Json::with_string_node`] makes, reads are
/// free; the validator reads names through [`Object::try_for_each_name_node`] instead.
#[derive(Clone, Copy)]
pub(super) struct MeteredNode<'a> {
    value: &'a Document,
    meter: Option<&'a Meter>,
}

/// Stack of the thread a file is metered on. The validator is built there, recursing as deep as
/// the schema nests, so the stack is twice that of the CLI's main thread, which built the plain
/// validator, whatever thread lints the file.
const STACK_BYTES: usize = 16 << 20;

static NULL: Document = Document::Null;

impl<'a> MeteredNode<'a> {
    fn take(self) -> bool {
        self.meter.is_none_or(Meter::take)
    }

    /// The value, paid for, or null.
    fn read(self) -> &'a Document {
        if self.take() { self.value } else { &NULL }
    }

    /// Pays for every value inside `value`, which comparing or hashing it reads.
    fn take_all(self, value: &Document) -> bool {
        let mut pending = vec![value];
        while let Some(value) = pending.pop() {
            if !self.take() {
                return false;
            }
            match value {
                Document::Array(items) => pending.extend(items),
                Document::Object(members) => pending.extend(members.values()),
                _ => {}
            }
        }
        true
    }
}

impl Json for Metered {
    type Node<'a> = MeteredNode<'a>;
    type PreparedKey = <SerdeJson as Json>::PreparedKey;
    type StringBuffer = <SerdeJson as Json>::StringBuffer;

    const KEYS_PER_LOOKUP: usize = SerdeJson::KEYS_PER_LOOKUP;
    const MEMBERS_PER_PROPERTY: usize = SerdeJson::MEMBERS_PER_PROPERTY;
    const SORTED_MEMBERS: bool = SerdeJson::SORTED_MEMBERS;
    const ACYCLIC: bool = SerdeJson::ACYCLIC;

    fn prepare_key(key: &str) -> Self::PreparedKey {
        SerdeJson::prepare_key(key)
    }

    fn with_string_node<T>(
        buffer: &mut Self::StringBuffer,
        string: &str,
        f: impl FnOnce(MeteredNode<'_>) -> T,
    ) -> T {
        SerdeJson::with_string_node(buffer, string, |value| {
            f(MeteredNode { value, meter: None })
        })
    }
}

// The defaults of `string_length`, `equals_value` and `is_unique` copy or rescan the value
impl<'a> Node<'a, Metered> for MeteredNode<'a> {
    type Object = MeteredObject<'a>;
    type Array = MeteredArray<'a>;
    type Number = &'a serde_json::Number;

    fn as_object(&self) -> Option<MeteredObject<'a>> {
        let meter = self.meter;
        self.read()
            .as_object()
            .map(|members| MeteredObject { members, meter })
    }

    fn as_array(&self) -> Option<MeteredArray<'a>> {
        let meter = self.meter;
        self.read()
            .as_array()
            .map(|items| MeteredArray { items, meter })
    }

    fn as_string(&self) -> Option<Cow<'a, str>> {
        self.read().as_str().map(Cow::Borrowed)
    }

    fn as_number(&self) -> Option<&'a serde_json::Number> {
        match self.read() {
            Document::Number(number) => Some(number),
            _ => None,
        }
    }

    fn as_boolean(&self) -> Option<bool> {
        self.read().as_bool()
    }

    fn is_null(&self) -> bool {
        self.read().is_null()
    }

    fn json_type(&self) -> JsonType {
        Node::<SerdeJson>::json_type(&self.read())
    }

    fn string_length(&self) -> Option<u64> {
        Node::<SerdeJson>::string_length(&self.read())
    }

    fn string_length_within(&self, min: u64, max: u64) -> Option<bool> {
        Node::<SerdeJson>::string_length_within(&self.read(), min, max)
    }

    fn equals_value(&self, expected: &Document) -> bool {
        self.take_all(self.value) && Node::<SerdeJson>::equals_value(&self.value, expected)
    }

    fn to_value(&self) -> Cow<'a, Document> {
        Cow::Borrowed(self.read())
    }

    fn identity(&self) -> Option<NodeIdentity> {
        Node::<SerdeJson>::identity(&self.value)
    }

    fn container_identity(&self) -> Option<NodeIdentity> {
        Node::<SerdeJson>::container_identity(&self.value)
    }
}

pub(super) struct MeteredObject<'a> {
    members: &'a Map<String, Document>,
    meter: Option<&'a Meter>,
}

impl<'a> Object<'a, Metered> for MeteredObject<'a> {
    type Node = MeteredNode<'a>;
    type MemberName = &'a str;
    type MembersIter = MeteredMembers<'a>;

    fn len(&self) -> usize {
        self.members.len()
    }

    fn get(&self, key: &String) -> Option<MeteredNode<'a>> {
        let meter = self.meter;
        meter
            .is_none_or(Meter::take)
            .then(|| Object::<SerdeJson>::get(&self.members, key))?
            .map(|value| MeteredNode { value, meter })
    }

    fn members(&self) -> MeteredMembers<'a> {
        MeteredMembers {
            members: self.members.iter(),
            meter: self.meter,
        }
    }

    fn try_for_each_name_node<B>(
        &self,
        buffer: &mut <Metered as Json>::StringBuffer,
        mut f: impl FnMut(MeteredNode<'_>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        for name in self.members.keys() {
            // A name is a value that `propertyNames` reaches, so it is paid for like a member
            if !self.meter.is_none_or(Meter::take) {
                break;
            }
            SerdeJson::with_string_node(buffer, name, |value| {
                f(MeteredNode {
                    value,
                    meter: self.meter,
                })
            })?;
        }
        ControlFlow::Continue(())
    }
}

pub(super) struct MeteredMembers<'a> {
    members: serde_json::map::Iter<'a>,
    meter: Option<&'a Meter>,
}

impl<'a> Iterator for MeteredMembers<'a> {
    type Item = (&'a str, MeteredNode<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let (name, value) = self.members.next()?;
        let meter = self.meter;
        meter
            .is_none_or(Meter::take)
            .then_some((name.as_str(), MeteredNode { value, meter }))
    }
}

pub(super) struct MeteredArray<'a> {
    items: &'a [Document],
    meter: Option<&'a Meter>,
}

impl<'a> Array<'a, Metered> for MeteredArray<'a> {
    type Node = MeteredNode<'a>;
    type ElementsIter = MeteredItems<'a>;

    fn len(&self) -> usize {
        self.items.len()
    }

    fn elements(&self) -> MeteredItems<'a> {
        MeteredItems {
            items: self.items.iter(),
            meter: self.meter,
        }
    }

    fn is_unique(&self) -> bool {
        let meter = self.meter;
        self.items
            .iter()
            .all(|item| MeteredNode { value: item, meter }.take_all(item))
            && Array::<SerdeJson>::is_unique(&self.items)
    }
}

pub(super) struct MeteredItems<'a> {
    items: std::slice::Iter<'a, Document>,
    meter: Option<&'a Meter>,
}

impl<'a> Iterator for MeteredItems<'a> {
    type Item = MeteredNode<'a>;

    fn next(&mut self) -> Option<MeteredNode<'a>> {
        let value = self.items.next()?;
        let meter = self.meter;
        meter
            .is_none_or(Meter::take)
            .then_some(MeteredNode { value, meter })
    }
}

/// What validating a file through a meter showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Run {
    /// Every document matches, within the units.
    Valid,
    /// A document does not match.
    Invalid,
    /// The units ran out.
    Exhausted,
    /// A document has no JSON form to validate, or the run could not be set up.
    Unknown,
}

/// Refuses every retrieval: what a confined schema is made of was read when it was loaded.
struct NoRetrieval;

impl Retrieve for NoRetrieval {
    fn retrieve(
        &self,
        uri: &Uri<String>,
    ) -> Result<Document, Box<dyn std::error::Error + Send + Sync>> {
        Err(format!("'{uri}' was not read when the schema was loaded").into())
    }
}

/// The metered validator of a confined schema, built the first time a file needs it.
pub(super) struct MeteredSchema {
    root: Document,
    uri: String,
    /// The files of the schema.
    registry: Registry<'static>,
    /// Shared with the plain validator, so that no pattern is compiled twice.
    patterns: PatternCache,
    validator: OnceLock<Option<Validator<Metered>>>,
    /// [`Self::build`], called through a pointer that only [`Self::new`] takes, so that the
    /// compiler is left out of a binary that never loads a schema, such as the Node.js addon.
    build: fn(&Self) -> Option<Validator<Metered>>,
}

impl MeteredSchema {
    pub(super) const fn new(
        root: Document,
        uri: String,
        registry: Registry<'static>,
        patterns: PatternCache,
    ) -> Self {
        Self {
            root,
            uri,
            registry,
            patterns,
            validator: OnceLock::new(),
            build: Self::build,
        }
    }

    /// `None` if the schema does not compile again, which the plain validator did, or the build
    /// panics, as it can in some runs only.
    fn build(&self) -> Option<Validator<Metered>> {
        let options = jsonschema::options_for::<Metered>()
            .with_base_uri(self.uri.clone())
            .with_registry(&self.registry)
            .with_retriever(NoRetrieval)
            .with_pattern_options(confined_patterns())
            .with_pattern_cache(self.patterns.clone());
        panic::catch_unwind(AssertUnwindSafe(|| options.build(&self.root)))
            .ok()?
            .ok()
    }

    /// Whether a file has been run through the meter, which builds the validator.
    #[cfg(test)]
    pub(super) fn is_built(&self) -> bool {
        self.validator.get().is_some()
    }

    fn validator(&self) -> Option<&Validator<Metered>> {
        self.validator.get_or_init(|| (self.build)(self)).as_ref()
    }

    /// Validates `documents` with `units` reads for all of them together, stopping at the first
    /// that does not match or that the units do not last for.
    pub(super) fn run(&self, documents: &[Value], units: usize) -> Run {
        thread::scope(|scope| {
            let runner = thread::Builder::new()
                .stack_size(STACK_BYTES)
                .spawn_scoped(scope, || self.run_on_this_stack(documents, units));
            // Without its stack, nothing is known about the file
            runner.map_or(Run::Unknown, |runner| {
                runner
                    .join()
                    .unwrap_or_else(|payload| panic::resume_unwind(payload))
            })
        })
    }

    fn run_on_this_stack(&self, documents: &[Value], units: usize) -> Run {
        let meter = Meter::new(units);
        for document in documents {
            // The root, which no read reaches
            if !meter.take() {
                return Run::Exhausted;
            }
            let Ok(json) = value_to_json(document) else {
                return Run::Unknown;
            };
            let Some(validator) = self.validator() else {
                return Run::Unknown;
            };
            let valid = validator.is_valid(MeteredNode {
                value: &json,
                meter: Some(&meter),
            });
            // Before the answer: a validator that could not read on can answer either way
            if meter.is_exhausted() {
                return Run::Exhausted;
            }
            if !valid {
                return Run::Invalid;
            }
        }
        Run::Valid
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use jsonschema::ValidationError;
    use serde_json::json;
    use tempfile::TempDir;

    use super::*;
    use crate::rules::schema::patterns::PatternBudget;
    use crate::rules::schema::tests::{
        Count, Rng, anchor_of_an_id_declared_twice, random_instance, random_schema, value_of,
    };
    use crate::rules::schema::{Sandbox, check_cost, cost, file_uri, usage};

    impl<'i> jsonschema::Keyword<'i, Metered> for Count {
        fn validate(&self, node: MeteredNode<'i>) -> Result<(), ValidationError<'i>> {
            jsonschema::Keyword::<Metered>::is_valid(self, node);
            Ok(())
        }

        fn is_valid(&self, _: MeteredNode<'i>) -> bool {
            self.0.fetch_add(1, Ordering::Relaxed);
            true
        }
    }

    fn metered_validator(schema: &Document) -> (Validator<Metered>, Arc<AtomicUsize>) {
        let applications = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&applications);
        let validator = jsonschema::options_for::<Metered>()
            .with_keyword("x-count", move |_, _, _| {
                Ok(Box::new(Count(Arc::clone(&counter))))
            })
            .build(schema)
            .unwrap();
        (validator, applications)
    }

    fn models(schema: &Document) -> Option<cost::CostModels> {
        let files = Sandbox {
            root: std::path::PathBuf::new(),
            patterns: None,
            ids: None,
            read: None,
        };
        cost::check(schema, "file:///s.json", files, &[])
            .ok()
            .map(|(models, _)| models)
    }

    fn counted(mut schema: Document) -> Document {
        schema["x-count"] = true.into();
        schema
    }

    fn pick<T: Copy>(rng: &mut Rng, choices: &[T]) -> T {
        let at = rng.below(u64::try_from(choices.len()).unwrap());
        choices[usize::try_from(at).unwrap()]
    }

    /// A schema of `size` subschemas that all apply to one value.
    fn heavy(rng: &mut Rng, size: usize) -> Document {
        let one = json!({"x-count": true});
        let negated = json!({"x-count": true, "not": one});
        match rng.below(6) {
            0 => counted(json!({"allOf": vec![one; size]})),
            1 => counted(json!({"not": counted(json!({"anyOf": vec![negated; size]}))})),
            2 => {
                let condition = counted(json!({"if": one, "then": one}));
                counted(json!({"allOf": vec![condition; size / 3 + 1]}))
            }
            3 => counted(json!({"anyOf": vec![negated; size]})),
            4 => counted(json!({"oneOf": [counted(json!({"allOf": vec![one; size]})), negated]})),
            _ => one,
        }
    }

    /// A schema whose `unevaluated*` checks its conditions again for each of many parts, which
    /// applies them to one value over and over without reading anything.
    fn repeating(rng: &mut Rng, depth: u64) -> Document {
        let size = pick(rng, &[1, 20, 100]);
        let parts = pick(rng, &[1, 3, 16, 31, 65]);
        let condition = heavy(rng, size);
        let small = pick(rng, &[1, 1, 8]);
        let all: Vec<Document> = (0..parts)
            .map(|i| {
                let mut covers = counted(json!({}));
                covers["properties"][format!("p{i}")] = true.into();
                let test = if rng.one_in(3) {
                    condition.clone()
                } else {
                    let branches = vec![json!({"x-count": true}); small];
                    counted(json!({"$comment": i.to_string(), "allOf": branches}))
                };
                match rng.below(4) {
                    0 => counted(json!({"if": test, "then": covers})),
                    1 => counted(json!({"if": test, "else": covers})),
                    2 => counted(json!({"if": test, "then": covers, "else": covers})),
                    _ => {
                        let mut part = counted(json!({}));
                        part["dependentSchemas"][format!("d{i}")] = covers;
                        part
                    }
                }
            })
            .collect();
        let all = counted(json!({"allOf": all}));
        let body = match rng.below(4) {
            0 => all,
            1 => counted(json!({"allOf": [all, heavy(rng, size)]})),
            2 => counted(json!({"anyOf": [all, heavy(rng, 5)]})),
            _ => counted(json!({"if": heavy(rng, size), "then": all})),
        };
        let mut schema = counted(json!({"if": condition}));
        schema[if rng.one_in(3) { "else" } else { "then" }] = body;
        let closing = match rng.below(4) {
            0 => json!({"minLength": 0}),
            1 => true.into(),
            2 => heavy(rng, 20),
            _ if depth > 0 => repeating(rng, depth - 1),
            _ => json!({"x-count": true}),
        };
        let unevaluated = if rng.one_in(6) {
            "unevaluatedItems"
        } else {
            "unevaluatedProperties"
        };
        schema[unevaluated] = closing;
        for _ in 0..rng.below(3) {
            schema = wrapped(rng, &schema);
        }
        schema
    }

    fn wrapped(rng: &mut Rng, inner: &Document) -> Document {
        let one = json!({"x-count": true});
        counted(match rng.below(8) {
            0 => json!({"allOf": [inner]}),
            1 => json!({"unevaluatedProperties": one, "allOf": [inner]}),
            2 => json!({"unevaluatedProperties": one, "anyOf": [inner, one]}),
            3 => json!({"if": inner, "then": one, "unevaluatedProperties": one}),
            4 => json!({"properties": {"a": inner}, "additionalProperties": one}),
            5 => json!({"additionalProperties": inner, "unevaluatedProperties": one}),
            6 => json!({"unevaluatedProperties": inner}),
            _ => json!({"dependentSchemas": {"a": inner}, "unevaluatedProperties": one}),
        })
    }

    /// Enough cases to hold several that break the bound of `State::cost`.
    const SEEDS: u64 = 100;

    /// The work bound the refusal budget rests on: the applications made never exceed the units
    /// taken times the charge of one value. The charge of one value without rescans,
    /// [`cost::State::cost`], is no such bound, and the cases have to keep showing it.
    #[test]
    fn counted_applications_stay_within_the_units_taken_times_one_value() {
        const UNITS: usize = 60;
        let (mut checked, mut exhausted, mut beyond_cost) = (0, 0, 0);
        for seed in 1..=SEEDS {
            let mut rng = Rng::new(seed);
            let mut schema = repeating(&mut rng, 1);
            let listed = rng.one_in(2);
            if listed {
                schema = counted(json!({"items": schema}));
            }
            schema["$schema"] = "https://json-schema.org/draft/2020-12/schema".into();
            let Some(models) = models(&schema) else {
                continue;
            };
            let cost = (0..models.validity.len())
                .map(|i| models.validity.state(cost::StateId::new(i)).cost())
                .max()
                .unwrap();
            let (validator, applications) = metered_validator(&schema);
            for _ in 0..3 {
                let mut instance = if rng.one_in(3) {
                    json!({})
                } else {
                    random_instance(&mut rng, 3)
                };
                if listed {
                    instance = Document::Array(vec![instance; pick(&mut rng, &[1, 2, 3, 4, 5, 6])]);
                }
                let document = value_of(instance.clone());
                let charge = usage(&models.validity, &[document]).value_applications;
                let meter = Meter::new(UNITS);
                assert!(meter.take());
                let _ = validator.is_valid(MeteredNode {
                    value: &instance,
                    meter: Some(&meter),
                });
                let taken = UNITS - meter.left().unwrap_or(0);
                let made = applications.swap(0, Ordering::Relaxed);
                assert!(
                    made <= taken * charge,
                    "seed {seed}: {made} applications, {taken} units of {charge}\n{schema}\n{instance}"
                );
                checked += 1;
                exhausted += usize::from(meter.is_exhausted());
                beyond_cost += usize::from(made > taken * cost);
            }
        }
        assert!(
            checked > 200 && exhausted > 0 && beyond_cost > 0,
            "too weak: {checked} checked, {exhausted} exhausted, {beyond_cost} past `State::cost`"
        );
    }

    /// Adds the length of each string an application reaches, which its `pattern` scans.
    struct Scanned(Arc<AtomicUsize>);

    impl<'i> jsonschema::Keyword<'i, Metered> for Scanned {
        fn validate(&self, node: MeteredNode<'i>) -> Result<(), ValidationError<'i>> {
            jsonschema::Keyword::<Metered>::is_valid(self, node);
            Ok(())
        }

        fn is_valid(&self, node: MeteredNode<'i>) -> bool {
            // Past the meter, which the count must not take units from
            let len = node.value.as_str().map_or(0, str::len);
            self.0.fetch_add(len, Ordering::Relaxed);
            true
        }
    }

    /// Puts a `pattern`, and the keyword that counts what it scans, beside every `x-count`.
    fn with_patterns(schema: &mut Document) {
        match schema {
            Document::Object(members) => {
                members.values_mut().for_each(with_patterns);
                if members.contains_key("x-count") {
                    members.insert("x-scanned".into(), true.into());
                    members.insert("pattern".into(), "a*".into());
                }
            }
            Document::Array(items) => items.iter_mut().for_each(with_patterns),
            _ => {}
        }
    }

    /// `instance` with each number replaced by a string of `len` bytes, and each member name
    /// lengthened by `key` bytes.
    fn with_strings(instance: &mut Document, len: usize, key: usize) {
        match instance {
            Document::Object(members) => {
                *members = std::mem::take(members)
                    .into_iter()
                    .map(|(name, mut value)| {
                        with_strings(&mut value, len, key);
                        (name + &"a".repeat(key), value)
                    })
                    .collect();
            }
            Document::Array(items) => items.iter_mut().for_each(|v| with_strings(v, len, key)),
            Document::Number(_) => *instance = "a".repeat(len).into(),
            _ => {}
        }
    }

    fn scanning_validator(schema: &Document) -> (Validator<Metered>, [Arc<AtomicUsize>; 2]) {
        let counts: [Arc<AtomicUsize>; 2] = Default::default();
        let mut options = jsonschema::options_for::<Metered>();
        for (keyword, count) in ["x-scanned", "x-scanned-name"].into_iter().zip(&counts) {
            let count = Arc::clone(count);
            options = options.with_keyword(keyword, move |_, _, _| {
                Ok(Box::new(Scanned(Arc::clone(&count))))
            });
        }
        (options.build(schema).unwrap(), counts)
    }

    /// The bound a meter takes on a file over the static scan bound by: the bytes scanned never
    /// exceed the units taken times the most one value is scanned for with no outer walk.
    #[test]
    fn scanned_bytes_stay_within_the_units_taken_times_one_value() {
        const UNITS: usize = 60;
        let (mut checked, mut exhausted, mut scanned_some, mut long_keys) = (0, 0, 0, 0);
        for seed in 1..=SEEDS {
            let mut rng = Rng::new(seed);
            let mut schema = repeating(&mut rng, 1);
            let wrapper = match rng.below(3) {
                0 => json!({"items": schema}),
                1 => json!({"additionalProperties": schema}),
                _ => json!({"allOf": [schema], "additionalProperties": {"x-count": true}}),
            };
            schema = counted(wrapper);
            with_patterns(&mut schema);
            // Beside `with_patterns`, which would count the names among the values
            if rng.one_in(2) {
                schema["propertyNames"] = json!({"pattern": "a*", "x-scanned-name": true});
            }
            schema["$schema"] = "https://json-schema.org/draft/2020-12/schema".into();
            let Some(models) = models(&schema) else {
                continue;
            };
            let (validator, [values, keys]) = scanning_validator(&schema);
            for _ in 0..3 {
                let mut instance = random_instance(&mut rng, 3);
                let len = pick(&mut rng, &[1, 100, 4_000]);
                with_strings(&mut instance, len, pick(&mut rng, &[0, 100, 4_000]));
                let document = value_of(instance.clone());
                let charge = usage(&models.validity, &[document]).value_scans;
                let meter = Meter::new(UNITS);
                assert!(meter.take());
                let _ = validator.is_valid(MeteredNode {
                    value: &instance,
                    meter: Some(&meter),
                });
                let taken = UNITS - meter.left().unwrap_or(0);
                let of_keys = keys.swap(0, Ordering::Relaxed);
                let made = values.swap(0, Ordering::Relaxed) + of_keys;
                assert!(
                    made <= taken * charge,
                    "seed {seed}: {made} bytes, {taken} units of {charge}\n{schema}\n{instance}"
                );
                checked += 1;
                exhausted += usize::from(meter.is_exhausted());
                scanned_some += usize::from(made > 0);
                long_keys += usize::from(of_keys > 100);
            }
        }
        assert!(
            checked > 200 && exhausted > 0 && scanned_some > 100 && long_keys > 30,
            "too weak: {checked} checked, {exhausted} exhausted, {scanned_some} scanned, \
             {long_keys} long keys"
        );
    }

    /// Schemas of the keywords whose reads the representation overrides, beside instances that
    /// reach each of them.
    #[test]
    fn a_metered_validator_answers_as_the_plain_one() {
        let schemas = [
            json!({"type": "object", "required": ["a", "b"]}),
            json!({"const": {"a": [1, 2], "b": "x"}}),
            json!({"enum": [1, "x", [1], {"a": 1}, null, false]}),
            json!({"uniqueItems": true}),
            json!({"minLength": 2, "maxLength": 3}),
            json!({"pattern": "^x+$", "format": "email"}),
            json!({"minimum": 2, "multipleOf": 2, "type": "integer"}),
            json!({"propertyNames": {"maxLength": 1}}),
            json!({"additionalProperties": false, "patternProperties": {"^a": {"type": "integer"}}}),
            json!({"dependentRequired": {"a": ["b"]}, "minProperties": 1, "maxProperties": 2}),
            json!({"contains": {"const": 1}, "maxContains": 1, "minItems": 1, "maxItems": 3}),
            json!({"prefixItems": [{"type": "string"}], "items": {"type": "null"}}),
            json!({"not": {"type": ["string", "boolean"]}}),
        ];
        let instances = [
            json!(null),
            json!(false),
            json!(1),
            json!(4),
            json!("x"),
            json!("xxx"),
            json!("xxxx@example.test"),
            json!([]),
            json!([1]),
            json!([1, 1]),
            json!([{"a": [1]}, {"a": [1.0]}]),
            json!(["a", null]),
            json!({}),
            json!({"a": 1}),
            json!({"a": [1, 2], "b": "x"}),
            json!({"long": 1, "b": 2, "c": 3}),
        ];
        let plain_and_metered = |schema: &Document, instance: &Document| {
            let meter = Meter::new(usize::MAX);
            let metered = jsonschema::options_for::<Metered>()
                .should_validate_formats(true)
                .build(schema)
                .unwrap()
                .is_valid(MeteredNode {
                    value: instance,
                    meter: Some(&meter),
                });
            let plain = jsonschema::options()
                .should_validate_formats(true)
                .build(schema)
                .unwrap()
                .is_valid(instance);
            assert_eq!(metered, plain, "{schema}\n{instance}");
        };
        for schema in &schemas {
            for instance in &instances {
                plain_and_metered(schema, instance);
            }
        }
        for seed in 0..500 {
            let mut rng = Rng::new(seed);
            let defs = rng.below(4);
            let mut schema = random_schema(&mut rng, 2, defs, 0);
            for def in 0..defs {
                schema["$defs"][format!("d{def}")] = random_schema(&mut rng, 1, defs, def + 1);
            }
            schema["$schema"] = "https://json-schema.org/draft/2020-12/schema".into();
            if models(&schema).is_none() {
                continue;
            }
            // The counting keyword is not registered, so it says nothing
            plain_and_metered(&schema, &random_instance(&mut rng, 4));
        }
    }

    /// The units a metered validator of `schema` takes to accept `instance`.
    fn units_taken(schema: &Document, instance: &Document) -> usize {
        let meter = Meter::new(usize::MAX);
        let validator = jsonschema::options_for::<Metered>().build(schema).unwrap();
        assert!(validator.is_valid(MeteredNode {
            value: instance,
            meter: Some(&meter),
        }));
        usize::MAX - meter.left().unwrap()
    }

    /// 50 pairs of distinct numbers: 151 values.
    fn pairs() -> Document {
        (0..50).map(|i| json!([i, i + 50])).collect()
    }

    /// Comparing and hashing read a subtree without asking the representation for its values.
    #[test]
    fn const_enum_and_unique_items_pay_for_every_value_of_the_subtree() {
        for schema in [
            json!({"const": pairs()}),
            json!({"enum": [pairs(), 1]}),
            json!({"uniqueItems": true}),
        ] {
            let taken = units_taken(&schema, &pairs());
            assert!(taken >= 150, "{taken} units: {schema}");
        }
    }

    /// Each name is validated as a value of its own, and pays before it is, or a schema that
    /// reads nothing of it would walk the names of a mapping for nothing.
    #[test]
    fn property_names_pay_for_each_name() {
        let instance: Map<String, Document> =
            (0..100).map(|i| (format!("k{i}"), 0.into())).collect();
        let schema = json!({"propertyNames": {"maxLength": 8}});
        let taken = units_taken(&schema, &instance.into());
        // One for the mapping, then for each name one to reach it and one to read it
        assert!(taken >= 201, "{taken} units");
    }

    /// The default `string_length_within` counts the characters of a string for every check.
    #[test]
    fn many_length_checks_of_a_long_string_cost_what_they_cost_the_plain_validator() {
        let checks: Vec<Document> = (0..2_000).map(|i| json!({"minLength": i + 1})).collect();
        let schema = json!({"allOf": checks});
        let instance = Document::String("a".repeat(10 << 20));
        let plain = jsonschema::validator_for(&schema).unwrap();
        let metered = jsonschema::options_for::<Metered>().build(&schema).unwrap();
        let started = Instant::now();
        assert!(plain.is_valid(&instance));
        let taken = started.elapsed();
        let meter = Meter::new(usize::MAX);
        let started = Instant::now();
        assert!(metered.is_valid(MeteredNode {
            value: &instance,
            meter: Some(&meter),
        }));
        let through_meter = started.elapsed();
        assert!(
            through_meter <= taken * 2 + Duration::from_secs(1),
            "{through_meter:?} through the meter, {taken:?} without"
        );
    }

    #[test]
    fn a_panic_of_the_metered_build_leaves_the_file_unknown() {
        let schema = anchor_of_an_id_declared_twice();
        let uri = "file:///s.json";
        let registry = jsonschema::Registry::new()
            .add(
                uri,
                jsonschema::Draft::Draft202012.create_resource(schema.clone()),
            )
            .and_then(jsonschema::RegistryBuilder::prepare)
            .unwrap();
        let metered = MeteredSchema::new(schema, uri.to_owned(), registry, PatternCache::new());
        let documents = [value_of(json!(1))];
        assert_eq!(metered.run(&documents, 1 << 10), Run::Unknown);
    }

    /// A file can change between the build and the check, and the metered validator compiles what
    /// the check read.
    #[test]
    fn the_patterns_the_cost_check_reads_are_charged() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let schema = json!({"allOf": [{"$ref": "a.json"}]});
        let patterns = |count: usize| {
            let all: Vec<Document> = (0..count)
                .map(|i| json!({"pattern": format!("^a{i}$")}))
                .collect();
            json!({"allOf": all}).to_string()
        };
        let uri = file_uri(&root.join("s.json"));
        let check = || {
            let budget = PatternBudget::with_limit(1 << 16);
            check_cost(&schema, &uri, root.clone(), &[], &budget)
                .map(|_| ())
                .map_err(|r| r.reason)
        };
        fs::write(root.join("a.json"), patterns(1)).unwrap();
        assert_eq!(check(), Ok(()));
        fs::write(root.join("a.json"), patterns(8)).unwrap();
        let reason = check().unwrap_err();
        assert!(reason.contains("to compile"), "{reason}");
    }
}
