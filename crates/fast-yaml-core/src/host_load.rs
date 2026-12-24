//! The loading driver shared by the language bindings: the twin of [`walk_host`](crate::walk_host).
//!
//! [`load_documents`] reads parser events from an [`EventSource`] and builds host values through
//! a [`HostBuilder`]. It owns every structural loading rule (anchors, aliases and cycles, pending
//! and `<<` keys, `!!set` members), so a binding only says how its own scalars and containers are
//! made.
//!
//! A container is created empty at its start event and filled at its end event, so an alias
//! inside it refers to the very object that will be filled: recursive aliases build cycles.

use std::collections::HashMap;

use crate::events::{
    AnchorId, Event, EventItem, EventStream, EventTape, ScalarStyle, Tag, TapeReader,
};
use crate::merge::{NodeRole, is_set_tag};
use crate::{DocumentIndex, ParseError, ParseResult, SourcePosition, SyntaxError};

/// Parser events a [`load_documents`] call reads: a live [`EventStream`] or the recorded
/// [`TapeReader`].
pub trait EventSource<'a> {
    /// The next event, `None` at the end of the source.
    fn next_item(&mut self) -> Option<ParseResult<EventItem<'a>>>;

    /// Zero-based index of the document the next event belongs to.
    fn document(&self) -> DocumentIndex;
}

impl<'a> EventSource<'a> for EventStream<'a> {
    fn next_item(&mut self) -> Option<ParseResult<EventItem<'a>>> {
        self.next()
    }

    fn document(&self) -> DocumentIndex {
        Self::document(self)
    }
}

impl<'a, I: Iterator<Item = EventTape>> EventSource<'a> for TapeReader<I> {
    fn next_item(&mut self) -> Option<ParseResult<EventItem<'a>>> {
        self.next()
    }

    fn document(&self) -> DocumentIndex {
        Self::document(self)
    }
}

/// An explicit mapping pair with the position of its key.
#[derive(Debug)]
pub struct Pair<N> {
    /// The key.
    pub key: N,
    /// The value.
    pub value: N,
    /// Where the key starts.
    pub at: SourcePosition,
}

/// The value of a mapping's `<<` key with the position of that key.
#[derive(Debug)]
pub struct Merge<N> {
    /// The value to merge; already validated to be a mapping or a sequence of mappings.
    pub value: N,
    /// Where the `<<` key starts.
    pub at: SourcePosition,
}

/// Creates a binding's values for [`load_documents`].
///
/// Every container has a token of its own kind, returned by the `open_*` method and consumed by
/// the matching `close_*` method, so a binding never has to check what it is asked to fill.
/// Implementors may assume that a token is closed exactly once by a load that succeeds (a failed
/// load drops it), that the children handed over are complete except for containers that hold them
/// (cycles), and that a `<<` value never is such a container. They must guarantee that
/// [`share`](Self::share) yields a handle to the same host value, never a copy.
pub trait HostBuilder {
    /// Handle to a host value.
    type Node;
    /// Failure of the binding; parse errors convert into it.
    type Error: From<ParseError>;
    /// What is needed to fill an open sequence.
    type OpenSequence;
    /// What is needed to fill an open mapping.
    type OpenMapping;
    /// What is needed to fill an open `!!set` mapping, of which only the keys are kept.
    type OpenSet;

    /// Another handle to the value of `node`, for an alias.
    fn share(&mut self, node: &Self::Node) -> Self::Node;

    /// The null value.
    ///
    /// # Errors
    ///
    /// Returns the binding's error when the host cannot create it.
    fn null(&mut self) -> Result<Self::Node, Self::Error>;

    /// The value of a scalar.
    ///
    /// # Errors
    ///
    /// Returns the binding's error when the host cannot create it.
    fn scalar(
        &mut self,
        value: &str,
        style: ScalarStyle,
        tag: Option<&Tag<'_>>,
    ) -> Result<Self::Node, Self::Error>;

    /// An empty sequence and the token that fills it.
    ///
    /// # Errors
    ///
    /// Returns the binding's error when the host cannot create it.
    fn open_sequence(&mut self) -> Result<(Self::Node, Self::OpenSequence), Self::Error>;

    /// An empty mapping and the token that fills it.
    ///
    /// # Errors
    ///
    /// Returns the binding's error when the host cannot create it.
    fn open_mapping(&mut self) -> Result<(Self::Node, Self::OpenMapping), Self::Error>;

    /// An empty set and the token that fills it.
    ///
    /// # Errors
    ///
    /// Returns the binding's error when the host cannot create it.
    fn open_set(&mut self) -> Result<(Self::Node, Self::OpenSet), Self::Error>;

    /// Rejects a node that cannot be a mapping key or set member.
    ///
    /// # Errors
    ///
    /// Returns the binding's error for a key the host cannot hold.
    fn check_key(&mut self, key: &Self::Node) -> Result<(), Self::Error>;

    /// Called when the value of a mapping key arrives, before anything after it is read, so a
    /// binding whose keys can collide reports the collision in document order.
    ///
    /// # Errors
    ///
    /// Returns the binding's error for a colliding key.
    fn check_mapping_pair(
        &mut self,
        mapping: &mut Self::OpenMapping,
        key: &Self::Node,
        at: SourcePosition,
        document: DocumentIndex,
    ) -> Result<(), Self::Error> {
        let _ = (mapping, key, at, document);
        Ok(())
    }

    /// Like [`check_mapping_pair`](Self::check_mapping_pair) for a set member.
    ///
    /// # Errors
    ///
    /// Returns the binding's error for a colliding member.
    fn check_set_member(
        &mut self,
        set: &mut Self::OpenSet,
        member: &Self::Node,
        at: SourcePosition,
        document: DocumentIndex,
    ) -> Result<(), Self::Error> {
        let _ = (set, member, at, document);
        Ok(())
    }

    /// Fills a sequence.
    ///
    /// # Errors
    ///
    /// Returns the binding's error when the host cannot store the items.
    fn close_sequence(
        &mut self,
        sequence: Self::OpenSequence,
        items: Vec<Self::Node>,
    ) -> Result<(), Self::Error>;

    /// Fills a mapping; `pairs` are in document order and `merge` is the last `<<` value.
    ///
    /// # Errors
    ///
    /// Returns the binding's error for keys it cannot tell apart or values it cannot store.
    fn close_mapping(
        &mut self,
        mapping: Self::OpenMapping,
        merge: Option<Merge<Self::Node>>,
        pairs: Vec<Pair<Self::Node>>,
        document: DocumentIndex,
    ) -> Result<(), Self::Error>;

    /// Fills a set with its members and their positions.
    ///
    /// # Errors
    ///
    /// Returns the binding's error for members it cannot tell apart or store.
    fn close_set(
        &mut self,
        set: Self::OpenSet,
        members: Vec<(Self::Node, SourcePosition)>,
        document: DocumentIndex,
    ) -> Result<(), Self::Error>;

    /// Announces that a closed container can no longer be a merge source, so a binding may drop
    /// what it keeps only to merge it. The host value itself stays valid.
    ///
    /// Called at most once per container, right after its `close_*` method, when it has no anchor
    /// and is not the value of a pending `<<`, an item of a sequence that is, or an item of an
    /// anchored sequence. Implementors may assume that no later
    /// [`close_mapping`](Self::close_mapping) receives it as a merge source, directly or as an item,
    /// and must not drop what a merge of any other container needs. Never called for scalars or
    /// aliases.
    fn release_merge_source(&mut self, node: &Self::Node) {
        let _ = node;
    }
}

/// A mapping key whose value has not arrived yet.
enum PendingKey<N> {
    Merge(SourcePosition),
    Key(N, SourcePosition),
}

/// What an open container collects as its children arrive, with the token that fills it.
enum Children<B: HostBuilder> {
    Sequence {
        open: B::OpenSequence,
        items: Vec<B::Node>,
    },
    Mapping {
        open: B::OpenMapping,
        merge: Option<Merge<B::Node>>,
        pairs: Vec<Pair<B::Node>>,
        key: Option<PendingKey<B::Node>>,
    },
    Set {
        open: B::OpenSet,
        members: Vec<(B::Node, SourcePosition)>,
        key: Option<(B::Node, SourcePosition)>,
    },
}

struct OpenNode<B: HostBuilder> {
    node: B::Node,
    anchored: bool,
    children: Children<B>,
}

impl<B: HostBuilder> OpenNode<B> {
    fn sequence(builder: &mut B) -> Result<Self, B::Error> {
        let (node, open) = builder.open_sequence()?;
        let children = Children::Sequence {
            open,
            items: Vec::new(),
        };
        Ok(Self {
            node,
            anchored: false,
            children,
        })
    }

    fn mapping(builder: &mut B) -> Result<Self, B::Error> {
        let (node, open) = builder.open_mapping()?;
        let children = Children::Mapping {
            open,
            merge: None,
            pairs: Vec::new(),
            key: None,
        };
        Ok(Self {
            node,
            anchored: false,
            children,
        })
    }

    fn set(builder: &mut B) -> Result<Self, B::Error> {
        let (node, open) = builder.open_set()?;
        let children = Children::Set {
            open,
            members: Vec::new(),
            key: None,
        };
        Ok(Self {
            node,
            anchored: false,
            children,
        })
    }

    /// Whether the next value is that of a `<<` key.
    const fn awaits_merge_value(&self) -> bool {
        matches!(
            self.children,
            Children::Mapping {
                key: Some(PendingKey::Merge(_)),
                ..
            }
        )
    }

    fn accept(
        &mut self,
        builder: &mut B,
        value: B::Node,
        merge_key: bool,
        at: SourcePosition,
        document: DocumentIndex,
    ) -> Result<(), B::Error> {
        match &mut self.children {
            Children::Sequence { items, .. } => items.push(value),
            Children::Mapping {
                open,
                merge,
                pairs,
                key,
            } => match key.take() {
                None if merge_key => *key = Some(PendingKey::Merge(at)),
                None => {
                    builder.check_key(&value)?;
                    *key = Some(PendingKey::Key(value, at));
                }
                // A repeated `<<` keeps only the last value; the validator checked every one.
                Some(PendingKey::Merge(at)) => *merge = Some(Merge { value, at }),
                Some(PendingKey::Key(key, at)) => {
                    builder.check_mapping_pair(open, &key, at, document)?;
                    pairs.push(Pair { key, value, at });
                }
            },
            Children::Set { open, members, key } => match key.take() {
                None => {
                    builder.check_key(&value)?;
                    *key = Some((value, at));
                }
                Some((member, at)) => {
                    builder.check_set_member(open, &member, at, document)?;
                    members.push((member, at));
                }
            },
        }
        Ok(())
    }

    fn close(self, builder: &mut B, document: DocumentIndex) -> Result<B::Node, B::Error> {
        let Self { node, children, .. } = self;
        match children {
            Children::Sequence { open, items } => builder.close_sequence(open, items)?,
            Children::Mapping {
                open, merge, pairs, ..
            } => builder.close_mapping(open, merge, pairs, document)?,
            Children::Set { open, members, .. } => builder.close_set(open, members, document)?,
        }
        Ok(node)
    }
}

/// Builds the root value of every document of `source`, without recursion: open containers live
/// on a heap stack, so nesting depth (bounded by the limits of the source) costs no thread stack.
///
/// # Examples
///
/// A host that only counts the children of each container:
///
/// ```
/// use fast_yaml_core::events::{EventStream, ScalarStyle, Tag};
/// use fast_yaml_core::host_load::{HostBuilder, Merge, Pair, load_documents};
/// use fast_yaml_core::{DocumentIndex, NormalizedInput, ParseError, ParseLimits, SourcePosition};
///
/// #[derive(Default)]
/// struct Counter(Vec<usize>);
///
/// impl Counter {
///     fn open(&mut self) -> usize {
///         self.0.push(0);
///         self.0.len() - 1
///     }
/// }
///
/// impl HostBuilder for Counter {
///     type Node = usize;
///     type Error = ParseError;
///     type OpenSequence = usize;
///     type OpenMapping = usize;
///     type OpenSet = usize;
///
///     fn share(&mut self, node: &usize) -> usize {
///         *node
///     }
///     fn null(&mut self) -> Result<usize, ParseError> {
///         Ok(self.open())
///     }
///     fn scalar(&mut self, _: &str, _: ScalarStyle, _: Option<&Tag<'_>>) -> Result<usize, ParseError> {
///         self.null()
///     }
///     fn open_sequence(&mut self) -> Result<(usize, usize), ParseError> {
///         let id = self.open();
///         Ok((id, id))
///     }
///     fn open_mapping(&mut self) -> Result<(usize, usize), ParseError> {
///         self.open_sequence()
///     }
///     fn open_set(&mut self) -> Result<(usize, usize), ParseError> {
///         self.open_sequence()
///     }
///     fn check_key(&mut self, _: &usize) -> Result<(), ParseError> {
///         Ok(())
///     }
///     fn close_sequence(&mut self, open: usize, items: Vec<usize>) -> Result<(), ParseError> {
///         self.0[open] = items.len();
///         Ok(())
///     }
///     fn close_mapping(
///         &mut self,
///         open: usize,
///         _: Option<Merge<usize>>,
///         pairs: Vec<Pair<usize>>,
///         _: DocumentIndex,
///     ) -> Result<(), ParseError> {
///         self.0[open] = pairs.len();
///         Ok(())
///     }
///     fn close_set(
///         &mut self,
///         open: usize,
///         members: Vec<(usize, SourcePosition)>,
///         _: DocumentIndex,
///     ) -> Result<(), ParseError> {
///         self.0[open] = members.len();
///         Ok(())
///     }
/// }
///
/// let input = NormalizedInput::new("&a [1, *a]")?;
/// let mut source = EventStream::new(&input, ParseLimits::default()).linking_recursive_aliases();
/// let mut counter = Counter::default();
/// let roots = load_documents(&mut counter, &mut source)?;
/// assert_eq!(counter.0[roots[0]], 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
///
/// Returns the first parse error of the source or failure of the builder, in document order.
pub fn load_documents<'a, B: HostBuilder>(
    builder: &mut B,
    source: &mut impl EventSource<'a>,
) -> Result<Vec<B::Node>, B::Error> {
    let mut documents = Vec::new();
    let mut stack = Vec::new();
    while let Some(item) = source.next_item() {
        match item?.event {
            Event::DocumentStart { .. } => {
                documents.push(load_document(builder, source, &mut stack)?);
                stack.clear();
            }
            Event::StreamEnd => break,
            _ => {}
        }
    }
    Ok(documents)
}

fn load_document<'a, B: HostBuilder>(
    builder: &mut B,
    source: &mut impl EventSource<'a>,
    stack: &mut Vec<OpenNode<B>>,
) -> Result<B::Node, B::Error> {
    // Anchors never cross documents, and ids restart in every recorded chunk.
    let mut anchors: HashMap<AnchorId, B::Node> = HashMap::new();
    while let Some(item) = source.next_item() {
        let EventItem {
            event, at, role, ..
        } = item?;
        let finished = match event {
            Event::Scalar {
                value,
                style,
                anchor,
                tag,
            } => {
                let node = builder.scalar(&value, style, tag.as_ref())?;
                if let Some(id) = anchor {
                    anchors.insert(id, builder.share(&node));
                }
                node
            }
            Event::Alias(id) => {
                // The source rejects an alias to an unknown anchor, and every anchored container
                // is registered at its start, so a miss cannot come from a valid stream.
                let node = anchors.get(&id).ok_or_else(|| {
                    ParseError::Syntax(SyntaxError::recursive_alias(at, source.document()))
                })?;
                builder.share(node)
            }
            Event::SequenceStart { anchor, .. } => {
                let open = OpenNode::sequence(builder)?;
                push(builder, stack, &mut anchors, open, anchor);
                continue;
            }
            Event::MappingStart { anchor, tag } => {
                let open = if tag.as_ref().is_some_and(is_set_tag) {
                    OpenNode::set(builder)?
                } else {
                    OpenNode::mapping(builder)?
                };
                push(builder, stack, &mut anchors, open, anchor);
                continue;
            }
            Event::SequenceEnd | Event::MappingEnd => {
                let Some(open) = stack.pop() else {
                    break;
                };
                let anchored = open.anchored;
                let node = open.close(builder, source.document())?;
                if !anchored && !may_still_be_merged(stack) {
                    builder.release_merge_source(&node);
                }
                node
            }
            Event::DocumentEnd | Event::StreamEnd => break,
            Event::DocumentStart { .. } | Event::StreamStart => continue,
        };
        // The role of a closing event is `None`; the merge key role belongs to scalars and
        // aliases, which arrive here directly.
        let merge_key = role == Some(NodeRole::MergeKey);
        match stack.last_mut() {
            Some(parent) => {
                parent.accept(builder, finished, merge_key, at, source.document())?;
            }
            None => return Ok(finished),
        }
    }
    builder.null()
}

/// Whether a `<<` can still take the container just closed inside `stack`: it is the value of a
/// pending `<<`, an item of a sequence that is, or an item of an anchored sequence.
fn may_still_be_merged<B: HostBuilder>(stack: &[OpenNode<B>]) -> bool {
    let Some((parent, outer)) = stack.split_last() else {
        return false;
    };
    match parent.children {
        Children::Sequence { .. } => {
            parent.anchored || outer.last().is_some_and(OpenNode::awaits_merge_value)
        }
        _ => parent.awaits_merge_value(),
    }
}

fn push<B: HostBuilder>(
    builder: &mut B,
    stack: &mut Vec<OpenNode<B>>,
    anchors: &mut HashMap<AnchorId, B::Node>,
    mut open: OpenNode<B>,
    anchor: Option<AnchorId>,
) {
    if let Some(id) = anchor {
        open.anchored = true;
        anchors.insert(id, builder.share(&open.node));
    }
    stack.push(open);
}
