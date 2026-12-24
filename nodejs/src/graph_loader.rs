//! The JavaScript host of [`fast_yaml_core::host_load`]: every load builds the object graph
//! directly, so each alias is the very object of its anchor and recursive aliases are cycles.

use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::js_object::{complex_key_error, scalar_to_js, set_own};
use fast_yaml_core::events::{EventStream, EventTape, ScalarStyle, Tag, TapeReader};
use fast_yaml_core::host_load::{HostBuilder, Merge, Pair, load_documents};
use fast_yaml_core::merge::{MergeError, MergeSource, MergeTarget, merge_into};
use fast_yaml_core::{
    DocumentIndex, KeyDomain, KeyError, KeyGuard, NormalizedInput, ParseError, ParseLimits,
    ResolvedScalar, SourcePosition, Value, resolve_scalar,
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
            Self::Host(error) => error.reason.clone(),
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
    mut tapes: TapeReader<impl Iterator<Item = EventTape>>,
) -> std::result::Result<Vec<Unknown<'_>>, LoadError> {
    let mut builder = JsBuilder::new(env);
    let roots = load_documents(&mut builder, &mut tapes)?;
    builder.documents(&roots, Wanted::All)
}

/// Index of a sequence in the arena of a [`JsBuilder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SequenceId(usize);

/// Index of a mapping in the arena of a [`JsBuilder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MappingId(usize);

/// Index of a set in the arena of a [`JsBuilder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SetId(usize);

/// A container, named by its kind, so an index never reaches the arena of another kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Container {
    Sequence(SequenceId),
    Mapping(MappingId),
    Set(SetId),
}

/// The longest string a [`Text`] holds without allocating: what fits beside the length in the
/// size a [`Handle`] already has.
const INLINE_BYTES: usize = 22;

/// The string of a scalar: copied while short, shared with its aliases when long. Most strings of
/// a document are short, and each would otherwise cost an allocation the load can do without.
#[derive(Debug, Clone)]
enum Text {
    Short { len: u8, bytes: [u8; INLINE_BYTES] },
    Long(Rc<str>),
}

impl Text {
    fn new(text: &str) -> Self {
        let mut bytes = [0; INLINE_BYTES];
        match (u8::try_from(text.len()), bytes.get_mut(..text.len())) {
            (Ok(len), Some(slot)) => {
                slot.copy_from_slice(text.as_bytes());
                Self::Short { len, bytes }
            }
            _ => Self::Long(Rc::from(text)),
        }
    }

    fn as_str(&self) -> &str {
        match self {
            Self::Short { len, bytes } => std::str::from_utf8(&bytes[..usize::from(*len)])
                .unwrap_or_else(|_| unreachable!("the bytes were copied from a str")),
            Self::Long(text) => text,
        }
    }
}

/// A loaded node. Scalars are owned by their handles, so they are freed with the parent that
/// consumed them; only containers live in the arena.
#[derive(Debug, Clone)]
enum Handle {
    Null,
    Bool(bool),
    Int(i64),
    /// A string.
    Str(Text),
    /// A float or a big integer, shared with its aliases.
    Shared(Rc<Value>),
    Container(Container),
}

// Every node of a load is held as a handle until its parent closes.
const _: () = assert!(size_of::<Handle>() <= 24);

impl Handle {
    fn scalar(resolved: ResolvedScalar<'_>) -> Self {
        match resolved {
            ResolvedScalar::Null => Self::Null,
            ResolvedScalar::Bool(b) => Self::Bool(b),
            ResolvedScalar::Int(i) => Self::Int(i),
            ResolvedScalar::Str(text) => Self::Str(Text::new(text)),
            other @ (ResolvedScalar::BigInt(_) | ResolvedScalar::Float(_)) => {
                Self::Shared(Rc::new(Value::from(other)))
            }
        }
    }

    /// The scalar value, `None` for a container.
    fn value(&self) -> Option<Cow<'_, Value>> {
        Some(match self {
            Self::Null => Cow::Owned(Value::Null),
            Self::Bool(b) => Cow::Owned(Value::Bool(*b)),
            Self::Int(i) => Cow::Owned(Value::Int(*i)),
            Self::Str(text) => Cow::Owned(Value::String(text.as_str().to_owned())),
            Self::Shared(value) => Cow::Borrowed(value),
            Self::Container(_) => return None,
        })
    }

    /// Whether the node can be a property name.
    const fn is_scalar(&self) -> bool {
        !matches!(self, Self::Container(_))
    }
}

/// The collision check of the keys of one mapping or set.
///
/// String keys alone never collide, so their texts are not copied into [`Value`]s until a key of
/// another type arrives.
enum Collisions {
    StringKeysOnly,
    Mixed(KeyGuard),
}

impl Collisions {
    /// Checks `key` against `prior`, the keys already in the container.
    fn check<'k>(
        &mut self,
        key: &Handle,
        prior: impl Iterator<Item = &'k Handle>,
    ) -> std::result::Result<(), KeyError> {
        let check = |guard: &mut KeyGuard| guard.check(&key_value(key), prior.map(key_value));
        match self {
            Self::StringKeysOnly if matches!(key, Handle::Str(_)) => Ok(()),
            Self::StringKeysOnly => {
                let mut guard = KeyGuard::new(KeyDomain::StringKeys);
                let checked = check(&mut guard);
                *self = Self::Mixed(guard);
                checked
            }
            Self::Mixed(guard) => check(guard),
        }
    }
}

/// Keys of one open mapping or set, checked as they arrive.
struct OpenKeys {
    collisions: Collisions,
    seen: Vec<Handle>,
}

/// A sequence with what a later `<<` can take from it.
///
/// Containers refer to each other by index, so cycles cost nothing to free.
struct Sequence<'env> {
    /// Created with its length when the sequence ends, or empty for an earlier alias to it.
    array: Option<Array<'env>>,
    /// The leading container items. A merge fails at the first scalar, so nothing after it is
    /// needed.
    items: Vec<Container>,
    has_scalar: bool,
}

/// A mapping with what a later `<<` can take from it.
struct Mapping<'env> {
    object: Object<'env>,
    /// Unique keys with their values, filled when the mapping ends.
    entries: Vec<(Handle, Handle)>,
}

/// What fills an open sequence.
struct OpenSequence(SequenceId);

/// What fills an open mapping, with the keys checked so far.
struct OpenMapping {
    id: MappingId,
    keys: OpenKeys,
}

/// What fills an open set, with the members checked so far.
struct OpenSet {
    id: SetId,
    keys: OpenKeys,
}

struct JsBuilder<'env> {
    env: &'env Env,
    sequences: Vec<Sequence<'env>>,
    mappings: Vec<Mapping<'env>>,
    sets: Vec<Object<'env>>,
    /// Emptied key lists of closed containers, reused by the next ones.
    spare_keys: Vec<Vec<Handle>>,
    /// Containers an alias can reach again, which keep their merge data.
    anchored: HashSet<Container>,
    /// The first document with a sequence or mapping as a key. Raised once the whole stream is
    /// read, so a syntax error anywhere in it comes first.
    complex_key: Option<DocumentIndex>,
}

impl<'env> JsBuilder<'env> {
    fn new(env: &'env Env) -> Self {
        Self {
            env,
            sequences: Vec::new(),
            mappings: Vec::new(),
            sets: Vec::new(),
            spare_keys: Vec::new(),
            anchored: HashSet::new(),
            complex_key: None,
        }
    }

    /// The array of a sequence, created with `length` elements when it does not exist yet.
    fn array(&mut self, id: SequenceId, length: u32) -> napi::Result<Array<'env>> {
        let slot = &mut self.sequences[id.0].array;
        Ok(match slot {
            Some(array) => *array,
            None => *slot.insert(self.env.create_array(length)?),
        })
    }

    fn js(&mut self, handle: &Handle) -> napi::Result<Unknown<'env>> {
        self.create_alias_target(handle)?;
        self.existing_js(handle)
    }

    /// Creates the array of a sequence that a recursive alias names before it is closed.
    fn create_alias_target(&mut self, handle: &Handle) -> napi::Result<()> {
        if let &Handle::Container(Container::Sequence(id)) = handle {
            self.array(id, 0)?;
        }
        Ok(())
    }

    /// The value of a handle that [`create_alias_target`](Self::create_alias_target) was called on.
    fn existing_js(&self, handle: &Handle) -> napi::Result<Unknown<'env>> {
        match handle {
            Handle::Container(container) => match *container {
                Container::Sequence(id) => self.sequences[id.0]
                    .array
                    .unwrap_or_else(|| unreachable!("the array was created before the scope"))
                    .into_unknown(self.env),
                Container::Mapping(id) => self.mappings[id.0].object.into_unknown(self.env),
                Container::Set(id) => self.sets[id.0].into_unknown(self.env),
            },
            Handle::Null => scalar_to_js(self.env, &Value::Null),
            Handle::Bool(b) => scalar_to_js(self.env, &Value::Bool(*b)),
            Handle::Int(i) => scalar_to_js(self.env, &Value::Int(*i)),
            Handle::Str(text) => text.as_str().into_unknown(self.env),
            Handle::Shared(value) => scalar_to_js(self.env, value),
        }
    }

    /// Runs `fill` on `container` in a handle scope of its own, closed on return, so the handles
    /// made to set its children do not live until the load ends. `fill` borrows the builder
    /// shared, so it cannot keep such a handle in the arenas.
    fn in_scope<C: JsValue<'env>>(
        &self,
        container: C,
        fill: impl FnOnce(&Self, C) -> napi::Result<()>,
    ) -> napi::Result<()> {
        EscapableHandleScope::with(self.env, container, |_scope, container| {
            fill(self, container)
        })
    }

    /// Frees the merge data of the source of a finished merge, unless an anchor lets it be merged
    /// again. It was withheld from [`release_merge_source`](HostBuilder::release_merge_source), as
    /// were the mappings of a sequence, which are freed with it.
    fn release_merged(&mut self, source: &Handle) {
        let &Handle::Container(container) = source else {
            return;
        };
        if self.anchored.contains(&container) {
            return;
        }
        match container {
            Container::Mapping(id) => self.mappings[id.0].entries = Vec::new(),
            Container::Sequence(id) => {
                for item in std::mem::take(&mut self.sequences[id.0].items) {
                    if let Container::Mapping(id) = item
                        && !self.anchored.contains(&item)
                    {
                        self.mappings[id.0].entries = Vec::new();
                    }
                }
            }
            Container::Set(_) => {}
        }
    }

    fn open_keys(&mut self) -> OpenKeys {
        OpenKeys {
            collisions: Collisions::StringKeysOnly,
            seen: self.spare_keys.pop().unwrap_or_default(),
        }
    }

    fn recycle(&mut self, mut seen: Vec<Handle>) {
        seen.clear();
        self.spare_keys.push(seen);
    }

    /// Sets the properties of a closed mapping and keeps `entries` for a later `<<`.
    fn fill_mapping(
        &mut self,
        id: MappingId,
        entries: Vec<(Handle, Handle)>,
    ) -> std::result::Result<(), LoadError> {
        for (_, value) in &entries {
            self.create_alias_target(value)?;
        }
        self.in_scope(self.mappings[id.0].object, |this, mut object| {
            for (key, value) in &entries {
                let value = this.existing_js(value)?;
                set_own(*this.env, &mut object, &property_name(key), value)?;
            }
            Ok(())
        })?;
        self.mappings[id.0].entries = entries;
        Ok(())
    }

    /// Checks the key of a pair or a set member against the ones before it in the same container.
    fn check_unique(
        &mut self,
        keys: &mut OpenKeys,
        key: &Handle,
        at: SourcePosition,
        document: DocumentIndex,
    ) -> std::result::Result<(), LoadError> {
        if !key.is_scalar() {
            self.complex_key.get_or_insert(document);
            return Ok(());
        }
        let checked = keys.collisions.check(key, keys.seen.iter());
        keys.seen.push(key.clone());
        checked.map_err(|error| {
            LoadError::Parse(ParseError::Key {
                error,
                at,
                document,
            })
        })
    }

    fn documents(
        &mut self,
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

/// The value of a key; pairs with other keys are dropped before this is asked.
fn key_value(key: &Handle) -> Cow<'_, Value> {
    key.value()
        .unwrap_or_else(|| unreachable!("pairs with collection keys are dropped"))
}

/// The property name of a key.
fn property_name(key: &Handle) -> Cow<'_, str> {
    // `key_value` would copy the string.
    if let Handle::Str(text) = key {
        return Cow::Borrowed(text.as_str());
    }
    let text = match key_value(key) {
        Cow::Borrowed(value) => value.key_text(),
        Cow::Owned(value) => value.key_text().map(|text| Cow::Owned(text.into_owned())),
    };
    text.unwrap_or_else(|| unreachable!("a scalar key has text"))
}

/// `pairs` with one entry per property name: the last value at the first position, as setting
/// them in order on an object leaves them.
fn unique_entries(pairs: &[(Handle, Handle)]) -> Vec<(Handle, Handle)> {
    let mut index: HashMap<Cow<'_, str>, usize> = HashMap::with_capacity(pairs.len());
    let mut unique: Vec<(Handle, Handle)> = Vec::with_capacity(pairs.len());
    for (key, value) in pairs {
        match index.entry(property_name(key)) {
            Entry::Occupied(at) => unique[*at.get()].1 = value.clone(),
            Entry::Vacant(slot) => {
                slot.insert(unique.len());
                unique.push((key.clone(), value.clone()));
            }
        }
    }
    unique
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
    sequences: &'n [Sequence<'env>],
    mappings: &'n [Mapping<'env>],
    pairs: Vec<(Handle, Handle)>,
    index: HashMap<String, usize>,
    collisions: Collisions,
}

impl Entries<'_, '_> {
    fn insert(
        &mut self,
        key: Handle,
        value: Handle,
        replace: bool,
    ) -> std::result::Result<(), MergeFailure> {
        self.collisions
            .check(&key, self.pairs.iter().map(|(seen, _)| seen))
            .map_err(MergeFailure::Clash)?;
        match self.index.entry(property_name(&key).into_owned()) {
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
        let Handle::Container(container) = node else {
            return Ok(MergeSource::Other);
        };
        Ok(match container {
            Container::Mapping(id) => {
                MergeSource::Mapping(unique_entries(&self.mappings[id.0].entries))
            }
            Container::Sequence(id) => {
                let sequence = &self.sequences[id.0];
                MergeSource::Sequence(
                    sequence
                        .items
                        .iter()
                        .map(|&item| Handle::Container(item))
                        .chain(sequence.has_scalar.then_some(Handle::Null))
                        .collect(),
                )
            }
            Container::Set(_) => MergeSource::Set,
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

impl HostBuilder for JsBuilder<'_> {
    type Node = Handle;
    type Error = LoadError;
    type OpenSequence = OpenSequence;
    type OpenMapping = OpenMapping;
    type OpenSet = OpenSet;

    // The loader shares a container only to register its anchor or to resolve an alias.
    fn share(&mut self, node: &Handle) -> Handle {
        if let &Handle::Container(container) = node {
            self.anchored.insert(container);
        }
        node.clone()
    }

    fn null(&mut self) -> std::result::Result<Handle, LoadError> {
        Ok(Handle::Null)
    }

    fn release_merge_source(&mut self, node: &Handle) {
        match *node {
            Handle::Container(Container::Mapping(id)) => self.mappings[id.0].entries = Vec::new(),
            Handle::Container(Container::Sequence(id)) => self.sequences[id.0].items = Vec::new(),
            _ => {}
        }
    }

    fn scalar(
        &mut self,
        value: &str,
        style: ScalarStyle,
        tag: Option<&Tag<'_>>,
    ) -> std::result::Result<Handle, LoadError> {
        Ok(Handle::scalar(resolve_scalar(value, style, tag)))
    }

    fn open_sequence(&mut self) -> std::result::Result<(Handle, OpenSequence), LoadError> {
        let id = SequenceId(self.sequences.len());
        self.sequences.push(Sequence {
            array: None,
            items: Vec::new(),
            has_scalar: false,
        });
        Ok((Handle::Container(Container::Sequence(id)), OpenSequence(id)))
    }

    fn open_mapping(&mut self) -> std::result::Result<(Handle, OpenMapping), LoadError> {
        let id = MappingId(self.mappings.len());
        self.mappings.push(Mapping {
            object: Object::new(self.env)?,
            entries: Vec::new(),
        });
        let keys = self.open_keys();
        Ok((
            Handle::Container(Container::Mapping(id)),
            OpenMapping { id, keys },
        ))
    }

    fn open_set(&mut self) -> std::result::Result<(Handle, OpenSet), LoadError> {
        let id = SetId(self.sets.len());
        self.sets.push(Object::new(self.env)?);
        let keys = self.open_keys();
        Ok((Handle::Container(Container::Set(id)), OpenSet { id, keys }))
    }

    fn check_key(&mut self, _key: &Handle) -> std::result::Result<(), LoadError> {
        // Deferred, see `complex_key`.
        Ok(())
    }

    fn check_mapping_pair(
        &mut self,
        mapping: &mut OpenMapping,
        key: &Handle,
        at: SourcePosition,
        document: DocumentIndex,
    ) -> std::result::Result<(), LoadError> {
        self.check_unique(&mut mapping.keys, key, at, document)
    }

    fn check_set_member(
        &mut self,
        set: &mut OpenSet,
        member: &Handle,
        at: SourcePosition,
        document: DocumentIndex,
    ) -> std::result::Result<(), LoadError> {
        self.check_unique(&mut set.keys, member, at, document)
    }

    fn close_sequence(
        &mut self,
        OpenSequence(id): OpenSequence,
        children: Vec<Handle>,
    ) -> std::result::Result<(), LoadError> {
        let length = u32::try_from(children.len()).map_err(|_| {
            napi::Error::from_reason("array too large for JavaScript (max 2^32 elements)")
        })?;
        let array = self.array(id, length)?;
        for child in &children {
            self.create_alias_target(child)?;
        }
        self.in_scope(array, |this, mut array| {
            for (index, child) in (0..length).zip(&children) {
                array.set_element(index, this.existing_js(child)?)?;
            }
            Ok(())
        })?;
        let Sequence {
            items, has_scalar, ..
        } = &mut self.sequences[id.0];
        *items = children
            .iter()
            .map_while(|child| match child {
                &Handle::Container(container) => Some(container),
                _ => None,
            })
            .collect();
        *has_scalar = items.len() < children.len();
        Ok(())
    }

    fn close_mapping(
        &mut self,
        OpenMapping { id, keys }: OpenMapping,
        merge: Option<Merge<Handle>>,
        pairs: Vec<Pair<Handle>>,
        document: DocumentIndex,
    ) -> std::result::Result<(), LoadError> {
        self.recycle(keys.seen);
        let explicit = pairs
            .into_iter()
            .filter(|pair| pair.key.is_scalar())
            .map(|pair| (pair.key, pair.value));

        // Without a `<<`, setting the keys in order is all there is: `check_mapping_pair` refused
        // those that share a property name.
        let Some(Merge {
            value: merge,
            at: merge_at,
        }) = merge
        else {
            let explicit: Vec<_> = explicit.collect();
            self.fill_mapping(id, explicit)?;
            return Ok(());
        };

        let explicit: Vec<_> = explicit.collect();
        let source = merge.clone();
        let mut entries = Entries {
            sequences: &self.sequences,
            mappings: &self.mappings,
            pairs: Vec::with_capacity(explicit.len()),
            index: HashMap::with_capacity(explicit.len()),
            collisions: Collisions::StringKeysOnly,
        };
        merge_into(&mut entries, Some(merge), explicit).map_err(|failure| match failure {
            MergeFailure::Rejected(error) => ParseError::Merge {
                error,
                at: merge_at,
                document,
            },
            MergeFailure::Clash(error) => ParseError::Key {
                error: error.through_merge(),
                at: merge_at,
                document,
            },
        })?;
        let merged = entries.pairs;
        self.fill_mapping(id, merged)?;
        self.release_merged(&source);
        Ok(())
    }

    fn close_set(
        &mut self,
        OpenSet { id, keys }: OpenSet,
        members: Vec<(Handle, SourcePosition)>,
        _document: DocumentIndex,
    ) -> std::result::Result<(), LoadError> {
        self.recycle(keys.seen);
        self.in_scope(self.sets[id.0], |this, mut object| {
            for (member, _) in members.iter().filter(|(member, _)| member.is_scalar()) {
                let null = Null.into_unknown(this.env)?;
                set_own(*this.env, &mut object, &property_name(member), null)?;
            }
            Ok(())
        })?;
        Ok(())
    }
}
