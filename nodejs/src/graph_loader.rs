//! The JavaScript host of [`fast_yaml_core::host_load`]: every load builds the object graph
//! directly, so each alias is the very object of its anchor and recursive aliases are cycles.

use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::js_object::{complex_key_error, scalar_to_js, set_own};
use fast_yaml_core::events::{EventStream, EventTape, ScalarStyle, Tag, TapeReader};
use fast_yaml_core::host_load::{ContainerKind, HostBuilder, Merge, Pair, load_documents};
use fast_yaml_core::merge::{MergeError, MergeSource, MergeTarget, merge_into};
use fast_yaml_core::{
    DocumentIndex, KeyDomain, KeyError, KeyGuard, NormalizedInput, ParseError, ParseLimits,
    SourcePosition, Value, resolve_scalar,
};
use napi::{Env, bindgen_prelude::*};

/// Why a load failed.
#[derive(Debug)]
pub enum LoadError {
    /// The YAML is invalid, breaks a limit, or has keys that share a property name.
    Parse(ParseError),
    /// A JavaScript value could not be created, or a key is a collection.
    Host(napi::Error),
}

impl LoadError {
    /// The message thrown to JavaScript.
    pub fn message(&self) -> String {
        match self {
            Self::Parse(error) => format!("YAML parse error: {error}"),
            Self::Host(error) => error.to_string(),
        }
    }
}

impl From<ParseError> for LoadError {
    fn from(error: ParseError) -> Self {
        Self::Parse(error)
    }
}

impl From<napi::Error> for LoadError {
    fn from(error: napi::Error) -> Self {
        Self::Host(error)
    }
}

/// Which documents the caller hands to JavaScript.
#[derive(Debug, Clone, Copy)]
pub enum Wanted {
    /// Only the first, so a complex key in a later document is not an error.
    First,
    /// Every document.
    All,
}

/// Loads every document of `input`.
///
/// # Errors
///
/// Returns the first error in document order.
pub fn load_yaml<'env>(
    env: &'env Env,
    input: &str,
    limits: ParseLimits,
    wanted: Wanted,
) -> std::result::Result<Vec<Unknown<'env>>, LoadError> {
    let normalized = NormalizedInput::new(input)?;
    let mut stream = EventStream::new(&normalized, limits).linking_recursive_aliases();
    let mut builder = JsBuilder::new(env);
    let roots = load_documents(&mut builder, &mut stream)?;
    builder.documents(&roots, wanted)
}

/// Loads the documents of the tapes of one stream, like [`load_yaml`] on its text.
///
/// # Errors
///
/// Returns the first error in document order.
pub fn load_tapes(
    env: &Env,
    tapes: Vec<EventTape>,
) -> std::result::Result<Vec<Unknown<'_>>, LoadError> {
    let mut builder = JsBuilder::new(env);
    let roots = load_documents(&mut builder, &mut TapeReader::new(tapes))?;
    builder.documents(&roots, Wanted::All)
}

/// Index of a container in the arena of a [`JsBuilder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct NodeId(usize);

/// A loaded node. Scalars are owned by their handles, so they are freed with the parent that
/// consumed them; only containers live in the arena.
#[derive(Debug, Clone)]
enum Handle {
    Null,
    Bool(bool),
    Int(i64),
    /// A scalar that owns memory, shared with its aliases.
    Shared(Rc<Value>),
    Container(NodeId),
}

impl Handle {
    fn scalar(value: Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(b),
            Value::Int(i) => Self::Int(i),
            other => Self::Shared(Rc::new(other)),
        }
    }

    /// The scalar value, `None` for a container.
    fn value(&self) -> Option<Cow<'_, Value>> {
        Some(match self {
            Self::Null => Cow::Owned(Value::Null),
            Self::Bool(b) => Cow::Owned(Value::Bool(*b)),
            Self::Int(i) => Cow::Owned(Value::Int(*i)),
            Self::Shared(value) => Cow::Borrowed(value),
            Self::Container(_) => return None,
        })
    }

    /// Whether the node can be a property name.
    const fn is_scalar(&self) -> bool {
        !matches!(self, Self::Container(_))
    }
}

/// Keys of one open mapping or set, checked as they arrive.
struct OpenKeys {
    guard: KeyGuard,
    seen: Vec<Handle>,
}

/// What a container is, with what a later `<<` can take from it.
///
/// Containers refer to each other by index, so cycles cost nothing to free.
enum Node<'env> {
    Sequence {
        array: Object<'env>,
        /// The leading container items. A merge fails at the first scalar, so nothing after it
        /// is needed.
        items: Vec<NodeId>,
        has_scalar: bool,
    },
    Mapping {
        object: Object<'env>,
        keys: OpenKeys,
        /// Unique keys with their values, filled when the mapping ends.
        entries: Vec<(Handle, Handle)>,
    },
    Set {
        object: Object<'env>,
        keys: OpenKeys,
    },
}

struct JsBuilder<'env> {
    env: &'env Env,
    nodes: Vec<Node<'env>>,
    /// Containers an alias can reach again, which keep their merge data.
    anchored: HashSet<NodeId>,
    /// The first document with a sequence or mapping as a key. Raised once the whole stream is
    /// read, so a syntax error anywhere in it comes first.
    complex_key: Option<DocumentIndex>,
}

impl<'env> JsBuilder<'env> {
    fn new(env: &'env Env) -> Self {
        Self {
            env,
            nodes: Vec::new(),
            anchored: HashSet::new(),
            complex_key: None,
        }
    }

    fn js(&self, handle: &Handle) -> napi::Result<Unknown<'env>> {
        match handle {
            Handle::Container(id) => match &self.nodes[id.0] {
                Node::Sequence { array: object, .. }
                | Node::Mapping { object, .. }
                | Node::Set { object, .. } => (*object).into_unknown(self.env),
            },
            Handle::Null => scalar_to_js(self.env, &Value::Null),
            Handle::Bool(b) => scalar_to_js(self.env, &Value::Bool(*b)),
            Handle::Int(i) => scalar_to_js(self.env, &Value::Int(*i)),
            Handle::Shared(value) => scalar_to_js(self.env, value),
        }
    }

    /// Frees the merge data of a child whose parent is complete: without an anchor, nothing can
    /// merge it any more. The mappings of a sequence are freed with it, as it may have been the
    /// `<<` value.
    fn release(&mut self, child: &Handle) {
        let &Handle::Container(id) = child else {
            return;
        };
        if self.anchored.contains(&id) {
            return;
        }
        match &mut self.nodes[id.0] {
            Node::Mapping { entries, .. } => *entries = Vec::new(),
            Node::Sequence { items, .. } => {
                for item in std::mem::take(items) {
                    if self.anchored.contains(&item) {
                        continue;
                    }
                    if let Node::Mapping { entries, .. } = &mut self.nodes[item.0] {
                        *entries = Vec::new();
                    }
                }
            }
            Node::Set { .. } => {}
        }
    }

    fn documents(
        &self,
        roots: &[Handle],
        wanted: Wanted,
    ) -> std::result::Result<Vec<Unknown<'env>>, LoadError> {
        let (roots, rejected) = match wanted {
            Wanted::First => (
                &roots[..roots.len().min(1)],
                self.complex_key == Some(DocumentIndex::FIRST),
            ),
            Wanted::All => (roots, self.complex_key.is_some()),
        };
        if rejected {
            return Err(LoadError::Host(complex_key_error()));
        }
        roots
            .iter()
            .map(|root| self.js(root).map_err(LoadError::Host))
            .collect()
    }
}

/// The loader closed or filled a node that is not the container it opened.
fn unexpected_node() -> LoadError {
    LoadError::Host(napi::Error::from_reason(
        "internal error: the loader named a node that is not the container it opened",
    ))
}

/// The value of a key; pairs with other keys are dropped before this is asked.
fn key_value(key: &Handle) -> Cow<'_, Value> {
    key.value()
        .unwrap_or_else(|| unreachable!("pairs with collection keys are dropped"))
}

/// The property name of a key.
fn property_name(key: &Handle) -> String {
    key_value(key)
        .key_text()
        .unwrap_or_else(|| unreachable!("a scalar key has text"))
        .into_owned()
}

/// Why a mapping could not be built.
enum MergeFailure {
    Rejected(MergeError),
    Clash(KeyError),
}

impl From<MergeError> for MergeFailure {
    fn from(error: MergeError) -> Self {
        Self::Rejected(error)
    }
}

/// The pairs of a mapping being closed, in property order.
///
/// Keys that differ in YAML but share a property name are refused, so the name identifies a key.
struct Entries<'n, 'env> {
    nodes: &'n [Node<'env>],
    pairs: Vec<(Handle, Handle)>,
    index: HashMap<String, usize>,
    guard: KeyGuard,
}

impl Entries<'_, '_> {
    fn insert(
        &mut self,
        key: Handle,
        value: Handle,
        replace: bool,
    ) -> std::result::Result<(), MergeFailure> {
        self.guard
            .check(
                &key_value(&key),
                self.pairs.iter().map(|(seen, _)| key_value(seen)),
            )
            .map_err(MergeFailure::Clash)?;
        match self.index.entry(property_name(&key)) {
            Entry::Occupied(at) if replace => self.pairs[*at.get()].1 = value,
            Entry::Occupied(_) => {}
            Entry::Vacant(slot) => {
                slot.insert(self.pairs.len());
                self.pairs.push((key, value));
            }
        }
        Ok(())
    }
}

impl MergeTarget for Entries<'_, '_> {
    type Node = Handle;
    type Error = MergeFailure;
    type Entries = Vec<(Handle, Handle)>;
    type Items = Vec<Handle>;

    fn classify(
        &self,
        node: Handle,
    ) -> std::result::Result<MergeSource<Self::Entries, Self::Items>, MergeFailure> {
        let Handle::Container(id) = node else {
            return Ok(MergeSource::Other);
        };
        Ok(match &self.nodes[id.0] {
            Node::Mapping { entries, .. } => MergeSource::Mapping(entries.clone()),
            Node::Sequence {
                items, has_scalar, ..
            } => MergeSource::Sequence(
                items
                    .iter()
                    .map(|&item| Handle::Container(item))
                    .chain(has_scalar.then_some(Handle::Null))
                    .collect(),
            ),
            Node::Set { .. } => MergeSource::Set,
        })
    }

    fn set_if_absent(
        &mut self,
        key: Handle,
        value: Handle,
    ) -> std::result::Result<(), MergeFailure> {
        self.insert(key, value, false)
    }

    fn set(&mut self, key: Handle, value: Handle) -> std::result::Result<(), MergeFailure> {
        self.insert(key, value, true)
    }
}

const fn open_keys() -> OpenKeys {
    OpenKeys {
        guard: KeyGuard::new(KeyDomain::StringKeys),
        seen: Vec::new(),
    }
}

impl HostBuilder for JsBuilder<'_> {
    type Node = Handle;
    type Error = LoadError;

    // The loader shares a container only to register its anchor or to resolve an alias.
    fn share(&mut self, node: &Handle) -> Handle {
        if let &Handle::Container(id) = node {
            self.anchored.insert(id);
        }
        node.clone()
    }

    fn null(&mut self) -> std::result::Result<Handle, LoadError> {
        Ok(Handle::Null)
    }

    fn scalar(
        &mut self,
        value: &str,
        style: ScalarStyle,
        tag: Option<&Tag<'_>>,
    ) -> std::result::Result<Handle, LoadError> {
        Ok(Handle::scalar(Value::from(resolve_scalar(
            value, style, tag,
        ))))
    }

    fn open(&mut self, kind: ContainerKind) -> std::result::Result<Handle, LoadError> {
        let node = match kind {
            ContainerKind::Sequence => Node::Sequence {
                array: self.env.create_array(0)?.coerce_to_object()?,
                items: Vec::new(),
                has_scalar: false,
            },
            ContainerKind::Mapping => Node::Mapping {
                object: Object::new(self.env)?,
                keys: open_keys(),
                entries: Vec::new(),
            },
            ContainerKind::Set => Node::Set {
                object: Object::new(self.env)?,
                keys: open_keys(),
            },
        };
        self.nodes.push(node);
        Ok(Handle::Container(NodeId(self.nodes.len() - 1)))
    }

    fn check_key(&mut self, _key: &Handle) -> std::result::Result<(), LoadError> {
        // Deferred, see `complex_key`.
        Ok(())
    }

    fn check_pair(
        &mut self,
        mapping: &Handle,
        key: &Handle,
        at: SourcePosition,
        document: DocumentIndex,
    ) -> std::result::Result<(), LoadError> {
        if !key.is_scalar() {
            self.complex_key.get_or_insert(document);
            return Ok(());
        }
        let &Handle::Container(id) = mapping else {
            return Err(unexpected_node());
        };
        let (Node::Mapping { keys, .. } | Node::Set { keys, .. }) = &mut self.nodes[id.0] else {
            return Err(unexpected_node());
        };
        let checked = keys
            .guard
            .check(&key_value(key), keys.seen.iter().map(key_value));
        keys.seen.push(key.clone());
        checked.map_err(|error| {
            LoadError::Parse(ParseError::Key {
                error,
                at,
                document,
            })
        })
    }

    fn close_sequence(
        &mut self,
        sequence: &Handle,
        children: Vec<Handle>,
    ) -> std::result::Result<(), LoadError> {
        let &Handle::Container(id) = sequence else {
            return Err(unexpected_node());
        };
        let values = children
            .iter()
            .map(|child| self.js(child))
            .collect::<napi::Result<Vec<_>>>()?;
        // A sequence inside a sequence is no merge source.
        for child in &children {
            if let &Handle::Container(child_id) = child
                && matches!(self.nodes[child_id.0], Node::Sequence { .. })
            {
                self.release(child);
            }
        }
        let Node::Sequence {
            array,
            items,
            has_scalar,
        } = &mut self.nodes[id.0]
        else {
            return Err(unexpected_node());
        };
        for (index, value) in values.into_iter().enumerate() {
            let index = u32::try_from(index).map_err(|_| {
                napi::Error::from_reason("array too large for JavaScript (max 2^32 elements)")
            })?;
            array.set_element(index, value)?;
        }
        *items = children
            .iter()
            .map_while(|child| match child {
                &Handle::Container(child_id) => Some(child_id),
                _ => None,
            })
            .collect();
        *has_scalar = items.len() < children.len();
        Ok(())
    }

    fn close_mapping(
        &mut self,
        mapping: &Handle,
        merge: Option<Merge<Handle>>,
        pairs: Vec<Pair<Handle>>,
        document: DocumentIndex,
    ) -> std::result::Result<(), LoadError> {
        let &Handle::Container(id) = mapping else {
            return Err(unexpected_node());
        };
        let merge_at = merge.as_ref().map(|merge| merge.at);
        let merge = merge.map(|merge| merge.value);
        let children: Vec<Handle> = pairs
            .iter()
            .map(|pair| &pair.value)
            .chain(merge.as_ref())
            .filter(|child| !child.is_scalar())
            .cloned()
            .collect();
        let explicit: Vec<_> = pairs
            .into_iter()
            .filter(|pair| pair.key.is_scalar())
            .map(|pair| (pair.key, pair.value))
            .collect();
        let mut entries = Entries {
            nodes: &self.nodes,
            pairs: Vec::with_capacity(explicit.len()),
            index: HashMap::with_capacity(explicit.len()),
            guard: KeyGuard::new(KeyDomain::StringKeys),
        };
        merge_into(&mut entries, merge, explicit).map_err(|failure| {
            // Without a `<<` every key was already checked, so a failure comes from the merge.
            let at = merge_at.unwrap_or(SourcePosition::START);
            match failure {
                MergeFailure::Rejected(error) => ParseError::Merge {
                    error,
                    at,
                    document,
                },
                MergeFailure::Clash(error) => ParseError::Key {
                    error: error.through_merge(),
                    at,
                    document,
                },
            }
        })?;

        let merged = entries.pairs;
        let properties = merged
            .iter()
            .map(|(key, value)| Ok((property_name(key), self.js(value)?)))
            .collect::<napi::Result<Vec<_>>>()?;
        for child in &children {
            self.release(child);
        }
        let Node::Mapping {
            object,
            entries,
            keys,
        } = &mut self.nodes[id.0]
        else {
            return Err(unexpected_node());
        };
        for (name, value) in properties {
            set_own(*self.env, object, &name, value)?;
        }
        keys.seen = Vec::new();
        *entries = merged;
        Ok(())
    }

    fn close_set(
        &mut self,
        set: &Handle,
        members: Vec<(Handle, SourcePosition)>,
        _document: DocumentIndex,
    ) -> std::result::Result<(), LoadError> {
        let &Handle::Container(id) = set else {
            return Err(unexpected_node());
        };
        let names: Vec<_> = members
            .iter()
            .filter(|(member, _)| member.is_scalar())
            .map(|(member, _)| property_name(member))
            .collect();
        let Node::Set { object, keys } = &mut self.nodes[id.0] else {
            return Err(unexpected_node());
        };
        keys.seen = Vec::new();
        for name in names {
            set_own(*self.env, object, &name, Null.into_unknown(self.env)?)?;
        }
        Ok(())
    }
}
