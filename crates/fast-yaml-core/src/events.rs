//! Guarded parser event stream for language bindings.
//!
//! [`EventStream`](crate::events::EventStream) yields the parser's events as crate-owned types ([`Event`](crate::events::Event), [`ScalarStyle`],
//! [`Tag`](crate::events::Tag), [`AnchorId`](crate::events::AnchorId)) after running them through the resource limits ([`ParseLimits`]) and
//! merge key validation, so a binding builds its own value tree without depending on the
//! underlying parser crate and cannot skip a safety check.

use crate::{DocumentCount, DocumentIndex, LineCount};
use std::borrow::Cow;
use std::fmt;
use std::num::{NonZeroU32, NonZeroUsize};

use saphyr_parser::{ScanError, Span};

use crate::error::{ParseError, ParseResult};
use crate::input::NormalizedInput;
use crate::limits::{DocumentCursor, LimitGuard, ParseLimits, StreamBudget};
use crate::merge::NodeRole;
use crate::merge_check::MergeKeyValidator;
use crate::position::{OneBased, SourcePosition};
use crate::scan_guard::GuardedParser;

/// How a scalar was written in the source.
///
/// The enum is exhaustive: a new style must be handled by every consumer at compile time.
///
/// # Examples
///
/// ```
/// use fast_yaml_core::{ResolvedScalar, ScalarStyle, resolve_scalar};
///
/// assert_eq!(resolve_scalar("7", ScalarStyle::Plain, None), ResolvedScalar::Int(7));
/// assert_eq!(resolve_scalar("7", ScalarStyle::SingleQuoted, None), ResolvedScalar::Str("7"));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScalarStyle {
    /// Unquoted scalar.
    Plain,
    /// `'single quoted'` scalar.
    SingleQuoted,
    /// `"double quoted"` scalar.
    DoubleQuoted,
    /// `|` block scalar.
    Literal,
    /// `>` block scalar.
    Folded,
}

impl ScalarStyle {
    pub(crate) const fn from_saphyr(style: saphyr_parser::ScalarStyle) -> Self {
        match style {
            saphyr_parser::ScalarStyle::Plain => Self::Plain,
            saphyr_parser::ScalarStyle::SingleQuoted => Self::SingleQuoted,
            saphyr_parser::ScalarStyle::DoubleQuoted => Self::DoubleQuoted,
            saphyr_parser::ScalarStyle::Literal => Self::Literal,
            saphyr_parser::ScalarStyle::Folded => Self::Folded,
        }
    }
}

/// A node tag as a resolved handle and suffix.
///
/// # Examples
///
/// ```
/// use fast_yaml_core::events::Tag;
///
/// let tag = Tag::new("tag:yaml.org,2002:", "set");
/// assert_eq!(tag.handle(), "tag:yaml.org,2002:");
/// assert_eq!(tag.suffix(), "set");
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Tag<'a>(pub(crate) Cow<'a, saphyr_parser::Tag>);

impl fmt::Debug for Tag<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tag")
            .field("handle", &self.handle())
            .field("suffix", &self.suffix())
            .finish()
    }
}

impl Tag<'static> {
    /// Creates a tag from its handle and suffix.
    #[must_use]
    pub fn new(handle: impl Into<String>, suffix: impl Into<String>) -> Self {
        Self(Cow::Owned(saphyr_parser::Tag {
            handle: handle.into(),
            suffix: suffix.into(),
        }))
    }
}

impl Tag<'_> {
    fn into_owned(self) -> Tag<'static> {
        Tag(Cow::Owned(self.0.into_owned()))
    }

    /// Returns the tag handle: the resolved prefix, or empty for a verbatim `!<...>` tag.
    #[must_use]
    pub fn handle(&self) -> &str {
        &self.0.handle
    }

    /// Returns the tag suffix.
    #[must_use]
    pub fn suffix(&self) -> &str {
        &self.0.suffix
    }
}

/// Identifies an anchored node within one stream; an [`Event::Alias`] names the anchor it refers to.
///
/// # Examples
///
/// ```
/// use fast_yaml_core::{NormalizedInput, ParseLimits, events::{Event, EventItem, EventStream}};
///
/// let input = NormalizedInput::new("- &a 1\n- *a\n")?;
/// let mut anchor = None;
/// for item in EventStream::new(&input, ParseLimits::default()) {
///     match item?.event {
///         Event::Scalar { anchor: Some(id), .. } => anchor = Some(id),
///         Event::Alias(id) => assert_eq!(Some(id), anchor),
///         _ => {}
///     }
/// }
/// assert!(anchor.is_some());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AnchorId(NonZeroUsize);

impl AnchorId {
    fn new(raw: usize) -> Option<Self> {
        NonZeroUsize::new(raw).map(Self)
    }
}

/// One parser event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event<'a> {
    /// Start of the stream.
    StreamStart,
    /// End of the stream; the last event.
    StreamEnd,
    /// Start of a document.
    DocumentStart {
        /// Whether the document opens with an explicit `---`.
        explicit: bool,
    },
    /// End of a document.
    DocumentEnd,
    /// Reference to an earlier anchored node.
    Alias(AnchorId),
    /// A scalar.
    Scalar {
        /// Decoded text.
        value: Cow<'a, str>,
        /// Source style.
        style: ScalarStyle,
        /// Anchor defined on the scalar.
        anchor: Option<AnchorId>,
        /// Explicit tag.
        tag: Option<Tag<'a>>,
    },
    /// Start of a sequence.
    SequenceStart {
        /// Anchor defined on the sequence.
        anchor: Option<AnchorId>,
        /// Explicit tag.
        tag: Option<Tag<'a>>,
    },
    /// End of a sequence.
    SequenceEnd,
    /// Start of a mapping.
    MappingStart {
        /// Anchor defined on the mapping.
        anchor: Option<AnchorId>,
        /// Explicit tag.
        tag: Option<Tag<'a>>,
    },
    /// End of a mapping.
    MappingEnd,
}

/// An event with the position of its start and end and, for an event that starts a node, its role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventItem<'a> {
    /// The event.
    pub event: Event<'a>,
    /// Where the event starts in the source; a block scalar starts at its `|` or `>` indicator.
    pub at: SourcePosition,
    /// Where the event's token ends: the closing quote of a quoted scalar, the end of a plain or
    /// block scalar, the end of a `---` or `...` marker. Equal to `at` for events without text
    /// (a block collection start, most ends).
    pub end: SourcePosition,
    /// Role of the node the event starts, `None` for events that start no node.
    pub role: Option<NodeRole>,
}

/// Parser events of one input with limits and merge key validation applied.
///
/// Each item carries the event, the position of its start and, for an event that starts a node,
/// the node's [`NodeRole`]. The stream ends after [`Event::StreamEnd`] or after the first error.
///
/// Limits are enforced as events are produced, so a loader that builds values from the stream
/// never recurses deeper than [`ParseLimits::max_depth`] or expands more than the alias budget.
/// The scanner may not read more than [`ParseLimits::max_scan_ahead`] characters past the end of
/// the last event; beyond that the stream yields [`LimitKind::ScanAhead`](crate::LimitKind::ScanAhead) and stops.
///
/// # Examples
///
/// ```
/// use fast_yaml_core::{NormalizedInput, ParseLimits, events::{Event, EventItem, EventStream}};
///
/// let input = NormalizedInput::new("a: 1")?;
/// let scalars = EventStream::new(&input, ParseLimits::default())
///     .filter(|item| matches!(item, Ok(EventItem { event: Event::Scalar { .. }, .. })))
///     .count();
/// assert_eq!(scalars, 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct EventStream<'a> {
    parser: GuardedParser<'a>,
    guard: LimitGuard,
    merge_keys: MergeKeyValidator,
    done: bool,
}

impl<'a> EventStream<'a> {
    /// Creates a stream over `input` enforcing `limits`.
    #[must_use]
    pub fn new(input: &'a NormalizedInput, limits: ParseLimits) -> Self {
        Self::with_budget(input, StreamBudget::new(limits), limits)
    }

    /// Creates a stream that draws on a budget shared with the other chunks of one input.
    fn with_budget(input: &'a NormalizedInput, budget: StreamBudget, limits: ParseLimits) -> Self {
        Self {
            parser: input.scanner(limits.max_scan_ahead),
            guard: LimitGuard::with_budget(budget),
            merge_keys: MergeKeyValidator::default(),
            done: false,
        }
    }

    /// Declares that the consumer shares anchored nodes instead of copying them, which lifts the
    /// alias-copy limit that only bounds copies.
    #[must_use]
    pub fn sharing_anchors(mut self) -> Self {
        self.guard = self.guard.sharing_anchors();
        self
    }

    /// Declares that the consumer shares anchored nodes and builds cycles from aliases to nodes
    /// still being defined. Implies [`sharing_anchors`](Self::sharing_anchors).
    ///
    /// Such an alias stays an error where its node's content is needed: as a `<<` value or item.
    /// It is not a null `!!set` value either, and as a key it is a collection the consumer
    /// rejects.
    #[must_use]
    pub fn linking_recursive_aliases(mut self) -> Self {
        self.guard = self.guard.linking_recursive_aliases();
        self.merge_keys = self.merge_keys.linking_recursive_aliases();
        self
    }

    /// Zero-based index of the document the next event belongs to.
    ///
    /// Between two documents this is the index of the document that follows.
    #[must_use]
    pub const fn document(&self) -> DocumentIndex {
        self.guard.document()
    }

    /// The one mapping from the parser's event to the public one; `None` for the placeholder and
    /// for an alias to an unknown anchor (id 0).
    fn convert(event: saphyr_parser::Event<'a>) -> Option<Event<'a>> {
        use saphyr_parser::Event as Raw;
        Some(match event {
            Raw::Nothing => return None,
            Raw::Alias(id) => Event::Alias(AnchorId::new(id)?),
            Raw::StreamStart => Event::StreamStart,
            Raw::StreamEnd => Event::StreamEnd,
            Raw::DocumentStart(explicit) => Event::DocumentStart { explicit },
            Raw::DocumentEnd => Event::DocumentEnd,
            Raw::Scalar(value, style, anchor, tag) => Event::Scalar {
                value,
                style: ScalarStyle::from_saphyr(style),
                anchor: AnchorId::new(anchor),
                tag: tag.map(Tag),
            },
            Raw::SequenceStart(anchor, tag) => Event::SequenceStart {
                anchor: AnchorId::new(anchor),
                tag: tag.map(Tag),
            },
            Raw::SequenceEnd => Event::SequenceEnd,
            Raw::MappingStart(anchor, tag) => Event::MappingStart {
                anchor: AnchorId::new(anchor),
                tag: tag.map(Tag),
            },
            Raw::MappingEnd => Event::MappingEnd,
        })
    }

    fn unknown_anchor(&self, span: Span) -> ParseError {
        let error = ScanError::new_str(span.start, "while parsing node, found unknown anchor");
        ParseError::scanner(&error, self.guard.document())
    }

    fn advance(&mut self) -> ParseResult<Option<EventItem<'a>>> {
        loop {
            let Some(next) = self.parser.next_event() else {
                return Ok(None);
            };
            let (raw, span) = next?;
            self.guard.observe(&raw, span)?;
            let role = self.merge_keys.observe(&raw, span)?;
            if matches!(raw, saphyr_parser::Event::Alias(0)) {
                return Err(self.unknown_anchor(span));
            }
            if let Some(event) = Self::convert(raw) {
                return Ok(Some(EventItem {
                    event,
                    at: SourcePosition::from_span(span),
                    end: SourcePosition::end_of(span),
                    role,
                }));
            }
        }
    }
}

/// Builds the public item for a raw event, cloning it (the loader still needs the raw one).
///
/// Like [`EventStream::convert`] it yields nothing for events without a public form: the parser's
/// placeholder and an alias to an unknown anchor, which the loader rejects itself.
pub(crate) fn item_of<'a>(
    raw: &saphyr_parser::Event<'a>,
    span: Span,
    role: Option<NodeRole>,
) -> Option<EventItem<'a>> {
    Some(EventItem {
        event: EventStream::convert(raw.clone())?,
        at: SourcePosition::from_span(span),
        end: SourcePosition::end_of(span),
        role,
    })
}

impl fmt::Debug for EventStream<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventStream")
            .field("document", &self.document().get())
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

impl<'a> Iterator for EventStream<'a> {
    type Item = ParseResult<EventItem<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let item = self.advance().transpose();
        self.done = match &item {
            Some(Ok(item)) => matches!(item.event, Event::StreamEnd),
            Some(Err(_)) | None => true,
        };
        item
    }
}

/// Recorded parser events that can cross threads.
///
/// A tape holds one chunk of a stream, a run of consecutive chunks or a slice of one chunk,
/// detached from the input, so it can be loaded on the thread that owns the host values.
///
/// Recording links recursive aliases (see
/// [`EventStream::linking_recursive_aliases`]), and a failure is kept in its place, so replaying
/// the tapes of a stream in order raises errors in document order. Replay them with a
/// [`TapeReader`].
///
/// A tape keeps lines and columns in 32 bits: a position beyond `u32::MAX` replays as `u32::MAX`.
#[derive(Debug, Default)]
pub struct EventTape {
    segments: Segments,
    error: Option<ParseError>,
    start: TapeStart,
    /// Documents started since the start of the chunk the tape begins in.
    documents: usize,
}

/// Where the first event of a tape stands.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum TapeStart {
    #[default]
    ChunkStart,
    /// The tape continues the chunk of the tape before it, so its error counts documents from
    /// where that chunk began.
    WithinChunk,
}

/// The size of one segment of a tape, for its records and, apart, for its text. A single growing
/// buffer would, for a large stream, allocate blocks the macOS large-allocation cache keeps after
/// they are freed.
const SEGMENT_BYTES: usize = 16 * 1024;

/// The most events one segment holds.
const SEGMENT_ITEMS: usize = SEGMENT_BYTES / size_of::<Record>();

/// The records a tape first has room for: most chunks are a single short document.
const FIRST_ITEMS: usize = 4;

/// The anchor and tag of a node; boxed in a [`Record`], as most nodes have neither.
#[derive(Debug)]
struct Props {
    anchor: Option<AnchorId>,
    tag: Option<Tag<'static>>,
}

impl Props {
    fn boxed(anchor: Option<AnchorId>, tag: Option<Tag<'_>>) -> Option<Box<Self>> {
        (anchor.is_some() || tag.is_some()).then(|| {
            Box::new(Self {
                anchor,
                tag: tag.map(Tag::into_owned),
            })
        })
    }

    fn unboxed(props: Option<Box<Self>>) -> (Option<AnchorId>, Option<Tag<'static>>) {
        props.map_or((None, None), |props| {
            let Self { anchor, tag } = *props;
            (anchor, tag)
        })
    }

    fn bytes(&self) -> usize {
        let tag = self.tag.as_ref();
        size_of::<Self>() + tag.map_or(0, |tag| tag.handle().len() + tag.suffix().len())
    }
}

/// A line or column as a tape holds it: a [`OneBased`] number saturated at `u32::MAX`.
#[derive(Debug, Clone, Copy)]
struct PackedNumber(NonZeroU32);

impl PackedNumber {
    fn pack(number: OneBased) -> Self {
        let index = u32::try_from(number.index()).unwrap_or(u32::MAX);
        Self(NonZeroU32::MIN.saturating_add(index))
    }

    fn unpack(self) -> OneBased {
        OneBased::from_index(usize::try_from(self.0.get() - 1).unwrap_or(usize::MAX))
    }
}

/// A [`SourcePosition`] in half its size.
#[derive(Debug, Clone, Copy)]
struct PackedPosition {
    line: PackedNumber,
    column: PackedNumber,
}

impl PackedPosition {
    fn pack(at: SourcePosition) -> Self {
        Self {
            line: PackedNumber::pack(at.line()),
            column: PackedNumber::pack(at.column()),
        }
    }

    fn unpack(self) -> SourcePosition {
        SourcePosition::new(self.line.unpack(), self.column.unpack())
    }
}

/// The bytes of the segment's text a scalar owns, right after those of the scalar before.
#[derive(Debug, Clone, Copy)]
enum TextLen {
    /// Fewer than [`SEGMENT_BYTES`].
    Short(u16),
    /// All that is left: a text of [`SEGMENT_BYTES`] or more fills its segment, so its scalar is
    /// the last one there.
    Rest,
}

impl TextLen {
    fn of(text: &str) -> Self {
        match u16::try_from(text.len()) {
            Ok(len) if text.len() < SEGMENT_BYTES => Self::Short(len),
            _ => Self::Rest,
        }
    }
}

/// An [`Event`] inside a tape, with the role of the node it starts: the stream markers are never
/// recorded, and the text of a scalar is in the segment.
#[derive(Debug)]
enum Recorded {
    DocumentStart {
        explicit: bool,
    },
    DocumentEnd,
    Alias {
        id: AnchorId,
        role: Option<NodeRole>,
    },
    Scalar {
        len: TextLen,
        style: ScalarStyle,
        role: Option<NodeRole>,
        props: Option<Box<Props>>,
    },
    SequenceStart {
        role: Option<NodeRole>,
        props: Option<Box<Props>>,
    },
    SequenceEnd,
    MappingStart {
        role: Option<NodeRole>,
        props: Option<Box<Props>>,
    },
    MappingEnd,
}

impl Recorded {
    /// Splits an event into its record and its text; `None` for a stream marker.
    fn split(event: Event<'_>, role: Option<NodeRole>) -> Option<(Self, Cow<'_, str>)> {
        let recorded = match event {
            Event::StreamStart | Event::StreamEnd => return None,
            Event::DocumentStart { explicit } => Self::DocumentStart { explicit },
            Event::DocumentEnd => Self::DocumentEnd,
            Event::Alias(id) => Self::Alias { id, role },
            Event::Scalar {
                value,
                style,
                anchor,
                tag,
            } => {
                let recorded = Self::Scalar {
                    len: TextLen::of(&value),
                    style,
                    role,
                    props: Props::boxed(anchor, tag),
                };
                return Some((recorded, value));
            }
            Event::SequenceStart { anchor, tag } => Self::SequenceStart {
                role,
                props: Props::boxed(anchor, tag),
            },
            Event::SequenceEnd => Self::SequenceEnd,
            Event::MappingStart { anchor, tag } => Self::MappingStart {
                role,
                props: Props::boxed(anchor, tag),
            },
            Event::MappingEnd => Self::MappingEnd,
        };
        Some((recorded, Cow::Borrowed("")))
    }

    fn props(&self) -> Option<&Props> {
        match self {
            Self::Scalar { props, .. }
            | Self::SequenceStart { props, .. }
            | Self::MappingStart { props, .. } => props.as_deref(),
            Self::DocumentStart { .. }
            | Self::DocumentEnd
            | Self::Alias { .. }
            | Self::SequenceEnd
            | Self::MappingEnd => None,
        }
    }
}

/// One [`EventItem`] of a tape.
#[derive(Debug)]
struct Record {
    event: Recorded,
    at: PackedPosition,
    end: PackedPosition,
}

// A load holds one record per event, so its size bounds the memory of a recorded stream (#897).
const _: () = assert!(size_of::<Record>() <= 32);

/// Records with the texts of their scalars back to back in one buffer.
#[derive(Debug, Default)]
struct Segment {
    records: Vec<Record>,
    text: String,
}

impl Segment {
    const fn is_full(&self) -> bool {
        self.records.len() >= SEGMENT_ITEMS || self.text.len() >= SEGMENT_BYTES
    }
}

/// Recorded events in segments of at most [`SEGMENT_ITEMS`]; no segment is empty.
#[derive(Debug, Default)]
struct Segments(Vec<Segment>);

impl Segments {
    /// Stores `item`, shifted down by `lines`, and returns the bytes of tape it takes: none for a
    /// stream marker, which is not stored.
    fn push(&mut self, item: EventItem<'_>, lines: LineCount) -> usize {
        let Some((event, text)) = Recorded::split(item.event, item.role) else {
            return 0;
        };
        let bytes = size_of::<Record>() + text.len() + event.props().map_or(0, Props::bytes);
        if self.0.last().is_none_or(Segment::is_full) {
            let capacity = if let Some(full) = self.0.last_mut() {
                // Long texts close a segment early, so its spare capacity would add up and the
                // next one likely holds as few records.
                full.records.shrink_to_fit();
                full.text.shrink_to_fit();
                full.records.len().max(FIRST_ITEMS)
            } else {
                // A stream of small documents holds many tapes of one segment.
                self.0.reserve_exact(1);
                FIRST_ITEMS
            };
            self.0.push(Segment {
                records: Vec::with_capacity(capacity),
                text: String::new(),
            });
        }
        let last = self.0.len() - 1;
        let segment = &mut self.0[last];
        let len = segment.records.len();
        // Grown by half, not doubled: a stream of small documents holds the spare slots of each.
        if len == segment.records.capacity() {
            segment
                .records
                .reserve_exact((len / 2).min(SEGMENT_ITEMS - len));
        }
        segment.text.push_str(&text);
        segment.records.push(Record {
            event,
            at: PackedPosition::pack(item.at.below(lines)),
            end: PackedPosition::pack(item.end.below(lines)),
        });
        bytes
    }
}

/// Records one chunk of a stream slice by slice, so a consumer on one thread can replay a chunk of
/// any size without holding all of its events at once.
///
/// The slices of one recorder, replayed in order by one [`TapeReader`], yield what
/// [`EventTape::record`] of the chunk yields. Replayed out of order or with gaps, they yield an
/// unspecified event sequence.
///
/// # Examples
///
/// ```
/// use std::num::NonZeroUsize;
/// use fast_yaml_core::{LineCount, NormalizedInput, ParseLimits, StreamBudget};
/// use fast_yaml_core::events::{TapeReader, TapeRecorder};
///
/// let budget = StreamBudget::new(ParseLimits::default());
/// let input = NormalizedInput::new("[1, 2, 3]")?;
/// let mut recorder = TapeRecorder::new(&input, &budget, LineCount::ZERO);
/// let slices = std::iter::from_fn(|| recorder.next_slice(NonZeroUsize::MIN));
/// // One byte of tape holds one event: a document around a sequence of three scalars.
/// assert_eq!(TapeReader::over(slices).count(), 7);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct TapeRecorder<'a> {
    stream: EventStream<'a>,
    lines: LineCount,
    /// Where the next slice stands in the chunk.
    next: TapeStart,
    /// Documents started in the slices recorded so far.
    documents: usize,
}

impl<'a> TapeRecorder<'a> {
    /// Creates a recorder of `input`, a chunk that starts `lines` line breaks into its stream,
    /// drawing on the stream's shared `budget` with the limits it was created with.
    #[must_use]
    pub fn new(input: &'a NormalizedInput<'_>, budget: &StreamBudget, lines: LineCount) -> Self {
        Self {
            stream: EventStream::with_budget(input, budget.clone(), *budget.limits())
                .linking_recursive_aliases(),
            lines,
            next: TapeStart::ChunkStart,
            documents: 0,
        }
    }

    /// The next events of the chunk, up to the one that brings the tape to `bytes` or beyond, so a
    /// slice exceeds `bytes` by less than one event. A failure ends the last slice.
    ///
    /// Returns `None` once the chunk has ended or failed.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::num::NonZeroUsize;
    /// use fast_yaml_core::{LineCount, NormalizedInput, ParseLimits, StreamBudget};
    /// use fast_yaml_core::events::TapeRecorder;
    ///
    /// let budget = StreamBudget::new(ParseLimits::default());
    /// let input = NormalizedInput::new("a: [")?;
    /// let mut recorder = TapeRecorder::new(&input, &budget, LineCount::ZERO);
    /// let slice = recorder.next_slice(NonZeroUsize::MAX).expect("events and the failure");
    /// assert!(slice.is_failed());
    /// assert!(recorder.next_slice(NonZeroUsize::MAX).is_none());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn next_slice(&mut self, bytes: NonZeroUsize) -> Option<EventTape> {
        let mut tape = EventTape {
            start: self.next,
            documents: self.documents,
            ..EventTape::default()
        };
        self.record_into(&mut tape, DocumentCount::ZERO, bytes.get());
        if tape.is_empty() {
            return None;
        }
        self.next = TapeStart::WithinChunk;
        self.documents = tape.documents;
        Some(tape)
    }

    /// Records events onto `tape` until they take `bytes` of it or the chunk ends or fails; an
    /// error counts the `preceding` documents the tape held before the chunk.
    fn record_into(&mut self, tape: &mut EventTape, preceding: DocumentCount, bytes: usize) {
        let mut recorded = 0;
        while recorded < bytes {
            match self.stream.next() {
                None => return,
                Some(Ok(item)) => {
                    tape.documents +=
                        usize::from(matches!(item.event, Event::DocumentStart { .. }));
                    recorded += tape.segments.push(item, self.lines);
                }
                Some(Err(failure)) => {
                    tape.error = Some(failure.relocated(self.lines, preceding));
                    return;
                }
            }
        }
    }
}

impl EventTape {
    /// Records `input`, a chunk that starts `lines` line breaks into its stream, drawing on the
    /// stream's shared `budget` with the limits it was created with.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_core::{LineCount, NormalizedInput, ParseLimits, StreamBudget};
    /// use fast_yaml_core::events::{EventTape, TapeReader};
    ///
    /// let budget = StreamBudget::new(ParseLimits::default());
    /// let input = NormalizedInput::new("a: 1")?;
    /// let tape = EventTape::record(&input, &budget, LineCount::ZERO);
    /// assert!(!tape.is_failed());
    /// assert_eq!(TapeReader::new(vec![tape]).count(), 6);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn record(input: &NormalizedInput, budget: &StreamBudget, lines: LineCount) -> Self {
        let mut tape = Self::default();
        tape.append(input, budget, lines);
        tape
    }

    /// Records `input`, a later chunk of the same stream, after what the tape holds, so a run of
    /// small chunks shares one tape instead of each allocating its own.
    ///
    /// Replaying the tape equals replaying one tape per chunk: an error counts the documents
    /// already on the tape. A failed tape records nothing more.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_core::{LineCount, NormalizedInput, ParseLimits, StreamBudget};
    /// use fast_yaml_core::events::{EventTape, TapeReader};
    ///
    /// let budget = StreamBudget::new(ParseLimits::default());
    /// let mut tape = EventTape::default();
    /// tape.append(&NormalizedInput::new("a\n")?, &budget, LineCount::ZERO);
    /// tape.append(&NormalizedInput::new("---\nb\n")?, &budget, LineCount::new(1));
    /// // Two documents of three events each.
    /// assert_eq!(TapeReader::new(vec![tape]).count(), 6);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn append(&mut self, input: &NormalizedInput, budget: &StreamBudget, lines: LineCount) {
        if self.is_failed() {
            return;
        }
        let preceding = DocumentCount::new(self.documents);
        TapeRecorder::new(input, budget, lines).record_into(self, preceding, usize::MAX);
    }

    /// Whether the chunk holds neither an event nor an error, so replaying it yields nothing.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_core::{LineCount, NormalizedInput, ParseLimits, StreamBudget};
    /// use fast_yaml_core::events::EventTape;
    ///
    /// let budget = StreamBudget::new(ParseLimits::default());
    /// let input = NormalizedInput::new("# only a comment\n")?;
    /// assert!(EventTape::record(&input, &budget, LineCount::ZERO).is_empty());
    /// let marker = NormalizedInput::new("---")?;
    /// assert!(!EventTape::record(&marker, &budget, LineCount::ZERO).is_empty());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.segments.0.is_empty() && self.error.is_none()
    }

    /// Whether recording stopped at an error, so the rest of the stream need not be recorded.
    #[must_use]
    pub const fn is_failed(&self) -> bool {
        self.error.is_some()
    }
}

/// Turns the records of one segment back into events.
#[derive(Debug, Default)]
struct SegmentReader {
    records: std::vec::IntoIter<Record>,
    text: String,
    /// Bytes of `text` already handed out.
    read: usize,
}

impl SegmentReader {
    fn new(segment: Segment) -> Self {
        Self {
            records: segment.records.into_iter(),
            text: segment.text,
            read: 0,
        }
    }
}

impl Iterator for SegmentReader {
    type Item = EventItem<'static>;

    fn next(&mut self) -> Option<Self::Item> {
        let Record { event, at, end } = self.records.next()?;
        let (event, role) = match event {
            Recorded::DocumentStart { explicit } => (Event::DocumentStart { explicit }, None),
            Recorded::DocumentEnd => (Event::DocumentEnd, None),
            Recorded::Alias { id, role } => (Event::Alias(id), role),
            Recorded::Scalar {
                len,
                style,
                role,
                props,
            } => {
                let from = self.read;
                self.read = match len {
                    TextLen::Short(len) => from + usize::from(len),
                    TextLen::Rest => self.text.len(),
                };
                let (anchor, tag) = Props::unboxed(props);
                let event = Event::Scalar {
                    value: Cow::Owned(self.text[from..self.read].to_owned()),
                    style,
                    anchor,
                    tag,
                };
                (event, role)
            }
            Recorded::SequenceStart { role, props } => {
                let (anchor, tag) = Props::unboxed(props);
                (Event::SequenceStart { anchor, tag }, role)
            }
            Recorded::SequenceEnd => (Event::SequenceEnd, None),
            Recorded::MappingStart { role, props } => {
                let (anchor, tag) = Props::unboxed(props);
                (Event::MappingStart { anchor, tag }, role)
            }
            Recorded::MappingEnd => (Event::MappingEnd, None),
        };
        Some(EventItem {
            event,
            at: at.unpack(),
            end: end.unpack(),
            role,
        })
    }
}

/// The tapes of one stream read back in order, as one event sequence without the stream markers.
///
/// The tapes come from any iterator, so they can be read while later ones are still being
/// recorded. A tape is taken only once the one before it is read, and dropped once read. The reader
/// stops after the first recorded error, whose document index counts the documents of the tapes
/// before it, and takes no tape after the source ran out or an error was returned.
#[derive(Debug)]
pub struct TapeReader<I = std::vec::IntoIter<EventTape>> {
    /// `None` once the reader is done.
    tapes: Option<I>,
    segments: std::vec::IntoIter<Segment>,
    items: SegmentReader,
    error: Option<ParseError>,
    cursor: DocumentCursor,
    /// Documents of the stream before the chunk the current tape belongs to.
    preceding: usize,
}

impl TapeReader {
    /// Reads `tapes` in the order of the chunks they recorded.
    #[must_use]
    pub fn new(tapes: Vec<EventTape>) -> Self {
        Self::over(tapes.into_iter())
    }
}

impl<I: Iterator<Item = EventTape>> TapeReader<I> {
    /// Reads the tapes `source` yields, in the order of the chunks they recorded.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_core::{LineCount, NormalizedInput, ParseLimits, StreamBudget};
    /// use fast_yaml_core::events::{EventTape, TapeReader};
    ///
    /// let budget = StreamBudget::new(ParseLimits::default());
    /// let input = NormalizedInput::new("a: 1")?;
    /// let tapes = std::iter::once_with(|| EventTape::record(&input, &budget, LineCount::ZERO));
    /// assert_eq!(TapeReader::over(tapes).count(), 6);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn over(source: I) -> Self {
        Self {
            tapes: Some(source),
            segments: Vec::new().into_iter(),
            items: SegmentReader::default(),
            error: None,
            cursor: DocumentCursor::default(),
            preceding: 0,
        }
    }

    /// Zero-based index of the document the next event belongs to, like
    /// [`EventStream::document`].
    #[must_use]
    pub const fn document(&self) -> DocumentIndex {
        DocumentIndex::new(self.cursor.index())
    }
}

impl<I: Iterator<Item = EventTape>> Iterator for TapeReader<I> {
    type Item = ParseResult<EventItem<'static>>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(item) = self.items.next() {
                match item.event {
                    Event::DocumentStart { explicit } => self
                        .cursor
                        .observe(&saphyr_parser::Event::DocumentStart(explicit)),
                    Event::DocumentEnd => self.cursor.observe(&saphyr_parser::Event::DocumentEnd),
                    _ => {}
                }
                return Some(Ok(item));
            }
            if let Some(segment) = self.segments.next() {
                self.items = SegmentReader::new(segment);
                continue;
            }
            if let Some(error) = self.error.take() {
                let preceding = DocumentCount::new(self.preceding);
                self.tapes = None;
                return Some(Err(error.relocated(LineCount::ZERO, preceding)));
            }
            let Some(tape) = self.tapes.as_mut()?.next() else {
                self.tapes = None;
                return None;
            };
            if tape.start == TapeStart::ChunkStart {
                self.preceding = self.cursor.index();
            }
            self.segments = tape.segments.0.into_iter();
            self.error = tape.error;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LineCount;
    use crate::limits::{LimitKind, MaxAliasBytes};
    use std::assert_matches;
    use std::fmt::Write;

    impl Event<'_> {
        /// Detaches the event from the input text.
        fn into_owned(self) -> Event<'static> {
            match self {
                Self::Scalar {
                    value,
                    style,
                    anchor,
                    tag,
                } => Event::Scalar {
                    value: Cow::Owned(value.into_owned()),
                    style,
                    anchor,
                    tag: tag.map(Tag::into_owned),
                },
                Self::SequenceStart { anchor, tag } => Event::SequenceStart {
                    anchor,
                    tag: tag.map(Tag::into_owned),
                },
                Self::MappingStart { anchor, tag } => Event::MappingStart {
                    anchor,
                    tag: tag.map(Tag::into_owned),
                },
                Self::StreamStart => Event::StreamStart,
                Self::StreamEnd => Event::StreamEnd,
                Self::DocumentStart { explicit } => Event::DocumentStart { explicit },
                Self::DocumentEnd => Event::DocumentEnd,
                Self::Alias(id) => Event::Alias(id),
                Self::SequenceEnd => Event::SequenceEnd,
                Self::MappingEnd => Event::MappingEnd,
            }
        }
    }

    fn stream<'a>(input: &'a NormalizedInput<'_>) -> EventStream<'a> {
        EventStream::new(input, ParseLimits::default())
    }

    fn events<'a>(
        input: &'a NormalizedInput<'_>,
        limits: ParseLimits,
    ) -> ParseResult<Vec<Event<'a>>> {
        EventStream::new(input, limits)
            .map(|item| item.map(|item| item.event))
            .collect()
    }

    fn default_events(text: &str) -> ParseResult<Vec<Event<'static>>> {
        let input = NormalizedInput::new(text).unwrap();
        events(&input, ParseLimits::default())
            .map(|all| all.into_iter().map(Event::into_owned).collect())
    }

    #[test]
    fn a_long_tape_replays_across_segments() {
        let text: String = (0..SEGMENT_ITEMS * 3).fold(String::new(), |mut out, i| {
            writeln!(out, "- {i}").unwrap();
            out
        });
        let input = NormalizedInput::new(&text).unwrap();
        let budget = StreamBudget::new(ParseLimits::default());
        let tape = EventTape::record(&input, &budget, LineCount::ZERO);
        assert!(tape.segments.0.len() > 3);
        assert!(
            tape.segments
                .0
                .iter()
                .all(|s| s.records.len() <= SEGMENT_ITEMS)
        );
        let replayed: Vec<_> = TapeReader::new(vec![tape])
            .map(|item| item.unwrap().event)
            .collect();
        let live: Vec<_> = stream(&input)
            .map(|item| item.unwrap().event)
            .filter(|event| !matches!(event, Event::StreamStart | Event::StreamEnd))
            .collect();
        assert_eq!(replayed, live);
    }

    #[test]
    fn packed_positions_saturate_at_u32_max() {
        let limit = u32::MAX as usize;
        for (number, expected) in [
            (1, 1),
            (limit, limit),
            (limit + 1, limit),
            (usize::MAX, limit),
        ] {
            let number = OneBased::new(number).unwrap();
            assert_eq!(PackedNumber::pack(number).unpack().get(), expected);
        }
    }

    #[test]
    fn scalars_around_the_segment_size_replay_whole() {
        let lengths = [SEGMENT_BYTES - 1, SEGMENT_BYTES, SEGMENT_BYTES + 1, 0, 3];
        let text: String = lengths.iter().fold(String::new(), |mut out, len| {
            writeln!(out, "- \"{}\"", "x".repeat(*len)).unwrap();
            out
        });
        let input = NormalizedInput::new(&text).unwrap();
        let budget = StreamBudget::new(ParseLimits::default());
        let tape = EventTape::record(&input, &budget, LineCount::ZERO);
        let replayed: Vec<_> = TapeReader::new(vec![tape])
            .filter_map(|item| match item.unwrap().event {
                Event::Scalar { value, .. } => Some(value.len()),
                _ => None,
            })
            .collect();
        assert_eq!(replayed, lengths);
    }

    #[test]
    fn long_texts_close_a_segment_before_it_holds_all_its_records() {
        let text = format!("- {}\n", "x".repeat(SEGMENT_BYTES)).repeat(4);
        let input = NormalizedInput::new(&text).unwrap();
        let budget = StreamBudget::new(ParseLimits::default());
        let tape = EventTape::record(&input, &budget, LineCount::ZERO);
        // One segment per scalar, and one for the two closing events.
        assert_eq!(tape.segments.0.len(), 5);
        let scalars = TapeReader::new(vec![tape])
            .filter(|item| {
                matches!(&item.as_ref().unwrap().event, Event::Scalar { value, .. } if value.len() == SEGMENT_BYTES)
            })
            .count();
        assert_eq!(scalars, 4);
    }

    #[test]
    fn a_tape_of_long_texts_holds_little_more_than_it_uses() {
        // 1000 bytes is no power of two, so a doubled text buffer overshoots the segment.
        for length in [1000, SEGMENT_BYTES] {
            let text = format!("- {}\n", "x".repeat(length)).repeat(200);
            let input = NormalizedInput::new(&text).unwrap();
            let budget = StreamBudget::new(ParseLimits::default());
            let tape = EventTape::record(&input, &budget, LineCount::ZERO);
            let (mut held, mut used) = (0, 0);
            for segment in &tape.segments.0 {
                held += segment.records.capacity() * size_of::<Record>() + segment.text.capacity();
                used += segment.records.len() * size_of::<Record>() + segment.text.len();
            }
            assert!(
                held <= used + used / 10,
                "texts of {length} bytes: {held} bytes held, {used} used"
            );
        }
    }

    #[test]
    fn a_chunk_appended_to_a_later_slice_counts_the_documents_of_the_earlier_ones() {
        let budget = StreamBudget::new(ParseLimits::default());
        let first = NormalizedInput::new("a\n---\nb\n").unwrap();
        let mut recorder = TapeRecorder::new(&first, &budget, LineCount::ZERO);
        let mut slices: Vec<_> =
            std::iter::from_fn(|| recorder.next_slice(NonZeroUsize::MIN)).collect();
        slices.last_mut().unwrap().append(
            &NormalizedInput::new("---\n[\n").unwrap(),
            &budget,
            LineCount::new(3),
        );
        let error = TapeReader::new(slices).find_map(Result::err).unwrap();
        assert_eq!(error.document_index().get(), 2);
    }

    #[test]
    fn appended_chunks_replay_like_the_stream_up_to_its_error() {
        let budget = StreamBudget::new(ParseLimits::default());
        let mut tape = EventTape::default();
        for (chunk, lines) in [("a: 1\n", 0), ("---\nb\n---\n[\n", 1), ("---\nc\n", 5)] {
            let input = NormalizedInput::new(chunk).unwrap();
            tape.append(&input, &budget, LineCount::new(lines));
        }
        assert!(tape.is_failed());
        let whole = NormalizedInput::new("a: 1\n---\nb\n---\n[\n").unwrap();
        let replayed: Vec<_> = TapeReader::new(vec![tape])
            .map(|item| format!("{:?}", item.map(|item| (item.event, item.at))))
            .collect();
        let live: Vec<_> = stream(&whole)
            .filter(|item| {
                !matches!(item, Ok(item) if matches!(item.event, Event::StreamStart | Event::StreamEnd))
            })
            .map(|item| format!("{:?}", item.map(|item| (item.event, item.at))))
            .collect();
        assert_eq!(replayed, live);
    }

    #[test]
    fn yields_events_through_stream_end() {
        let all = default_events("a: 1").unwrap();
        assert_eq!(all.first(), Some(&Event::StreamStart));
        assert_eq!(all.last(), Some(&Event::StreamEnd));
        assert_matches!(all[1], Event::DocumentStart { explicit: false });
    }

    #[test]
    fn maps_style_anchor_and_tag() {
        let all = default_events("- &x !!set 'v'\n- *x\n").unwrap();
        let Event::Scalar {
            style, anchor, tag, ..
        } = &all[3]
        else {
            panic!("scalar expected, got {:?}", all[3]);
        };
        assert_eq!(*style, ScalarStyle::SingleQuoted);
        assert_eq!(tag.as_ref().map(Tag::suffix), Some("set"));
        assert_eq!(all[4], Event::Alias(anchor.unwrap()));
    }

    #[test]
    fn collection_starts_carry_anchor_and_tag() {
        let all = default_events("&s !!set {a}\n").unwrap();
        let Event::MappingStart { anchor, tag } = &all[2] else {
            panic!("mapping start expected, got {:?}", all[2]);
        };
        assert!(anchor.is_some());
        assert_eq!(tag.as_ref().map(Tag::suffix), Some("set"));

        let all = default_events("&q !!seq [1]\n").unwrap();
        let Event::SequenceStart { anchor, tag } = &all[2] else {
            panic!("sequence start expected, got {:?}", all[2]);
        };
        assert!(anchor.is_some());
        assert_eq!(tag.as_ref().map(Tag::suffix), Some("seq"));
    }

    #[test]
    fn verbatim_tag_has_empty_handle() {
        let all = default_events("!<tag:yaml.org,2002:int> 7\n").unwrap();
        let Event::Scalar { tag: Some(tag), .. } = &all[2] else {
            panic!("tagged scalar expected, got {:?}", all[2]);
        };
        assert_eq!(tag.handle(), "");
        assert_eq!(tag.suffix(), "tag:yaml.org,2002:int");
    }

    #[test]
    fn anchors_are_distinct_and_aliases_name_them() {
        let all = default_events("- &a 1\n- &b 2\n- *b\n- *a\n").unwrap();
        let ids: Vec<_> = all
            .iter()
            .filter_map(|event| match event {
                Event::Scalar { anchor, .. } => *anchor,
                _ => None,
            })
            .collect();
        let aliases: Vec<_> = all
            .iter()
            .filter_map(|event| match event {
                Event::Alias(id) => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        assert_eq!(aliases, [ids[1], ids[0]]);
    }

    #[test]
    fn tag_equality_and_debug_hide_parser_types() {
        let tag = Tag::new("!", "foo");
        assert_eq!(tag, Tag::new(String::from("!"), String::from("foo")));
        assert_ne!(tag, Tag::new("!", "bar"));
        assert_eq!(format!("{tag:?}"), r#"Tag { handle: "!", suffix: "foo" }"#);
    }

    #[test]
    fn stream_debug_reports_position_only() {
        let input = NormalizedInput::new("a").unwrap();
        let text = format!("{:?}", stream(&input));
        assert!(
            text.starts_with("EventStream { document: 0, done: false"),
            "{text}"
        );
    }

    #[test]
    fn stops_after_first_error() {
        let input = NormalizedInput::new("a: [").unwrap();
        let mut events = stream(&input);
        assert!(events.any(|item| item.is_err()));
        assert!(events.next().is_none());
    }

    #[test]
    fn unknown_alias_is_an_error() {
        assert!(default_events("[*a]").is_err());
        assert!(default_events("&a 1\n---\n*a\n").is_err());
    }

    #[test]
    fn enforces_limits() {
        let limits = ParseLimits {
            max_depth: crate::MaxDepth::new(1).unwrap(),
            ..ParseLimits::default()
        };
        let input = NormalizedInput::new("[[1]]").unwrap();
        assert_matches!(
            events(&input, limits),
            Err(ParseError::LimitExceeded {
                kind: LimitKind::Depth(_),
                ..
            })
        );
    }

    #[test]
    fn scan_ahead_limit_rejects_a_root_flow_collection() {
        let limits = ParseLimits {
            max_scan_ahead: crate::MaxScanAhead::new(8).unwrap(),
            ..ParseLimits::default()
        };
        let input = NormalizedInput::new("[1, 2, 3, 4, 5, 6, 7, 8, 9]").unwrap();
        assert_matches!(
            events(&input, limits),
            Err(ParseError::LimitExceeded {
                kind: LimitKind::ScanAhead(_),
                ..
            })
        );
        let input = NormalizedInput::new("a: [1, 2, 3, 4, 5, 6, 7, 8, 9]").unwrap();
        assert!(events(&input, limits).is_ok());
    }

    #[test]
    fn sharing_anchors_lifts_only_the_copy_limit() {
        let wrappers: String = (0..100).fold(String::new(), |mut acc, i| {
            write!(acc, "&a{i} [").unwrap();
            acc
        });
        let text = format!("{wrappers}{}0{}", "1, ".repeat(2000), "]".repeat(100));
        let input = NormalizedInput::new(&text).unwrap();
        let limits = ParseLimits {
            max_alias_bytes: MaxAliasBytes::new(1 << 20).unwrap(),
            ..ParseLimits::default()
        };
        assert_matches!(
            events(&input, limits),
            Err(ParseError::LimitExceeded {
                kind: LimitKind::AnchorCopies(_),
                ..
            })
        );
        let shared = EventStream::new(&input, limits).sharing_anchors();
        assert!(shared.collect::<Result<Vec<_>, _>>().is_ok());

        let cross = NormalizedInput::new("&a 1\n---\n*a\n").unwrap();
        let shared = EventStream::new(&cross, ParseLimits::default()).sharing_anchors();
        assert!(shared.collect::<Result<Vec<_>, _>>().is_err());
    }

    #[test]
    fn rejects_invalid_merge_value() {
        let input = NormalizedInput::new("{<<: 1}").unwrap();
        assert_matches!(
            events(&input, ParseLimits::default()),
            Err(ParseError::Merge { .. })
        );
    }

    #[test]
    fn reports_document_index() {
        let input = NormalizedInput::new("a\n---\nb\n").unwrap();
        let mut events = stream(&input);
        let mut seen = Vec::new();
        while let Some(item) = events.next() {
            if let Event::Scalar { .. } = item.unwrap().event {
                seen.push(events.document().get());
            }
        }
        assert_eq!(seen, [0, 1]);
        assert_eq!(events.document().get(), 2);
    }

    #[test]
    fn document_index_after_error_is_the_failing_document() {
        let input = NormalizedInput::new("a\n---\n[\n").unwrap();
        let mut events = stream(&input);
        assert!(events.any(|item| item.is_err()));
        assert_eq!(events.document().get(), 1);
    }

    #[test]
    fn items_carry_the_end_of_their_token() {
        let input = NormalizedInput::new("a: \"bc\"\n---\nd\n...\n").unwrap();
        let items: Vec<_> = stream(&input).collect::<Result<_, _>>().unwrap();
        let span_of = |wanted: &Event<'_>| {
            let item = items.iter().find(|item| &item.event == wanted).unwrap();
            (
                (item.at.line().get(), item.at.column().get()),
                (item.end.line().get(), item.end.column().get()),
            )
        };
        let quoted = Event::Scalar {
            value: "bc".into(),
            style: ScalarStyle::DoubleQuoted,
            anchor: None,
            tag: None,
        };
        assert_eq!(span_of(&quoted), ((1, 4), (1, 8)));
        assert_eq!(
            span_of(&Event::DocumentStart { explicit: true }),
            ((2, 1), (2, 4))
        );
    }

    #[test]
    fn events_without_a_public_form_are_skipped_the_same_way_on_both_paths() {
        use saphyr_parser::Event as Raw;
        let span = Span::empty(saphyr_parser::Marker::new(0, 1, 0));
        for raw in [Raw::Nothing, Raw::Alias(0)] {
            assert!(item_of(&raw, span, None).is_none(), "{raw:?}");
            assert!(EventStream::convert(raw).is_none());
        }
        assert!(item_of(&Raw::Alias(3), span, None).is_some());
    }
}
