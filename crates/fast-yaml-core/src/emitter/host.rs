//! The one walk from a host object graph (Python, JavaScript) to a [`DumpDocument`].
//!
//! The host only classifies objects and lists their children. This module owns the stack, the
//! depth limit, the collision checks and the handling of cycles, so every binding behaves the
//! same. The walk keeps its own stack, so host stack size does not bound nesting.

use super::graph::{DumpDocument, DumpNode};
use crate::limits::{DumpBudget, LimitKind, MaxDepth};
use crate::value::{Mapping, Set, Value};

/// Why an object graph cannot be written as YAML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DumpError {
    /// A dump limit was exceeded.
    #[error("cannot serialize to YAML: {0}")]
    Limit(LimitKind),
    /// Two mapping keys convert to the same YAML key.
    #[error("cannot serialize to YAML: two mapping keys are the same YAML key")]
    DuplicateKey,
    /// Two set members convert to the same YAML value.
    #[error("cannot serialize to YAML: two set members are the same YAML value")]
    DuplicateSetMember,
    /// A cycle runs through a mapping key or set member, which an alias cannot express.
    #[error("cannot serialize to YAML: a cycle runs through a mapping key or set member")]
    CyclicKey,
    /// The same iterator object was reached twice; it yields its items only once.
    #[error("cannot serialize to YAML: an iterator is referenced twice and can be read only once")]
    ConsumedIterator,
}

/// A failed walk: either the walk itself refused, or the host raised.
#[derive(Debug)]
pub enum Failure<E> {
    /// Refused by a dump rule.
    Dump(DumpError),
    /// Raised by the host, for example by a Python `__iter__`.
    Host(E),
}

impl<E> From<DumpError> for Failure<E> {
    fn from(error: DumpError) -> Self {
        Self::Dump(error)
    }
}

impl<E> From<LimitKind> for Failure<E> {
    fn from(kind: LimitKind) -> Self {
        Self::Dump(DumpError::Limit(kind))
    }
}

/// The YAML collection a host container becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostShape {
    /// A sequence; its children are the items.
    Sequence,
    /// A mapping; its children alternate key, value.
    Mapping,
    /// A `!!set`; its children are the members.
    Set,
}

/// What a host object turned out to be.
#[derive(Debug)]
pub enum Step<C> {
    /// A leaf; it must not be a collection.
    Scalar(Value),
    /// A container, whose children are listed by [`HostWalker::children`].
    Container(HostShape, C),
}

/// Identity tracking of the containers open on the walk's stack, used once a cycle is suspected.
pub trait HostTracker<K> {
    /// The host's error type.
    type Error;

    /// Returns the depth at which `container` is already open, else records it as open one
    /// level below the last one.
    ///
    /// # Errors
    ///
    /// Returns a host error.
    fn enter(&mut self, key: &K) -> Result<Option<usize>, Self::Error>;

    /// Forgets the container recorded last.
    ///
    /// # Errors
    ///
    /// Returns a host error.
    fn leave(&mut self) -> Result<(), Self::Error>;
}

/// The host side of [`walk_host`].
///
/// Implementors charge the [`DumpBudget`] for scalar text in [`classify`](Self::classify) and
/// for nodes in [`children`](Self::children), before storing them. An object reached twice is
/// listed twice, so an implementor whose listing consumes something (an iterator) must refuse to
/// read it again with [`DumpError::ConsumedIterator`], or the second listing loses its items.
pub trait HostWalker {
    /// A host object.
    type Item: Clone;
    /// A classified container, not yet listed.
    type Container;
    /// What identifies a container object, kept while it is open.
    type Key;
    /// The host's error type.
    type Error;
    /// Identity tracking for cycle detection.
    type Tracker: HostTracker<Self::Key, Error = Self::Error>;

    /// Converts a scalar, or names the shape of a container.
    ///
    /// # Errors
    ///
    /// Fails for an unserializable object or an exceeded budget.
    fn classify(
        &mut self,
        item: Self::Item,
        budget: &mut DumpBudget,
    ) -> Result<Step<Self::Container>, Failure<Self::Error>>;

    /// Lists the children of a container.
    ///
    /// # Errors
    ///
    /// Fails when listing raises or exceeds the budget.
    fn children(
        &mut self,
        container: Self::Container,
        budget: &mut DumpBudget,
    ) -> Result<Vec<Self::Item>, Failure<Self::Error>>;

    /// The identity of a container, which must stay valid while the key is alive.
    fn key(&self, container: &Self::Container) -> Self::Key;

    /// Returns a fresh tracker.
    ///
    /// # Errors
    ///
    /// Returns a host error.
    fn tracker(&mut self) -> Result<Self::Tracker, Self::Error>;

    /// Converts a refusal of the walk into the host's error.
    fn dump_error(error: DumpError) -> Self::Error;
}

/// Converts the object graph under `root`, charging `budget`.
///
/// Acyclic input pays nothing for cycle detection. Only when a limit is hit are the open
/// containers compared by identity: if one of them repeats, the walk is cut back to the first
/// repetition, which becomes an anchor and an alias, and continues tracking identity. Cutting
/// a cycle lists no object again. A shared object that is not part of a cycle is listed at every
/// reference, see [`HostWalker`] for one-shot iterators.
///
/// # Errors
///
/// Returns the host's error, or its conversion of a [`DumpError`]: a limit, colliding keys or
/// set members, or a cycle through a key or set member.
pub fn walk_host<W: HostWalker>(
    walker: &mut W,
    root: W::Item,
    budget: &mut DumpBudget,
) -> Result<DumpDocument, W::Error> {
    Walk {
        walker,
        budget,
        stack: Vec::new(),
        tracker: None,
        anchors: 0,
    }
    .run(root)
    .map(DumpDocument::from_node)
    .map_err(|failure| match failure {
        Failure::Dump(error) => W::dump_error(error),
        Failure::Host(error) => error,
    })
}

/// A container whose children are still being converted.
struct Open<I, K> {
    key: K,
    /// The budget before this container was listed.
    budget: DumpBudget,
    shape: HostShape,
    children: std::vec::IntoIter<I>,
    done: Vec<Value>,
    /// Children that are graph nodes, by position in `done`, which holds a placeholder there.
    links: Vec<(usize, DumpNode)>,
    /// Set when this container is, or is inside, a mapping key or set member.
    in_key_context: bool,
    anchor: usize,
}

impl<I, K> Open<I, K> {
    /// Whether the next child is a mapping key or a set member.
    const fn next_is_key(&self) -> bool {
        match self.shape {
            HostShape::Sequence => false,
            HostShape::Mapping => self.done.len().is_multiple_of(2),
            HostShape::Set => true,
        }
    }

    fn accept(&mut self, node: DumpNode) {
        match node {
            DumpNode::Value(value) => self.done.push(value),
            graph => {
                self.links.push((self.done.len(), graph));
                self.done.push(Value::Null);
            }
        }
    }

    fn finish(self) -> Result<DumpNode, DumpError> {
        let is_tree = self.anchor == 0 && self.links.is_empty();
        match self.shape {
            HostShape::Sequence => Ok(if is_tree {
                DumpNode::Value(Value::Sequence(self.done))
            } else {
                let mut items: Vec<DumpNode> = self.done.into_iter().map(DumpNode::Value).collect();
                for (position, node) in self.links {
                    items[position] = node;
                }
                DumpNode::Sequence {
                    anchor: self.anchor,
                    items,
                }
            }),
            HostShape::Mapping => {
                let mut map = Mapping::with_capacity(self.done.len() / 2);
                let mut pairs = self.done.into_iter();
                while let (Some(key), Some(value)) = (pairs.next(), pairs.next()) {
                    if map.insert(key, value).is_some() {
                        return Err(DumpError::DuplicateKey);
                    }
                }
                if is_tree {
                    return Ok(DumpNode::Value(Value::Mapping(map)));
                }
                let mut entries: Vec<(Value, DumpNode)> = map
                    .into_iter()
                    .map(|(key, value)| (key, DumpNode::Value(value)))
                    .collect();
                for (position, node) in self.links {
                    entries[position / 2].1 = node;
                }
                Ok(DumpNode::Mapping {
                    anchor: self.anchor,
                    entries,
                })
            }
            // A set is never the target of an alias: every back-edge to it starts in a member.
            HostShape::Set => {
                let mut set = Set::new();
                for member in self.done {
                    if !set.insert(member) {
                        return Err(DumpError::DuplicateSetMember);
                    }
                }
                Ok(DumpNode::Value(Value::Set(set)))
            }
        }
    }
}

/// The state of one walk.
struct Walk<'w, W: HostWalker> {
    walker: &'w mut W,
    budget: &'w mut DumpBudget,
    stack: Vec<Open<W::Item, W::Key>>,
    /// Set once a repeated container was found.
    tracker: Option<W::Tracker>,
    anchors: usize,
}

/// A container that was classified but is not on the stack yet.
struct Pending<K> {
    key: K,
    in_key_context: bool,
    budget: DumpBudget,
}

impl<W: HostWalker> Walk<'_, W> {
    fn run(mut self, root: W::Item) -> Result<DumpNode, Failure<W::Error>> {
        let mut next = Some(root);
        loop {
            let finished = match next.take() {
                Some(item) => self.visit(item)?,
                None => None,
            };
            if let Some(node) = finished {
                match self.stack.last_mut() {
                    Some(parent) => parent.accept(node),
                    None => return Ok(node),
                }
            }
            let Some(top) = self.stack.last_mut() else {
                // Unreachable: a finished root returned above, and a container is on the stack.
                return Ok(DumpNode::Value(Value::Null));
            };
            next = top.children.next();
            if next.is_none()
                && let Some(closed) = self.stack.pop()
            {
                if let Some(tracker) = &mut self.tracker {
                    tracker.leave().map_err(Failure::Host)?;
                }
                let node = closed.finish()?;
                match self.stack.last_mut() {
                    Some(parent) => parent.accept(node),
                    None => return Ok(node),
                }
            }
        }
    }

    /// Converts `item`: returns a finished node, or `None` after opening a container.
    fn visit(&mut self, item: W::Item) -> Result<Option<DumpNode>, Failure<W::Error>> {
        let (shape, container) = match self.walker.classify(item, self.budget) {
            Ok(Step::Scalar(value)) => return Ok(Some(DumpNode::Value(value))),
            Ok(Step::Container(shape, container)) => (shape, container),
            Err(failure) => return self.cut_cycle(failure, None).map(Some),
        };
        let pending = Pending {
            key: self.walker.key(&container),
            in_key_context: self
                .stack
                .last()
                .is_some_and(|top| top.in_key_context || top.next_is_key()),
            budget: *self.budget,
        };
        if let Some(tracker) = &mut self.tracker
            && let Some(target) = tracker.enter(&pending.key).map_err(Failure::Host)?
        {
            return self.alias(target, pending.in_key_context).map(Some);
        }
        let listed = MaxDepth::DEFAULT
            .descend(self.stack.len())
            .map_err(Failure::from)
            .and_then(|_| self.walker.children(container, self.budget));
        match listed {
            Ok(children) => {
                self.stack.push(Open {
                    key: pending.key,
                    budget: pending.budget,
                    shape,
                    done: Vec::with_capacity(children.len()),
                    children: children.into_iter(),
                    links: Vec::new(),
                    in_key_context: pending.in_key_context,
                    anchor: 0,
                });
                Ok(None)
            }
            Err(failure) => self.cut_cycle(failure, Some(&pending)).map(Some),
        }
    }

    /// The alias for a back-edge to the open container at depth `target`.
    fn alias(
        &mut self,
        target: usize,
        in_key_context: bool,
    ) -> Result<DumpNode, Failure<W::Error>> {
        let Some(open) = self.stack.get_mut(target).filter(|_| !in_key_context) else {
            return Err(DumpError::CyclicKey.into());
        };
        if open.anchor == 0 {
            self.anchors += 1;
            open.anchor = self.anchors;
        }
        Ok(DumpNode::Alias(open.anchor))
    }

    /// Turns a limit into an alias when an open container repeats: drops everything from the
    /// first repetition on, with its charges, and starts tracking identity.
    ///
    /// Returns `failure` when tracking is already on, or nothing repeats.
    fn cut_cycle(
        &mut self,
        failure: Failure<W::Error>,
        pending: Option<&Pending<W::Key>>,
    ) -> Result<DumpNode, Failure<W::Error>> {
        let is_limit = matches!(
            failure,
            Failure::Dump(DumpError::Limit(
                LimitKind::Depth(_) | LimitKind::DumpNodes(_) | LimitKind::OutputBytes(_)
            ))
        );
        if !is_limit || self.tracker.is_some() {
            return Err(failure);
        }
        let mut tracker = self.walker.tracker().map_err(Failure::Host)?;
        let open = self
            .stack
            .iter()
            .map(|open| (&open.key, open.in_key_context, open.budget));
        let last = pending.map(|pending| (&pending.key, pending.in_key_context, pending.budget));
        let mut repeat = None;
        for (depth, (key, in_key_context, budget)) in open.chain(last).enumerate() {
            if let Some(target) = tracker.enter(key).map_err(Failure::Host)? {
                repeat = Some((depth, target, in_key_context, budget));
                break;
            }
        }
        let Some((depth, target, in_key_context, budget)) = repeat else {
            return Err(failure);
        };
        self.stack.truncate(depth);
        *self.budget = budget;
        self.tracker = Some(tracker);
        self.alias(target, in_key_context)
    }
}
