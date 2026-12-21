//! A static bound on what validating each value against a schema can cost.
//!
//! The validator evaluates every subschema that applies to a value, however often it was
//! reached, so a short chain of `$ref` and combinators, or a recursion that branches, costs
//! exponential time. This walks the sets of schemas that can apply to one value, whatever the
//! instance, and refuses a schema when a set or the walk grows past a limit. References are
//! resolved by the resolver the validator uses.
//!
//! Each set met is a state of an automaton, so that a document is charged by the schemas that can
//! apply at each of its paths rather than by the costliest set of the schema.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

use jsonschema::{Draft, Registry, Retrieve};
use referencing::Resolver;
use serde_json::{Map, Value as Json};

use super::patterns;

/// Most subschema applications to one value.
const MAX_APPLICATIONS: usize = 10_000;
/// Most applications the whole walk may look at.
const MAX_WALK: usize = 1_000_000;

/// Identifies a [`State`] of a [`CostModel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct StateId(usize);

impl StateId {
    /// The state of a value no subschema applies to.
    const FREE: Self = Self(0);

    #[cfg(test)]
    pub(super) const fn new(index: usize) -> Self {
        Self(index)
    }
}

/// The set of subschemas that can apply to a value, and the states of what it holds.
#[derive(Debug)]
pub(super) struct State {
    cost: usize,
    longest: usize,
    patterns: usize,
    key_patterns: usize,
    named: BTreeMap<Arc<str>, StateId>,
    other: StateId,
    /// Positional items first; the last one stands for every later item.
    items: Vec<StateId>,
    keys: Option<StateId>,
}

impl State {
    const FREE: Self = Self {
        cost: 1,
        longest: 0,
        patterns: 0,
        key_patterns: 0,
        named: BTreeMap::new(),
        other: StateId::FREE,
        items: Vec::new(),
        keys: None,
    };

    /// Work of one value, at least 1: one unit per subschema applied, plus one per error its
    /// `required` lists can raise and per node of an `enum` or `const` compared deeply.
    pub(super) const fn cost(&self) -> usize {
        self.cost
    }

    /// The longest `pattern` or property name of an applied subschema.
    pub(super) const fn longest(&self) -> usize {
        self.longest
    }

    /// How many times a `pattern` of an applied subschema scans a string value, so that a string
    /// is charged its length once for each.
    pub(super) const fn patterns(&self) -> usize {
        self.patterns
    }

    /// How many times the `patternProperties` of an applied subschema scan each key of a mapping,
    /// so that a key is charged its length once for each.
    pub(super) const fn key_patterns(&self) -> usize {
        self.key_patterns
    }

    /// The state of the value under the mapping key or set member `name`.
    pub(super) fn member(&self, name: &str) -> StateId {
        self.named.get(name).copied().unwrap_or(self.other)
    }

    /// The state of the sequence item at `index`.
    pub(super) fn item(&self, index: usize) -> StateId {
        self.items
            .get(index)
            .or_else(|| self.items.last())
            .copied()
            .unwrap_or(StateId::FREE)
    }

    /// The state of the mapping keys, if `propertyNames` validates them.
    pub(super) const fn keys(&self) -> Option<StateId> {
        self.keys
    }
}

/// What validating the values of a document against a schema can cost, path by path.
#[derive(Debug)]
pub(super) struct CostModel {
    states: Vec<State>,
    root: StateId,
}

impl CostModel {
    /// The state of a document.
    pub(super) const fn root(&self) -> StateId {
        self.root
    }

    #[cfg(test)]
    pub(super) const fn len(&self) -> usize {
        self.states.len()
    }

    pub(super) fn state(&self, id: StateId) -> &State {
        static UNKNOWN: State = State::FREE;
        self.states.get(id.0).unwrap_or(&UNKNOWN)
    }
}

/// Why a schema is refused.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum Refusal {
    #[error("applying it to one value could take exponential time or too long")]
    TooComplex,
    #[error("'{0}' is not supported")]
    Unsupported(&'static str),
    #[error("{0}")]
    Unresolved(String),
}

/// A subschema and what its references resolve against.
#[derive(Clone)]
struct Node<'r> {
    schema: &'r Json,
    resolver: Resolver<'r>,
    draft: Draft,
}

impl<'r> Node<'r> {
    fn child(&self, schema: &'r Json) -> Result<Self, Refusal> {
        let resolver = self
            .resolver
            .in_subresource(self.draft.create_resource_ref(schema))
            .map_err(unresolved)?;
        Ok(Self {
            schema,
            resolver,
            draft: self.draft,
        })
    }

    fn object(&self) -> Option<&'r Map<String, Json>> {
        self.schema.as_object()
    }

    /// Identifies the subschema: the registry holds each one once.
    fn id(&self) -> usize {
        std::ptr::from_ref(self.schema).addr()
    }
}

fn unresolved(error: impl std::fmt::Display) -> Refusal {
    Refusal::Unresolved(error.to_string())
}

/// What applying `schema` to one value costs beyond its subschemas.
fn weight(schema: &Json) -> usize {
    let Some(object) = schema.as_object() else {
        return 1;
    };
    let names = |value: &Json| value.as_array().map_or(0, Vec::len);
    let required = object.get("required").map_or(0, names);
    let dependent: usize = ["dependentRequired", "dependencies"]
        .into_iter()
        .filter_map(|keyword| object.get(keyword)?.as_object())
        .flat_map(Map::values)
        .map(names)
        .sum();
    // An `enum` of strings only is looked up, not scanned
    let options = object
        .get("enum")
        .filter(|options| {
            options
                .as_array()
                .is_some_and(|options| !options.iter().all(Json::is_string))
        })
        .map_or(0, nodes);
    let expected = object
        .get("const")
        .filter(|expected| !expected.is_string())
        .map_or(0, nodes);
    [required, dependent, options, expected]
        .into_iter()
        .fold(1, usize::saturating_add)
}

/// The longest text of `schema` that a validation error copies: its `pattern` and the names of
/// its properties.
fn longest_string(schema: &Json) -> usize {
    let Some(object) = schema.as_object() else {
        return 0;
    };
    let pattern = object.get("pattern").and_then(Json::as_str);
    let required = object
        .get("required")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(Json::as_str);
    let names = [
        "properties",
        "patternProperties",
        "dependentRequired",
        "dependencies",
    ]
    .into_iter()
    .filter_map(|keyword| object.get(keyword)?.as_object())
    .flat_map(Map::keys)
    .map(String::as_str);
    pattern
        .into_iter()
        .chain(required)
        .chain(names)
        .map(str::len)
        .max()
        .unwrap_or_default()
}

/// How many scans of a string value and of each key of a mapping the regular expressions of
/// `schema` come to, each weighted by [`patterns::scan_weight`].
///
/// A key is scanned again by `additionalProperties` and `unevaluatedProperties`, which test it
/// against every `patternProperties` pattern to learn whether it is covered.
fn pattern_scans(schema: &Json) -> (usize, usize) {
    let Some(object) = schema.as_object() else {
        return (0, 0);
    };
    let value = object
        .get("pattern")
        .and_then(Json::as_str)
        .map_or(0, patterns::scan_weight);
    let listed = object
        .get("patternProperties")
        .and_then(Json::as_object)
        .into_iter()
        .flat_map(Map::keys)
        .map(|source| patterns::scan_weight(source))
        .fold(0, usize::saturating_add);
    let rescans = ["additionalProperties", "unevaluatedProperties"]
        .into_iter()
        .filter(|keyword| object.contains_key(*keyword))
        .count();
    (value, listed.saturating_mul(1 + rescans))
}

/// The values held by `value`, itself included.
fn nodes(value: &Json) -> usize {
    let mut pending = vec![value];
    let mut count = 0;
    while let Some(value) = pending.pop() {
        count += 1;
        match value {
            Json::Array(items) => pending.extend(items),
            Json::Object(members) => pending.extend(members.values()),
            _ => {}
        }
    }
    count
}

/// The schemas that apply to one value, with what they cost.
struct Applied<'r> {
    nodes: Vec<Node<'r>>,
    cost: usize,
    longest: usize,
    patterns: usize,
    key_patterns: usize,
}

/// What one subschema adds to the cost of a value, worked out once.
#[derive(Clone, Copy)]
struct Facts {
    weight: usize,
    longest: usize,
    patterns: usize,
    key_patterns: usize,
}

impl Facts {
    fn of(schema: &Json) -> Self {
        let (patterns, key_patterns) = pattern_scans(schema);
        Self {
            weight: weight(schema),
            longest: longest_string(schema),
            patterns,
            key_patterns,
        }
    }
}

/// The states of what an object holds.
struct Members {
    named: BTreeMap<Arc<str>, StateId>,
    other: StateId,
    keys: Option<StateId>,
}

/// The walk over the sets of schemas that apply to one value.
struct Walk<'r> {
    seen: HashMap<Vec<usize>, StateId>,
    queue: VecDeque<(StateId, Vec<Node<'r>>)>,
    states: Vec<State>,
    spent: usize,
    /// Property names, shared by the states that name them.
    names: HashMap<&'r str, Arc<str>>,
    /// [`Facts`] of each subschema applied so far.
    facts: HashMap<usize, Facts>,
}

impl<'r> Walk<'r> {
    fn new() -> Self {
        Self {
            seen: HashMap::new(),
            queue: VecDeque::new(),
            states: vec![State::FREE],
            spent: 0,
            names: HashMap::new(),
            facts: HashMap::new(),
        }
    }

    const fn charge(&mut self, amount: usize) -> Result<(), Refusal> {
        self.spent = self.spent.saturating_add(amount);
        if self.spent > MAX_WALK {
            return Err(Refusal::TooComplex);
        }
        Ok(())
    }

    /// The state of the values the schemas of `set` apply to.
    fn visit(&mut self, set: Vec<Node<'r>>) -> Result<StateId, Refusal> {
        if set.is_empty() {
            return Ok(StateId::FREE);
        }
        self.charge(set.len())?;
        let mut key: Vec<usize> = set.iter().map(Node::id).collect();
        key.sort_unstable();
        Ok(match self.seen.entry(key) {
            Entry::Occupied(seen) => *seen.get(),
            Entry::Vacant(entry) => {
                let id = StateId(self.states.len());
                self.states.push(State::FREE);
                self.queue.push_back((id, set));
                *entry.insert(id)
            }
        })
    }

    /// Every schema object applied to a value that `set` applies to, the in-place ones included.
    fn applied(&mut self, mut set: Vec<Node<'r>>) -> Result<Applied<'r>, Refusal> {
        let mut applied = Vec::new();
        let mut count = 0;
        let mut cost = 0_usize;
        let mut longest = 0;
        let (mut patterns, mut key_patterns) = (0_usize, 0_usize);
        while let Some(node) = set.pop() {
            count += 1;
            let facts = *self
                .facts
                .entry(node.id())
                .or_insert_with(|| Facts::of(node.schema));
            cost = cost.saturating_add(facts.weight);
            longest = longest.max(facts.longest);
            patterns = patterns.saturating_add(facts.patterns);
            key_patterns = key_patterns.saturating_add(facts.key_patterns);
            self.charge(1)?;
            let Some(object) = node.object() else {
                continue;
            };
            for keyword in ["$dynamicRef", "$recursiveRef"] {
                if object.contains_key(keyword) {
                    return Err(Refusal::Unsupported(keyword));
                }
            }
            if let Some(reference) = object.get("$ref").and_then(Json::as_str) {
                let (schema, resolver, draft) = node
                    .resolver
                    .lookup(reference)
                    .map_err(unresolved)?
                    .into_inner();
                set.push(Node {
                    schema,
                    resolver,
                    draft,
                });
            }
            let lists = ["allOf", "anyOf", "oneOf"]
                .into_iter()
                .filter_map(|keyword| object.get(keyword)?.as_array())
                .flatten();
            let single = ["not", "if", "then", "else"]
                .into_iter()
                .filter_map(|keyword| object.get(keyword));
            let maps = ["dependentSchemas", "dependencies"]
                .into_iter()
                .filter_map(|keyword| object.get(keyword)?.as_object())
                .flat_map(Map::values)
                .filter(|value| !value.is_array());
            for schema in lists.chain(single).chain(maps) {
                if count + set.len() >= MAX_APPLICATIONS {
                    return Err(Refusal::TooComplex);
                }
                set.push(node.child(schema)?);
            }
            if count + set.len() > MAX_APPLICATIONS {
                return Err(Refusal::TooComplex);
            }
            applied.push(node);
        }
        Ok(Applied {
            nodes: applied,
            cost: cost.max(1),
            longest,
            patterns,
            key_patterns,
        })
    }

    /// Queues what applies to the members of an object the schemas of `applied` apply to.
    fn members(&mut self, applied: &[Node<'r>]) -> Result<Members, Refusal> {
        let mut named: BTreeMap<&str, Vec<Node<'r>>> = BTreeMap::new();
        let mut defaults = Vec::new();
        // Apply to members whatever their names; `patternProperties` is assumed to match all
        let mut any = Vec::new();
        let mut other = Vec::new();
        let mut keys = Vec::new();
        for node in applied {
            let Some(object) = node.object() else {
                continue;
            };
            if let Some(properties) = object.get("properties").and_then(Json::as_object) {
                for (name, schema) in properties {
                    self.charge(1)?;
                    named.entry(name).or_default().push(node.child(schema)?);
                }
            }
            if let Some(patterns) = object.get("patternProperties").and_then(Json::as_object) {
                for schema in patterns.values() {
                    any.push(node.child(schema)?);
                }
            }
            if let Some(schema) = object.get("unevaluatedProperties") {
                any.push(node.child(schema)?);
            }
            if let Some(schema) = object.get("additionalProperties") {
                let additional = node.child(schema)?;
                other.push(additional.clone());
                defaults.push((object.get("properties"), additional));
            }
            if let Some(schema) = object.get("propertyNames") {
                keys.push(node.child(schema)?);
            }
        }
        for (properties, additional) in &defaults {
            self.charge(named.len())?;
            for (name, set) in &mut named {
                if properties.and_then(|p| p.get(*name)).is_none() {
                    set.push(additional.clone());
                }
            }
        }
        let keys = if keys.is_empty() {
            None
        } else {
            Some(self.visit(keys)?)
        };
        let mut states = BTreeMap::new();
        for (name, mut set) in named {
            set.extend(any.iter().cloned());
            let state = self.visit(set)?;
            let name = self.names.entry(name).or_insert_with(|| name.into());
            states.insert(Arc::clone(name), state);
        }
        other.extend(any);
        Ok(Members {
            named: states,
            other: self.visit(other)?,
            keys,
        })
    }

    /// Queues what applies to the items of an array the schemas of `applied` apply to.
    fn items(&mut self, applied: &[Node<'r>]) -> Result<Vec<StateId>, Refusal> {
        let mut tuples = Vec::new();
        let mut any = Vec::new();
        for node in applied {
            let Some(object) = node.object() else {
                continue;
            };
            let items = object.get("items");
            // `prefixItems`, or the older `items` array with `additionalItems`
            let (prefix, rest) = items.and_then(Json::as_array).map_or_else(
                || (object.get("prefixItems").and_then(Json::as_array), items),
                |prefix| (Some(prefix), object.get("additionalItems")),
            );
            let rest = rest.map(|schema| node.child(schema)).transpose()?;
            let prefix = prefix
                .into_iter()
                .flatten()
                .map(|schema| node.child(schema))
                .collect::<Result<Vec<_>, _>>()?;
            tuples.push((prefix, rest));
            for keyword in ["contains", "unevaluatedItems"] {
                if let Some(schema) = object.get(keyword) {
                    any.push(node.child(schema)?);
                }
            }
        }
        let longest = tuples
            .iter()
            .map(|(p, _)| p.len())
            .max()
            .unwrap_or_default();
        let mut states = Vec::new();
        // One past the longest tuple stands for every later item
        for index in 0..=longest {
            self.charge(tuples.len())?;
            let mut set: Vec<Node<'r>> = tuples
                .iter()
                .filter_map(|(prefix, rest)| prefix.get(index).or(rest.as_ref()))
                .cloned()
                .collect();
            set.extend(any.iter().cloned());
            states.push(self.visit(set)?);
        }
        Ok(states)
    }
}

/// Refuses `schema`, the document at `uri`, if validating one value against it can cost too much,
/// and reports the cost of each state otherwise.
pub(super) fn check(
    schema: &Json,
    uri: &str,
    retriever: impl Retrieve + 'static,
) -> Result<CostModel, Refusal> {
    let draft = Draft::default().detect(schema);
    let registry = Registry::new()
        .draft(draft)
        .retriever(std::sync::Arc::new(retriever) as std::sync::Arc<dyn Retrieve>)
        .add(uri, draft.create_resource(schema.clone()))
        .and_then(jsonschema::RegistryBuilder::prepare)
        .map_err(unresolved)?;
    let base = referencing::uri::from_str(uri).map_err(unresolved)?;
    let (schema, resolver, draft) = registry
        .resolver(base)
        .lookup("")
        .map_err(unresolved)?
        .into_inner();
    let mut walk = Walk::new();
    let root = walk.visit(vec![Node {
        schema,
        resolver,
        draft,
    }])?;
    while let Some((id, set)) = walk.queue.pop_front() {
        let applied = walk.applied(set)?;
        let members = walk.members(&applied.nodes)?;
        let items = walk.items(&applied.nodes)?;
        if let Some(state) = walk.states.get_mut(id.0) {
            *state = State {
                cost: applied.cost,
                longest: applied.longest,
                patterns: applied.patterns,
                key_patterns: applied.key_patterns,
                named: members.named,
                other: members.other,
                items,
                keys: members.keys,
            };
        }
    }
    Ok(CostModel {
        states: walk.states,
        root,
    })
}
