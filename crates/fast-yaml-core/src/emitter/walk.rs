//! Iterative walk of a [`Value`] or host document into parser events.
//!
//! The walker keeps its own stack of open collections, so nesting depth costs heap, never call
//! stack. Two sinks consume the events: the streaming formatter for block style and
//! [`FlowWriter`](super::flow::FlowWriter) for flow style.

use std::borrow::Cow;

use saphyr_parser::{Event, Tag};

use super::graph::DumpNode;
use super::scalar::{MultilineStrings, Position, present};
use crate::error::{EmitError, EmitResult};
use crate::limits::MaxDepth;
use crate::value::{Iter, SetIter, Value};

/// Consumer of the events a [`Value`] is walked into.
pub trait EventSink {
    /// Handles one event.
    ///
    /// # Errors
    ///
    /// Returns the sink's emit error, for example when a formatter limit is exceeded.
    fn event(&mut self, event: Event<'_>) -> EmitResult<()>;
}

/// The style collections are written in, which decides how sets and complex keys are walked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Block collections, with set members carrying null values.
    Block,
    /// Flow collections, with set members alone.
    Flow,
}

impl Layout {
    /// Maps a tri-state `flow` flag of a dynamic-language API to a layout: only `Some(true)`
    /// selects [`Flow`](Self::Flow); `None` and `Some(false)` select [`Block`](Self::Block).
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_core::Layout;
    ///
    /// assert_eq!(Layout::from_flow_flag(Some(true)), Layout::Flow);
    /// assert_eq!(Layout::from_flow_flag(Some(false)), Layout::Block);
    /// assert_eq!(Layout::from_flow_flag(None), Layout::Block);
    /// ```
    #[must_use]
    pub const fn from_flow_flag(flow: Option<bool>) -> Self {
        match flow {
            Some(true) => Self::Flow,
            Some(false) | None => Self::Block,
        }
    }
}

/// What the walk needs from the configuration.
#[derive(Debug, Clone, Copy)]
pub struct WalkOptions {
    /// Collection style.
    pub layout: Layout,
    /// Whether multiline strings become literal blocks.
    pub multiline: MultilineStrings,
    /// Deepest nesting of collections.
    pub max_depth: MaxDepth,
}

/// A node to walk: a plain value, or a node of a graph with anchors.
#[derive(Clone, Copy)]
pub enum View<'v> {
    Value(&'v Value),
    Node(&'v DumpNode),
}

enum Frame<'v> {
    GraphSequence(std::slice::Iter<'v, DumpNode>),
    GraphMapping {
        entries: std::slice::Iter<'v, (Value, DumpNode)>,
        value: Option<&'v DumpNode>,
    },
    Sequence(std::slice::Iter<'v, Value>),
    Mapping {
        entries: Iter<'v>,
        value: Option<&'v Value>,
    },
    Set {
        members: SetIter<'v>,
        /// A block-layout member was written and its null value is still owed.
        owes_value: bool,
    },
}

/// The next node to write and whether it stands in key position.
#[derive(Clone, Copy)]
struct Node<'v> {
    view: View<'v>,
    is_key: bool,
}

/// Walks `view` as one document into `sink`.
///
/// # Errors
///
/// Returns [`EmitError::DepthLimitExceeded`] beyond `options.max_depth`,
/// [`EmitError::SetAsKey`] for a set in key position in block layout, and
/// [`EmitError::ComplexFlowKey`] for a collection in key position in flow layout.
pub fn walk(view: View<'_>, options: WalkOptions, sink: &mut dyn EventSink) -> EmitResult<()> {
    sink.event(Event::StreamStart)?;
    sink.event(Event::DocumentStart(false))?;
    let mut stack: Vec<Frame<'_>> = Vec::new();
    let mut next = Some(Node {
        view,
        is_key: false,
    });
    loop {
        if let Some(node) = next.take() {
            open(node, options, &mut stack, sink)?;
        }
        let Some(top) = stack.last_mut() else {
            break;
        };
        next = match top {
            Frame::Sequence(items) => items.next().map(|value| Node {
                view: View::Value(value),
                is_key: false,
            }),
            Frame::GraphSequence(items) => items.next().map(|node| Node {
                view: View::Node(node),
                is_key: false,
            }),
            Frame::GraphMapping { entries, value } => value.take().map_or_else(
                || {
                    entries.next().map(|(key, entry)| {
                        *value = Some(entry);
                        Node {
                            view: View::Value(key),
                            is_key: true,
                        }
                    })
                },
                |pending| {
                    Some(Node {
                        view: View::Node(pending),
                        is_key: false,
                    })
                },
            ),
            Frame::Set {
                members,
                owes_value,
            } => {
                if std::mem::take(owes_value) {
                    scalar(&Value::Null, Position::Block, options, sink)?;
                }
                let member = members.next();
                *owes_value = member.is_some() && options.layout == Layout::Block;
                member.map(|value| Node {
                    view: View::Value(value),
                    is_key: true,
                })
            }
            Frame::Mapping { entries, value } => value.take().map_or_else(
                || {
                    entries.next().map(|(key, entry)| {
                        *value = Some(entry);
                        Node {
                            view: View::Value(key),
                            is_key: true,
                        }
                    })
                },
                |pending| {
                    Some(Node {
                        view: View::Value(pending),
                        is_key: false,
                    })
                },
            ),
        };
        if next.is_none() {
            let closed = stack.pop();
            sink.event(match closed {
                Some(Frame::Sequence(_) | Frame::GraphSequence(_)) => Event::SequenceEnd,
                Some(Frame::Mapping { .. } | Frame::GraphMapping { .. } | Frame::Set { .. })
                | None => Event::MappingEnd,
            })?;
        }
    }
    sink.event(Event::DocumentEnd)?;
    sink.event(Event::StreamEnd)
}

/// Writes a scalar, or the start of a collection that is pushed on the stack.
fn open<'v>(
    node: Node<'v>,
    options: WalkOptions,
    stack: &mut Vec<Frame<'v>>,
    sink: &mut dyn EventSink,
) -> EmitResult<()> {
    let Node { view, is_key } = node;
    let value = match view {
        View::Value(value) | View::Node(DumpNode::Value(value)) => value,
        View::Node(graph) => return open_graph(graph, options, stack, sink),
    };
    if is_key
        && !matches!(
            value,
            Value::Sequence(_) | Value::Mapping(_) | Value::Set(_)
        )
    {
        let position = match options.layout {
            Layout::Flow => Position::FlowKey,
            Layout::Block => Position::Key,
        };
        return scalar(value, position, options, sink);
    }
    let position = match options.layout {
        Layout::Flow => Position::Flow,
        Layout::Block => Position::Block,
    };
    match value {
        Value::Sequence(items) => {
            reject_key(is_key, value, options.layout)?;
            descend(options.max_depth, stack.len())?;
            sink.event(Event::SequenceStart(0, None))?;
            stack.push(Frame::Sequence(items.iter()));
        }
        Value::Mapping(map) => {
            reject_key(is_key, value, options.layout)?;
            descend(options.max_depth, stack.len())?;
            sink.event(Event::MappingStart(0, None))?;
            stack.push(Frame::Mapping {
                entries: map.iter(),
                value: None,
            });
        }
        Value::Set(set) => {
            reject_key(is_key, value, options.layout)?;
            descend(options.max_depth, stack.len())?;
            sink.event(Event::MappingStart(0, Some(Cow::Owned(set_tag()))))?;
            stack.push(Frame::Set {
                members: set.iter(),
                owes_value: false,
            });
        }
        scalar_value => scalar(scalar_value, position, options, sink)?,
    }
    Ok(())
}

/// Writes an alias, or the start of an anchored collection. Keys never reach here: they are
/// plain values.
fn open_graph<'v>(
    node: &'v DumpNode,
    options: WalkOptions,
    stack: &mut Vec<Frame<'v>>,
    sink: &mut dyn EventSink,
) -> EmitResult<()> {
    match node {
        // handled by the caller
        DumpNode::Value(_) => {}
        DumpNode::Alias(anchor) => sink.event(Event::Alias(*anchor))?,
        DumpNode::Sequence { anchor, items } => {
            descend(options.max_depth, stack.len())?;
            sink.event(Event::SequenceStart(*anchor, None))?;
            stack.push(Frame::GraphSequence(items.iter()));
        }
        DumpNode::Mapping { anchor, entries } => {
            descend(options.max_depth, stack.len())?;
            sink.event(Event::MappingStart(*anchor, None))?;
            stack.push(Frame::GraphMapping {
                entries: entries.iter(),
                value: None,
            });
        }
    }
    Ok(())
}

/// Writes one scalar; a set member in block layout is followed by its implied null value.
fn scalar(
    value: &Value,
    position: Position,
    options: WalkOptions,
    sink: &mut dyn EventSink,
) -> EmitResult<()> {
    if let Some((text, style)) = present(value, position, options.multiline) {
        sink.event(Event::Scalar(text, style, 0, None))?;
    }
    Ok(())
}

const fn reject_key(is_key: bool, value: &Value, layout: Layout) -> EmitResult<()> {
    match (is_key, layout, value) {
        (true, Layout::Flow, _) => Err(EmitError::ComplexFlowKey),
        (true, Layout::Block, Value::Set(_)) => Err(EmitError::SetAsKey),
        _ => Ok(()),
    }
}

fn descend(max: MaxDepth, depth: usize) -> EmitResult<()> {
    max.descend(depth)
        .map(drop)
        .map_err(|_| EmitError::DepthLimitExceeded { limit: max.get() })
}

/// The tag a set is written with: `!!set`.
pub fn set_tag() -> Tag {
    Tag {
        handle: "tag:yaml.org,2002:".into(),
        suffix: "set".into(),
    }
}
