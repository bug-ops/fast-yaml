//! A static bound on what validating one value against a schema can cost.
//!
//! The validator evaluates every subschema that applies to a value, however often it was
//! reached, so a short chain of `$ref` and combinators, or a recursion that branches, costs
//! exponential time. This walks the sets of schemas that can apply to one value, whatever the
//! instance, and refuses a schema when a set or the walk grows past a limit. References are
//! resolved by the resolver the validator uses.

use std::collections::{BTreeMap, HashSet, VecDeque};

use jsonschema::{Draft, Registry, Retrieve};
use referencing::Resolver;
use serde_json::{Map, Value as Json};

/// Most subschema applications to one value.
const MAX_APPLICATIONS: usize = 10_000;
/// Most applications the whole walk may look at.
const MAX_WALK: usize = 1_000_000;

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

/// The walk over the sets of schemas that apply to one value.
#[derive(Default)]
struct Walk<'r> {
    seen: HashSet<Vec<usize>>,
    queue: VecDeque<Vec<Node<'r>>>,
    spent: usize,
}

impl<'r> Walk<'r> {
    const fn charge(&mut self, amount: usize) -> Result<(), Refusal> {
        self.spent = self.spent.saturating_add(amount);
        if self.spent > MAX_WALK {
            return Err(Refusal::TooComplex);
        }
        Ok(())
    }

    fn visit(&mut self, set: Vec<Node<'r>>) -> Result<(), Refusal> {
        if set.is_empty() {
            return Ok(());
        }
        self.charge(set.len())?;
        let mut key: Vec<usize> = set.iter().map(Node::id).collect();
        key.sort_unstable();
        if self.seen.insert(key) {
            self.queue.push_back(set);
        }
        Ok(())
    }

    /// Every schema object applied to a value that `set` applies to, the in-place ones included.
    fn applied(&mut self, mut set: Vec<Node<'r>>) -> Result<Vec<Node<'r>>, Refusal> {
        let mut applied = Vec::new();
        let mut count = 0;
        while let Some(node) = set.pop() {
            count += 1;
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
        Ok(applied)
    }

    /// Queues what applies to the members of an object the schemas of `applied` apply to.
    fn members(&mut self, applied: &[Node<'r>]) -> Result<(), Refusal> {
        let mut named: BTreeMap<&str, Vec<Node<'r>>> = BTreeMap::new();
        let mut defaults = Vec::new();
        // Apply to members whatever their names; `patternProperties` is assumed to match all
        let mut any = Vec::new();
        let mut other = Vec::new();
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
                let key = node.child(schema)?;
                self.visit(vec![key])?;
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
        for mut set in named.into_values() {
            set.extend(any.iter().cloned());
            self.visit(set)?;
        }
        other.extend(any);
        self.visit(other)
    }

    /// Queues what applies to the items of an array the schemas of `applied` apply to.
    fn items(&mut self, applied: &[Node<'r>]) -> Result<(), Refusal> {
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
        // One past the longest tuple stands for every later item
        for index in 0..=longest {
            self.charge(tuples.len())?;
            let mut set: Vec<Node<'r>> = tuples
                .iter()
                .filter_map(|(prefix, rest)| prefix.get(index).or(rest.as_ref()))
                .cloned()
                .collect();
            set.extend(any.iter().cloned());
            self.visit(set)?;
        }
        Ok(())
    }
}

/// Refuses `schema`, the document at `uri`, if validating against it can cost too much.
pub(super) fn check(
    schema: &Json,
    uri: &str,
    retriever: impl Retrieve + 'static,
) -> Result<(), Refusal> {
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
    let mut walk = Walk::default();
    walk.visit(vec![Node {
        schema,
        resolver,
        draft,
    }])?;
    while let Some(set) = walk.queue.pop_front() {
        let applied = walk.applied(set)?;
        walk.members(&applied)?;
        walk.items(&applied)?;
    }
    Ok(())
}
