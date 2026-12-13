//! The result of walking a host object graph: a tree, or a graph holding anchors and aliases.

use super::walk::View;
use crate::value::{Value, key_order};

/// A node of a document that needs anchors.
///
/// Alias-free subtrees collapse into [`Value`](Self::Value). Mapping keys and set members are
/// always plain values: a cycle running through one is rejected by the walker. An anchor of `0`
/// means the collection is not the target of any alias.
#[derive(Debug)]
pub enum DumpNode {
    Value(Value),
    Sequence {
        anchor: usize,
        items: Vec<Self>,
    },
    Mapping {
        anchor: usize,
        entries: Vec<(Value, Self)>,
    },
    Alias(usize),
}

#[derive(Debug)]
pub enum Repr {
    Tree(Value),
    Graph(DumpNode),
}

/// One converted host document, ready to be emitted.
///
/// Built by [`walk_host`](super::walk_host). Cyclic input becomes anchors and aliases, which
/// [`Value`] cannot express.
#[derive(Debug)]
pub struct DumpDocument(pub(super) Repr);

impl DumpDocument {
    pub(super) fn from_node(node: DumpNode) -> Self {
        Self(match node {
            DumpNode::Value(value) => Repr::Tree(value),
            graph => Repr::Graph(graph),
        })
    }

    pub(super) const fn view(&self) -> View<'_> {
        match &self.0 {
            Repr::Tree(value) => View::Value(value),
            Repr::Graph(node) => View::Node(node),
        }
    }

    /// Orders every mapping and set by key, as [`Value::sort_keys`] does.
    ///
    /// An alias points at one of its ancestors, so sorting never moves it before its anchor.
    pub fn sort_keys(&mut self) {
        let root = match &mut self.0 {
            Repr::Tree(value) => return value.sort_keys(),
            Repr::Graph(node) => node,
        };
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            match node {
                DumpNode::Value(value) => value.sort_keys(),
                DumpNode::Sequence { items, .. } => pending.extend(items.iter_mut()),
                DumpNode::Mapping { entries, .. } => {
                    for (key, _) in entries.iter_mut() {
                        key.sort_keys();
                    }
                    entries.sort_by(|(left, _), (right, _)| key_order(left, right));
                    pending.extend(entries.iter_mut().map(|(_, value)| value));
                }
                DumpNode::Alias(_) => {}
            }
        }
    }

    /// A rough size of the YAML this document emits, to refuse oversized output before
    /// emitting it.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_core::{DumpBudget, Emitter, EmitterConfig};
    /// # use fast_yaml_core::{DumpError, HostShape, HostTracker, HostWalker, Step, Value, walk_host};
    /// # struct Leaf;
    /// # struct Never;
    /// # impl HostTracker<()> for Never {
    /// #     type Error = DumpError;
    /// #     fn enter(&mut self, (): &()) -> Result<Option<usize>, DumpError> { Ok(None) }
    /// #     fn leave(&mut self) -> Result<(), DumpError> { Ok(()) }
    /// # }
    /// # impl HostWalker for Leaf {
    /// #     type Item = i64;
    /// #     type Container = ();
    /// #     type Key = ();
    /// #     type Error = DumpError;
    /// #     type Tracker = Never;
    /// #     fn classify(&mut self, item: i64, _: &mut DumpBudget) -> Result<Step<()>, fast_yaml_core::Failure<DumpError>> { Ok(Step::Scalar(Value::Int(item))) }
    /// #     fn children(&mut self, (): (), _: &mut DumpBudget) -> Result<Vec<i64>, fast_yaml_core::Failure<DumpError>> { Ok(Vec::new()) }
    /// #     fn key(&self, (): &()) {}
    /// #     fn tracker(&mut self) -> Result<Never, DumpError> { Ok(Never) }
    /// #     fn dump_error(error: DumpError) -> DumpError { error }
    /// # }
    /// let document = walk_host(&mut Leaf, 7, &mut DumpBudget::default())?;
    /// assert!(document.estimated_yaml_len() >= 1);
    /// assert_eq!(Emitter::emit_document_str(&document, &EmitterConfig::new())?, "7\n");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn estimated_yaml_len(&self) -> usize {
        let mut total = 0usize;
        let mut values = Vec::new();
        let mut nodes = Vec::new();
        match &self.0 {
            Repr::Tree(value) => values.push(value),
            Repr::Graph(node) => nodes.push(node),
        }
        while let Some(node) = nodes.pop() {
            match node {
                DumpNode::Value(value) => values.push(value),
                DumpNode::Sequence { items, .. } => {
                    total = total.saturating_add(items.len().saturating_mul(3));
                    nodes.extend(items);
                }
                DumpNode::Mapping { entries, .. } => {
                    total = total.saturating_add(entries.len().saturating_mul(10));
                    for (key, value) in entries {
                        values.push(key);
                        nodes.push(value);
                    }
                }
                DumpNode::Alias(_) => total = total.saturating_add(12),
            }
        }
        while let Some(value) = values.pop() {
            let own = match value {
                Value::Null => 4,
                Value::Bool(_) => 5,
                Value::Int(_) => 12,
                Value::BigInt(big) => big.canonical().len(),
                Value::Float(_) => 20,
                Value::String(s) => s.len().saturating_add(2),
                Value::Sequence(items) => {
                    values.extend(items);
                    items.len().saturating_mul(3)
                }
                Value::Mapping(map) => {
                    for (key, value) in map {
                        values.push(key);
                        values.push(value);
                    }
                    map.len().saturating_mul(10)
                }
                Value::Set(set) => {
                    values.extend(set);
                    set.len().saturating_mul(3)
                }
            };
            total = total.saturating_add(own);
        }
        total
    }
}
