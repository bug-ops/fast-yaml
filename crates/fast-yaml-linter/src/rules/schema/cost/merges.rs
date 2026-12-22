//! The charge for the member names that `allOf` branches combine, made once per file.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use referencing::{List, Uri};
use serde_json::Value as Json;

use super::{
    Edge, INLINE_NAME_BYTES, MAX_WALK, Node, Refusal, for_each_held, for_each_in_place,
    referenced_node, unresolved,
};

/// Margin on the count.
const COPIES: usize = 2;

/// What is charged for combining names.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct Merges {
    /// Names compared with a name of the merged list.
    pub(in super::super) comparisons: usize,
    /// Bytes of names those comparisons can read.
    pub(in super::super) bytes: usize,
}

/// The names `schema` adds to a merge: those of its `properties` and `required`.
fn names(schema: &Json) -> impl Iterator<Item = &str> {
    let properties = schema.get("properties").and_then(Json::as_object);
    let required = schema.get("required").and_then(Json::as_array);
    properties
        .into_iter()
        .flat_map(|properties| properties.keys().map(String::as_str))
        .chain(required.into_iter().flatten().filter_map(Json::as_str))
}

/// How many names one subschema adds to a merge, and the bytes of those longer than
/// [`INLINE_NAME_BYTES`], which a comparison reads whole.
#[derive(Debug, Default, Clone, Copy)]
struct Added {
    names: usize,
    bytes: usize,
}

impl Added {
    fn of(schema: &Json) -> Self {
        names(schema).fold(Self::default(), |sum, name| Self {
            names: sum.names + 1,
            bytes: if name.len() > INLINE_NAME_BYTES {
                sum.bytes + name.len()
            } else {
                sum.bytes
            },
        })
    }

    const fn plus(self, other: Self) -> Self {
        Self {
            names: self.names.saturating_add(other.names),
            bytes: self.bytes.saturating_add(other.bytes),
        }
    }
}

/// Where a subschema is counted.
#[derive(PartialEq, Eq, Hash)]
enum Location {
    Root,
    /// Held by, or applied in place from, the subschema counted at a location.
    Below(usize, usize),
    /// The target of a `$ref`, by the URI it names.
    Referenced(Arc<Uri<String>>),
}

/// A step of the depth-first walk.
enum Step<'r> {
    Enter(Node<'r>, Location),
    Leave(usize),
}

/// The walk that sums the charge.
#[derive(Default)]
struct Merging {
    locations: HashMap<Location, usize>,
    seen: HashSet<(usize, usize, List<Uri<String>>)>,
    /// [`Added`] of each subschema merged so far.
    added: HashMap<usize, Added>,
    spent: usize,
    merges: Merges,
}

impl Merging {
    const fn charge(&mut self, amount: usize) -> Result<(), Refusal> {
        self.spent = self.spent.saturating_add(amount);
        if self.spent > MAX_WALK {
            return Err(Refusal::TooLarge);
        }
        Ok(())
    }

    /// Adds the merge of the `allOf` of `node`: each name of a branch, those its `$ref` chain
    /// adds included, is compared with at most the distinct names of the branches up to it.
    fn add<'r>(&mut self, node: &Node<'r>, branches: &'r [Json]) -> Result<(), Refusal> {
        let mut counted = HashSet::new();
        let mut distinct = HashSet::new();
        for branch in branches {
            let mut next = Some(node.child(branch)?);
            let mut chain = HashSet::new();
            let mut added = Added::default();
            while let Some(current) = next
                && chain.insert(current.id())
            {
                self.charge(1)?;
                let own = *self
                    .added
                    .entry(current.id())
                    .or_insert_with(|| Added::of(current.schema));
                added = added.plus(own);
                if counted.insert(current.id()) {
                    self.charge(own.names)?;
                    distinct.extend(names(current.schema));
                }
                next = referenced_node(&current)?;
            }
            let compared = distinct.len().saturating_mul(COPIES);
            self.merges.comparisons = self
                .merges
                .comparisons
                .saturating_add(added.names.saturating_mul(compared));
            self.merges.bytes = self
                .merges
                .bytes
                .saturating_add(added.bytes.saturating_mul(compared));
        }
        Ok(())
    }
}

/// The URI the `$ref` of `node` names.
fn referenced_uri(node: &Node<'_>) -> Result<Location, Refusal> {
    let reference = node.schema.get("$ref").and_then(Json::as_str);
    node.resolver
        .resolve_uri(
            &node.resolver.base_uri().borrow(),
            reference.unwrap_or_default(),
        )
        .map(Location::Referenced)
        .map_err(unresolved)
}

/// The charge for every `allOf` reachable from `root`. A cycle is followed once.
pub(super) fn of<'r>(root: Node<'r>) -> Result<Merges, Refusal> {
    let mut walk = Merging::default();
    let mut path = HashSet::new();
    let mut steps = vec![Step::Enter(root, Location::Root)];
    while let Some(step) = steps.pop() {
        let (node, location) = match step {
            Step::Enter(node, location) => (node, location),
            Step::Leave(id) => {
                path.remove(&id);
                continue;
            }
        };
        let Some(object) = node.object() else {
            continue;
        };
        let id = node.id();
        if path.contains(&id) {
            continue;
        }
        let next = walk.locations.len();
        let location = *walk.locations.entry(location).or_insert(next);
        if !walk
            .seen
            .insert((id, location, node.resolver.dynamic_scope()))
        {
            continue;
        }
        walk.charge(1)?;
        path.insert(id);
        steps.push(Step::Leave(id));
        if let Some(branches) = object.get("allOf").and_then(Json::as_array)
            && branches.len() > 1
        {
            walk.add(&node, branches)?;
        }
        let mut push = |child: Node<'r>, location| steps.push(Step::Enter(child, location));
        for_each_in_place(&node, |child, edge| {
            let location = if edge == Edge::Reference {
                referenced_uri(&node)?
            } else {
                Location::Below(location, child.id())
            };
            push(child, location);
            Ok(())
        })?;
        for_each_held(&node, |child| {
            let location = Location::Below(location, child.id());
            push(child, location);
        })?;
    }
    Ok(walk.merges)
}
