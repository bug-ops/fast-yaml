//! Writes the source's comments and blank lines back between the formatted nodes.

use saphyr_parser::{Event, ScalarStyle, Span, Tag};

use super::{Cursor, StreamingFormatter};
use crate::emitter::EmitterConfig;
use crate::error::{EmitError, EmitResult, UnsupportedCommentKind};
use crate::events::ScalarStyle as CoreStyle;
use crate::limits::MaxScanAhead;
use crate::marker::{line_end, quoted_end};
use crate::position::{OneBased, SourcePosition};
use crate::scalar::resolve_scalar_raw;
use crate::scan_guard::GuardedParser;
use crate::streaming::Context;
use crate::streaming::style::{BlankLines, CommentPolicy};
use crate::streaming::traits::FormatterBackend;
use crate::streaming::trivia::has_blank_line;
use crate::streaming::trivia::{Comment, Placement, Trivia, TriviaReader, is_format_ignore};

/// A `format-ignore` entry being formatted, to be replaced by its source text.
struct Verbatim {
    /// Number of open collections around the entry.
    depth: usize,
    out_start: usize,
    src_start: usize,
    /// Byte offset just past the last comment written inside the entry.
    comment_end: usize,
}

/// State of the comments and blank lines still to be written.
pub(super) struct Weave<'a> {
    reader: TriviaReader<'a>,
    /// Items read before the next node.
    pending: Vec<Trivia<'a>>,
    /// Items between the properties of the next node and its content.
    after_properties: Vec<Trivia<'a>>,
    /// Comment on the header line of the next block scalar.
    header: Option<Comment<'a>>,
    blanks: usize,
    /// Whether nothing has been written in the current document or collection yet.
    just_opened: bool,
    /// Output length right after a comment that still lacks its line break.
    open_comment: Option<usize>,
    /// Output length right after the last comment, with its line break if written.
    commented_line: Option<usize>,
    written: usize,
    last_position: SourcePosition,
    /// Position of a `format-ignore` directive not yet applied to an entry.
    ignore: Option<SourcePosition>,
    verbatim: Option<Verbatim>,
    /// Position of the first `format-ignore` directive applied to an entry.
    ignored: Option<SourcePosition>,
    /// Whether the output holds a shape whose comments may move when it is formatted again.
    unsettled: bool,
    /// Byte offset of the event being processed.
    node_start: usize,
}

/// Source facts about a collection start, needed once it is written.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct SourceShape {
    /// Column of the block entries; `None` for a flow collection, which owns every comment
    /// read before its end.
    pub(super) column: Option<usize>,
}

impl<'a> Weave<'a> {
    /// Returns `None` when the configuration keeps neither comments nor blank lines.
    pub(super) fn new(config: &EmitterConfig, source: &'a str) -> Option<Self> {
        // Without a `#` or a blank line there is nothing to keep, and nothing to pay for.
        let keeps = (config.comments == CommentPolicy::Keep
            && memchr::memchr(b'#', source.as_bytes()).is_some())
            || (config.style.blank_lines != BlankLines::Strip && has_blank_line(source));
        keeps.then(|| Self {
            reader: TriviaReader::new(source, config.comments),
            pending: Vec::new(),
            after_properties: Vec::new(),
            header: None,
            blanks: 0,
            just_opened: true,
            open_comment: None,
            commented_line: None,
            written: 0,
            last_position: SourcePosition::new(OneBased::from_index(0), OneBased::from_index(0)),
            ignore: None,
            verbatim: None,
            ignored: None,
            unsettled: false,
            node_start: 0,
        })
    }

    /// Declares the text of the scalar at `node_start` as content.
    fn declare_scalar(&mut self, style: ScalarStyle, span: Span) -> EmitResult<()> {
        let start = self.node_start;
        let reader = &mut self.reader;
        let source = reader.source();
        let span_end = reader.offset(span.end);
        let end = match style {
            ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted => quoted_end(source, start),
            ScalarStyle::Literal | ScalarStyle::Folded => {
                let header_end = line_end(source, start).min(span_end);
                // The header line holds only indicators and a comment.
                let mut header = Vec::new();
                reader.gap(header_end, &mut header, &mut Vec::new());
                self.header = header.into_iter().find_map(|item| match item {
                    Trivia::Comment(comment) => Some(comment),
                    Trivia::Blank => None,
                });
                let indicators = source.get(start..header_end).unwrap_or_default();
                let keep = indicators
                    .split('#')
                    .next()
                    .is_some_and(|i| i.contains('+'));
                let body = source.get(start..span_end).unwrap_or_default();
                if keep {
                    span_end
                } else {
                    start + body.trim_end().len()
                }
            }
            ScalarStyle::Plain => {
                // A plain scalar cannot hold ` #`: such a span would swallow a comment.
                if holds_comment(source.get(start..span_end).unwrap_or_default()) {
                    return Err(unsupported(
                        SourcePosition::from_marker(span.start),
                        UnsupportedCommentKind::Unplaced,
                    ));
                }
                span_end
            }
        };
        reader.content(start, end);
        Ok(())
    }

    fn has_comment(items: &[Trivia<'a>]) -> bool {
        items.iter().any(|item| matches!(item, Trivia::Comment(_)))
    }
}

/// Reads the trivia around a node with no text of its own, which all goes before its entry.
fn read_textless<'a>(
    reader: &mut TriviaReader<'a>,
    pending: &mut Vec<Trivia<'a>>,
    properties: &mut Vec<Trivia<'a>>,
    context: Context,
) {
    reader.empty_entry(pending, properties);
    reader.tail(pending);
    if context == Context::MappingKey {
        reader.empty_key(pending, properties);
    }
    pending.append(properties);
}

/// Error for a comment that cannot be written back.
const fn unsupported(position: SourcePosition, kind: UnsupportedCommentKind) -> EmitError {
    EmitError::UnsupportedComment { position, kind }
}

impl<'a, B: FormatterBackend> StreamingFormatter<'a, B> {
    /// The weave, known to be absent at compile time for a backend that never weaves.
    #[inline]
    pub(super) const fn weave(&self) -> Option<&Weave<'a>> {
        if B::WEAVES { self.weave.as_ref() } else { None }
    }

    #[inline]
    const fn weave_mut(&mut self) -> Option<&mut Weave<'a>> {
        if B::WEAVES { self.weave.as_mut() } else { None }
    }

    /// Reads the text up to `event` and writes what belongs after the previous node.
    #[inline]
    pub(super) fn read_trivia(&mut self, event: &Event<'_>, span: Span) -> EmitResult<SourceShape> {
        if self.weave().is_none() {
            return Ok(SourceShape::default());
        }
        self.read_trivia_woven(event, span)
    }

    #[inline(never)]
    fn read_trivia_woven(&mut self, event: &Event<'_>, span: Span) -> EmitResult<SourceShape> {
        // An implicit null is not in `scopes`, so its parent is the collection holding it.
        let in_flow = self
            .scopes
            .last()
            .is_some_and(|s| s.source_column.is_none());
        let context = self.current_context();
        let mut shape = SourceShape::default();
        let Some(weave) = self.weave_mut() else {
            return Ok(shape);
        };
        let reader = &mut weave.reader;
        let source = reader.source();
        let start = reader.offset(span.start);
        weave.node_start = start;
        let (pending, properties) = (&mut weave.pending, &mut weave.after_properties);
        match event {
            // An implicit null has no text of its own, though its span may cover what follows it.
            Event::Scalar(value, style, ..)
                if span.start == span.end || (value.is_empty() && *style == ScalarStyle::Plain) =>
            {
                read_textless(reader, pending, properties, context);
            }
            Event::Scalar(_, style, ..) => {
                reader.gap(start, pending, properties);
                weave.declare_scalar(*style, span)?;
            }
            Event::Alias(_) => {
                reader.gap(start, pending, properties);
                let end = reader.offset(span.end);
                reader.content(start, end);
            }
            Event::SequenceStart(..) | Event::MappingStart(..) => {
                // A sequence whose first entry is empty starts past that entry's `-`.
                let start = match event {
                    Event::SequenceStart(..)
                        if !matches!(source.as_bytes().get(start), Some(b'-' | b'[')) =>
                    {
                        // The collection may be the value of a key read up to its name.
                        reader.skip_value_indicator();
                        reader.next_dash().map_or(start, |dash| dash.min(start))
                    }
                    _ => start,
                };
                weave.node_start = start;
                reader.gap(start, pending, properties);
                // Nothing inside a flow collection is block, and finding columns there would
                // rescan its line for every entry.
                if !in_flow && !matches!(source.as_bytes().get(start), Some(b'[' | b'{')) {
                    let line_start = source[..start].rfind(['\n', '\r']).map_or(0, |i| i + 1);
                    let entry = if matches!(event, Event::SequenceStart(..)) {
                        dash_before(source, start, None).unwrap_or(start)
                    } else {
                        start
                    };
                    shape.column = Some(source[line_start..entry.max(line_start)].chars().count());
                }
            }
            Event::SequenceEnd | Event::MappingEnd => {
                reader.gap(start, pending, properties);
                if matches!(source.as_bytes().get(start), Some(b']' | b'}')) {
                    reader.content(start, start + 1);
                }
            }
            Event::DocumentStart(_) | Event::DocumentEnd | Event::StreamEnd => {
                reader.gap(start, pending, properties);
            }
            Event::StreamStart | Event::Nothing => {}
        }
        if let Event::Scalar(value, ScalarStyle::Plain, anchor, tag) = event
            && value.is_empty()
            && (*anchor > 0 || tag.is_some())
        {
            weave.unsettled = true;
        }
        // Properties seen on the way to a node without any belong to an earlier empty node.
        let has_properties = match event {
            Event::Scalar(_, _, anchor, tag) => *anchor > 0 || tag.is_some(),
            Event::SequenceStart(anchor, tag) | Event::MappingStart(anchor, tag) => {
                *anchor > 0 || tag.is_some()
            }
            _ => false,
        };
        if !has_properties {
            weave.pending.append(&mut weave.after_properties);
        }
        // Comments among node properties may land elsewhere when read back.
        weave.unsettled |= Weave::has_comment(&weave.after_properties);
        // A comment after the properties stays there even when content precedes it on the line.
        for item in &mut weave.after_properties {
            if let Trivia::Comment(comment) = item
                && comment.placement == Placement::Tail
            {
                comment.placement = Placement::Trailing;
            }
        }
        let tail = weave
            .pending
            .iter()
            .position(|item| matches!(item, Trivia::Comment(c) if c.placement == Placement::Tail));
        if let Some(index) = tail
            && let Trivia::Comment(comment) = weave.pending.remove(index)
        {
            self.append_comment(comment)?;
        }
        Ok(shape)
    }

    /// Records a comment about to be written, refusing one that has no place.
    fn account(&mut self, comment: Comment<'_>) -> EmitResult<()> {
        if self.scopes.last().is_some_and(|scope| scope.in_key) {
            return Err(unsupported(
                comment.position,
                UnsupportedCommentKind::ExplicitKey,
            ));
        }
        // Flow collections are rewritten as blocks, so a comment inside one has no column of
        // its own to keep.
        let in_flow = self
            .scopes
            .last()
            .is_some_and(|scope| scope.source_column.is_none());
        if let Some(weave) = self.weave_mut() {
            weave.unsettled |= in_flow;
            weave.written += 1;
            weave.last_position = comment.position;
            if let Some(verbatim) = weave.verbatim.as_mut() {
                verbatim.comment_end = verbatim.comment_end.max(comment.end);
            }
        }
        Ok(())
    }

    fn newline(&mut self) {
        self.output.push('\n');
        self.last_char_newline = true;
    }

    fn trim_trailing_spaces(&mut self) {
        let len = self.output.trim_end_matches(' ').len();
        self.output.truncate(len);
    }

    /// Writes `comment` at the end of the last written line.
    fn append_comment(&mut self, comment: Comment<'a>) -> EmitResult<()> {
        let len = self.output.len();
        if self
            .weave
            .as_ref()
            .is_some_and(|weave| weave.commented_line == Some(len))
        {
            // A second comment on a line would become part of the first.
            self.mark_unsettled();
            let column = self.node_column;
            return self.write_own_lines(vec![Trivia::Comment(comment)], column);
        }
        self.account(comment)?;
        let complete = self.output.ends_with('\n');
        if complete {
            self.output.pop();
        }
        self.trim_trailing_spaces();
        if !self.output.is_empty() && !self.output.ends_with('\n') {
            self.output.push(' ');
        }
        self.output.push_str(comment.text);
        if complete {
            self.newline();
        } else {
            self.last_char_newline = false;
        }
        let len = self.output.len();
        if let Some(weave) = self.weave_mut() {
            weave.commented_line = Some(len);
            if !complete {
                weave.open_comment = Some(len);
            }
        }
        Ok(())
    }

    /// Whether the last written text is a comment, so nothing else may follow on its line.
    #[inline]
    pub(super) fn comment_is_open(&self) -> bool {
        self.weave()
            .is_some_and(|weave| weave.open_comment == Some(self.output.len()))
    }

    /// Writes the blank lines read since the last written line, if they may appear here.
    #[inline]
    pub(super) fn settle_blanks(&mut self) {
        let Some(weave) = self.weave_mut() else {
            return;
        };
        let blanks = std::mem::take(&mut weave.blanks);
        if weave.just_opened || !self.output.ends_with('\n') {
            return;
        }
        let kept = match self.config.style.blank_lines {
            BlankLines::Strip => 0,
            BlankLines::Single => blanks.min(1),
            BlankLines::Preserve => blanks,
        };
        for _ in 0..kept {
            self.output.push('\n');
        }
    }

    /// Writes `items` on lines of their own at `column`.
    fn write_own_lines(&mut self, items: Vec<Trivia<'a>>, column: usize) -> EmitResult<()> {
        for item in items {
            match item {
                Trivia::Blank => {
                    if let Some(weave) = self.weave_mut() {
                        weave.blanks += 1;
                    }
                }
                Trivia::Comment(comment) => {
                    self.account(comment)?;
                    if !self.output.is_empty() && !self.output.ends_with('\n') {
                        self.trim_trailing_spaces();
                        self.newline();
                    }
                    self.settle_blanks();
                    self.push_spaces(column);
                    self.output.push_str(comment.text);
                    self.newline();
                    let len = self.output.len();
                    if let Some(weave) = self.weave_mut() {
                        weave.commented_line = Some(len);
                        weave.just_opened = false;
                        if is_format_ignore(comment.text) {
                            weave.ignore = Some(comment.position);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Writes `items` after what the current line already holds, breaking before `column`.
    fn write_after_indicator(&mut self, items: Vec<Trivia<'a>>, column: usize) -> EmitResult<()> {
        let mut commented = false;
        for item in items {
            match item {
                Trivia::Comment(comment) if comment.placement == Placement::Trailing => {
                    self.append_comment(comment)?;
                    commented = true;
                }
                Trivia::Comment(_) => {
                    self.write_own_lines(vec![item], column)?;
                    commented = true;
                }
                // Blank lines between the comments and the node are kept.
                Trivia::Blank if commented => self.write_own_lines(vec![item], column)?,
                Trivia::Blank => {}
            }
        }
        if self.comment_is_open() {
            self.newline();
        }
        self.settle_blanks();
        if self.output.ends_with('\n') {
            self.push_spaces(column);
            self.last_char_newline = column == 0;
        }
        Ok(())
    }

    fn take_pending(&mut self) -> Vec<Trivia<'a>> {
        self.weave_mut()
            .map_or_else(Vec::new, |weave| std::mem::take(&mut weave.pending))
    }

    /// Writes what belongs before the entry's line; returns what goes after its `- `.
    #[inline]
    pub(super) fn write_before_entry(&mut self, ctx: Context) -> EmitResult<Vec<Comment<'a>>> {
        if self.weave().is_none() {
            return Ok(Vec::new());
        }
        self.write_before_entry_woven(ctx)
    }

    #[inline(never)]
    fn write_before_entry_woven(&mut self, ctx: Context) -> EmitResult<Vec<Comment<'a>>> {
        let mut before = self.take_pending();
        let mut after = Vec::new();
        // Once a comment follows the dash, so do the ones after it.
        if ctx == Context::Sequence
            && let Some(first) = before.iter().position(
                |item| matches!(item, Trivia::Comment(c) if c.placement == Placement::Trailing),
            )
        {
            after.extend(before.drain(first..).filter_map(|item| match item {
                Trivia::Comment(comment) => Some(comment),
                Trivia::Blank => None,
            }));
        }
        if self.cursor == Cursor::AfterDash && Weave::has_comment(&before) {
            // Above the whole `- - ` line, so that the next run finds them in the same place.
            let line_start = self.output.rfind('\n').map_or(0, |i| i + 1);
            let line = self.output.split_off(line_start);
            self.write_own_lines(before, line.len() - line.trim_start_matches(' ').len())?;
            self.output.push_str(&line);
            self.last_char_newline = false;
        } else {
            let column = self.column().0;
            self.write_own_lines(before, column)?;
            self.settle_blanks();
        }
        Ok(after)
    }

    /// Writes the comments that followed an entry's `- ` indicator.
    #[inline]
    pub(super) fn write_after_dash(&mut self, comments: Vec<Comment<'a>>) -> EmitResult<()> {
        if self.weave().is_none() {
            return Ok(());
        }
        self.write_after_dash_woven(comments)
    }

    #[inline(never)]
    fn write_after_dash_woven(&mut self, comments: Vec<Comment<'a>>) -> EmitResult<()> {
        if comments.is_empty() {
            return Ok(());
        }
        let column = self.column().0 + super::DASH_WIDTH;
        let items = comments.into_iter().map(Trivia::Comment).collect();
        self.write_after_indicator(items, column)
    }

    /// Writes what belongs between `key:` and its scalar value; `false` when there is nothing,
    /// so the value follows on the same line.
    #[inline]
    pub(super) fn write_before_value(&mut self) -> EmitResult<bool> {
        if self.weave().is_none() {
            return Ok(false);
        }
        self.write_before_value_woven()
    }

    #[inline(never)]
    fn write_before_value_woven(&mut self) -> EmitResult<bool> {
        let open = self.comment_is_open();
        let Some(weave) = self.weave_mut() else {
            return Ok(false);
        };
        weave.blanks = 0;
        if !open && !Weave::has_comment(&weave.pending) {
            weave.pending.clear();
            return Ok(false);
        }
        let items = self.take_pending();
        let column = self.column().0 + self.indent.get();
        self.write_after_indicator(items, column)?;
        Ok(true)
    }

    /// Writes the comments on the `---` line before it is broken.
    #[inline]
    pub(super) fn write_marker_comments(&mut self) -> EmitResult<()> {
        if self.weave().is_none() {
            return Ok(());
        }
        self.write_marker_comments_woven()
    }

    #[inline(never)]
    fn write_marker_comments_woven(&mut self) -> EmitResult<()> {
        let Some(weave) = self.weave_mut() else {
            return Ok(());
        };
        let mut trailing = Vec::new();
        weave.pending.retain(|item| match item {
            Trivia::Comment(comment) if comment.placement == Placement::Trailing => {
                trailing.push(*comment);
                false
            }
            _ => true,
        });
        trailing
            .into_iter()
            .try_for_each(|comment| self.append_comment(comment))
    }

    /// Writes the comments between a node's properties and its content at `column`.
    ///
    /// Returns `false` when there are none, so the content follows the properties.
    #[inline]
    pub(super) fn write_after_properties(&mut self, column: usize) -> EmitResult<bool> {
        if self.weave().is_none() {
            return Ok(false);
        }
        self.write_after_properties_woven(column)
    }

    #[inline(never)]
    fn write_after_properties_woven(&mut self, column: usize) -> EmitResult<bool> {
        let items = match self.weave_mut() {
            Some(weave) if Weave::has_comment(&weave.after_properties) => {
                std::mem::take(&mut weave.after_properties)
            }
            _ => return Ok(false),
        };
        self.write_after_indicator(items, column)?;
        Ok(true)
    }

    /// Treats the comments after the properties of a key as comments before the key.
    #[inline]
    pub(super) fn move_properties_before(&mut self) {
        if let Some(weave) = self.weave_mut() {
            weave.pending.append(&mut weave.after_properties);
        }
    }

    /// Whether the next node holds a comment inside its own text.
    #[inline]
    pub(super) fn has_inner_comment(&self) -> bool {
        self.weave().is_some_and(|weave| {
            weave.header.is_some() || Weave::has_comment(&weave.after_properties)
        })
    }

    /// Writes the comment of a block scalar header, before its line break.
    #[inline]
    pub(super) fn write_header_comment(&mut self) -> EmitResult<()> {
        let Some(comment) = self.weave_mut().and_then(|weave| weave.header.take()) else {
            return Ok(());
        };
        self.account(comment)?;
        self.output.push(' ');
        self.output.push_str(comment.text);
        Ok(())
    }

    /// Error for a comment inside a key that has to be written as an explicit key.
    pub(super) fn long_key_comment(&self) -> EmitError {
        let position = self.weave().map_or_else(
            || SourcePosition::new(OneBased::from_index(0), OneBased::from_index(0)),
            |weave| weave.last_position,
        );
        unsupported(position, UnsupportedCommentKind::LongKey)
    }

    /// Error if a `format-ignore` directive precedes an entry that cannot be kept verbatim.
    #[inline]
    pub(super) fn refuse_ignore(&self) -> EmitResult<()> {
        self.weave()
            .and_then(|weave| weave.ignore)
            .map_or(Ok(()), |position| {
                Err(unsupported(position, UnsupportedCommentKind::ExplicitKey))
            })
    }

    /// Starts keeping the entry that begins here verbatim, if a directive asked for it.
    ///
    /// Call it with the output cursor where the entry's first character goes.
    #[inline]
    pub(super) fn mark_entry(&mut self, ctx: Context) -> EmitResult<()> {
        if self.weave().is_none() {
            return Ok(());
        }
        self.mark_entry_woven(ctx)
    }

    #[inline(never)]
    fn mark_entry_woven(&mut self, ctx: Context) -> EmitResult<()> {
        let depth = self.scopes.len();
        let out_start = self.output.len();
        let (flow, in_key, column) = self.scopes.last().map_or((false, false, None), |s| {
            (s.source_column.is_none(), s.in_key, s.source_column)
        });
        let Some(weave) = self.weave_mut() else {
            return Ok(());
        };
        let Some(position) = weave.ignore.take() else {
            return Ok(());
        };
        if flow || in_key {
            return Err(unsupported(position, UnsupportedCommentKind::FormatIgnore));
        }
        weave.ignored.get_or_insert(position);
        let start = weave.node_start;
        let src_start = if ctx == Context::Sequence {
            dash_before(weave.reader.source(), start, column).unwrap_or(start)
        } else {
            before_properties(weave.reader.source(), start)
        };
        // Such comments are already written above the entry; its source would repeat them.
        let between = weave
            .reader
            .source()
            .get(src_start..start)
            .unwrap_or_default();
        let mut lines = between.lines();
        let commented = lines.next().is_some_and(holds_comment);
        if !commented && lines.any(|line| line.trim_start().starts_with('#')) {
            return Err(unsupported(position, UnsupportedCommentKind::FormatIgnore));
        }
        weave.verbatim = Some(Verbatim {
            depth,
            out_start,
            src_start,
            comment_end: 0,
        });
        Ok(())
    }

    /// Replaces a completed `format-ignore` entry with its source text.
    #[inline]
    pub(super) fn finish_verbatim(&mut self) {
        if self.weave().is_none() {
            return;
        }
        self.finish_verbatim_woven();
    }

    #[inline(never)]
    fn finish_verbatim_woven(&mut self) {
        let line_start = |text: &str| text.rfind(['\n', '\r']).map_or(0, |i| i + 1);
        if self.pending_start.is_some()
            || matches!(
                self.current_context(),
                Context::MappingValue | Context::ExplicitKey | Context::ExplicitValue
            )
        {
            return;
        }
        let depth = self.scopes.len();
        let Some(weave) = self.weave_mut() else {
            return;
        };
        let Some(verbatim) = weave.verbatim.take_if(|v| v.depth == depth) else {
            return;
        };
        let reader = &mut weave.reader;
        let source = reader.source();
        let content = reader.content_end().max(verbatim.comment_end);
        // A keep-chomped block scalar owns the line breaks after it, up to the next line.
        let next_line = line_start(&source[..content]);
        let keeps_breaks =
            next_line > verbatim.src_start && source[next_line..content].trim().is_empty();
        let end = if keeps_breaks {
            next_line
        } else {
            line_end(source, content)
        };
        let before = reader.read();
        reader.gap(end, &mut Vec::new(), &mut Vec::new());
        weave.written += reader.read() - before;

        let from = source[line_start(&source[..verbatim.src_start])..verbatim.src_start]
            .chars()
            .count();
        let out = &self.output[..verbatim.out_start];
        let to = out[line_start(out)..].chars().count();
        let mut text = source.get(verbatim.src_start..end).unwrap_or_default();
        if !keeps_breaks {
            text = text.trim_end_matches(['\r', '\n']);
        }
        // An implicit null has no source text to keep.
        if text.trim().is_empty() {
            return;
        }
        self.output.truncate(verbatim.out_start);
        shift_lines(&mut self.output, text, from, to);
        if keeps_breaks {
            self.last_char_newline = true;
        } else {
            self.newline();
        }
    }

    /// Fails if writing comments or source text into the output changed what it means.
    ///
    /// The source and formatted layouts differ, so a comment or a verbatim entry can absorb or
    /// lose an indicator (`? `, a tag, indentation); comparing the data catches every such case.
    pub(super) fn verify_data(&self) -> EmitResult<()> {
        let Some(weave) = &self.weave else {
            return Ok(());
        };
        let (position, kind) = match weave.ignored {
            Some(position) => (position, UnsupportedCommentKind::FormatIgnore),
            None if weave.written > 0 => (weave.last_position, UnsupportedCommentKind::Unplaced),
            None => return Ok(()),
        };
        if same_data(weave.reader.source(), &self.output) {
            Ok(())
        } else {
            Err(unsupported(position, kind))
        }
    }

    /// Writes the comments that precede the end of a collection and belong inside it.
    #[inline]
    pub(super) fn write_collection_tail(&mut self) -> EmitResult<()> {
        if self.weave().is_none() {
            return Ok(());
        }
        self.write_collection_tail_woven()
    }

    #[inline(never)]
    fn write_collection_tail_woven(&mut self) -> EmitResult<()> {
        let Some(scope) = self.scopes.last().copied() else {
            return Ok(());
        };
        let Some(weave) = self.weave_mut() else {
            return Ok(());
        };
        let min = scope.source_column.unwrap_or(0);
        let outside = weave
            .pending
            .iter()
            .position(
                |item| matches!(item, Trivia::Comment(c) if c.position.column().index() < min),
            )
            .unwrap_or(weave.pending.len());
        let Some(last) = weave.pending[..outside]
            .iter()
            .rposition(|item| matches!(item, Trivia::Comment(_)))
        else {
            return Ok(());
        };
        let claimed = weave.pending.drain(..=last).collect();
        self.write_own_lines(claimed, scope.column.0)
    }

    /// Writes everything still pending at the start of a line.
    #[inline]
    pub(super) fn write_document_comments(&mut self) -> EmitResult<()> {
        if self.weave().is_none() {
            return Ok(());
        }
        self.write_document_comments_woven()
    }

    #[inline(never)]
    fn write_document_comments_woven(&mut self) -> EmitResult<()> {
        let items = self.take_pending();
        if Weave::has_comment(&items) {
            self.write_own_lines(items, 0)
        } else {
            let blanks = items.len();
            if let Some(weave) = self.weave_mut() {
                weave.blanks += blanks;
            }
            Ok(())
        }
    }

    /// Records whether the output stands at the start of a document or collection.
    #[inline]
    pub(super) const fn set_just_opened(&mut self, just_opened: bool) {
        if let Some(weave) = self.weave_mut() {
            weave.just_opened = just_opened;
        }
    }

    /// Records that the output must be formatted again to check where its comments land.
    pub(super) const fn mark_unsettled(&mut self) {
        if let Some(weave) = self.weave_mut() {
            weave.unsettled = true;
        }
    }

    /// Position of the last comment, if the output must be formatted again.
    pub(super) fn recheck_position(&self) -> Option<SourcePosition> {
        self.weave()
            .filter(|weave| weave.unsettled && weave.written > 0)
            .map(|weave| weave.last_position)
    }

    /// Fails unless every comment read has been written.
    pub(super) const fn verify_comments(&self) -> EmitResult<()> {
        match &self.weave {
            Some(weave) if weave.written != weave.reader.read() => Err(unsupported(
                weave.last_position,
                UnsupportedCommentKind::Unplaced,
            )),
            _ => Ok(()),
        }
    }
}

/// Whether `text` holds a `#` that starts a comment.
fn holds_comment(text: &str) -> bool {
    memchr::memchr_iter(b'#', text.as_bytes())
        .any(|i| i > 0 && matches!(text.as_bytes()[i - 1], b' ' | b'\t' | b'\r' | b'\n'))
}

/// Whether both texts parse to the same documents, ignoring presentation.
fn same_data(source: &str, output: &str) -> bool {
    let events = |text| {
        GuardedParser::new(text, MaxScanAhead::MAX).filter_map(|item| match item {
            Ok((Event::Nothing, _)) => None,
            item => Some(item.map(|(event, _)| event)),
        })
    };
    let (mut left, mut right) = (events(source), events(output));
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(Ok(a)), Some(Ok(b))) if same_event(&a, &b) => {}
            _ => return false,
        }
    }
}

fn same_event(a: &Event<'_>, b: &Event<'_>) -> bool {
    match (a, b) {
        (Event::DocumentStart(_), Event::DocumentStart(_)) => true,
        (
            Event::Scalar(a, a_style, a_anchor, a_tag),
            Event::Scalar(b, b_style, b_anchor, b_tag),
        ) => {
            a_anchor == b_anchor
                && same_tag(a_tag.as_deref(), b_tag.as_deref())
                && ((a == b && a_style == b_style)
                    || resolve_scalar_raw(a, CoreStyle::from_saphyr(*a_style), a_tag.as_deref())
                        == resolve_scalar_raw(
                            b,
                            CoreStyle::from_saphyr(*b_style),
                            b_tag.as_deref(),
                        ))
        }
        (Event::SequenceStart(a_anchor, a_tag), Event::SequenceStart(b_anchor, b_tag))
        | (Event::MappingStart(a_anchor, a_tag), Event::MappingStart(b_anchor, b_tag)) => {
            a_anchor == b_anchor && same_tag(a_tag.as_deref(), b_tag.as_deref())
        }
        _ => a == b,
    }
}

/// Whether two tags resolve to the same name, however it is split into prefix and suffix.
fn same_tag(a: Option<&Tag>, b: Option<&Tag>) -> bool {
    let resolved = |tag: Option<&Tag>| tag.map(|t| format!("{}{}", t.handle, t.suffix));
    a == b || resolved(a) == resolved(b)
}

/// Byte offset of the last `-` entry indicator at or before `at`, in `column` if given.
fn dash_before(source: &str, at: usize, column: Option<usize>) -> Option<usize> {
    let bytes = source.as_bytes();
    let head = source.get(..(at + 1).min(source.len()))?;
    head.rmatch_indices('-').map(|(i, _)| i).find(|&i| {
        let indicator = matches!(bytes.get(i + 1), None | Some(b' ' | b'\t' | b'\r' | b'\n'));
        let line_start = source[..i].rfind(['\n', '\r']).map_or(0, |n| n + 1);
        indicator && column.is_none_or(|c| source[line_start..i].chars().count() == c)
    })
}

/// Start of the anchor and tag written before `at` on its line, or `at` if there are none.
fn before_properties(source: &str, mut at: usize) -> usize {
    loop {
        let head = source[..at].trim_end_matches([' ', '\t']);
        let token = head.rfind([' ', '\t', '\r', '\n']).map_or(0, |i| i + 1);
        if !head[token..].starts_with(['&', '!']) {
            return at;
        }
        at = token;
    }
}

/// Appends `text`, moving every line after the first from column `from` to column `to`.
fn shift_lines(out: &mut String, text: &str, from: usize, to: usize) {
    let mut lines = text.split('\n').map(|line| line.trim_end_matches('\r'));
    out.extend(lines.next());
    for line in lines {
        out.push('\n');
        if line.trim().is_empty() {
            continue;
        }
        if to >= from {
            out.extend(std::iter::repeat_n(' ', to - from));
            out.push_str(line);
        } else {
            let indent = line.len() - line.trim_start_matches(' ').len();
            out.push_str(&line[indent.min(from - to)..]);
        }
    }
}
