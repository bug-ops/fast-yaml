//! Comments and blank lines of the source, read from the gaps between parser events.

use saphyr_parser::Marker;

use super::style::CommentPolicy;
use crate::marker::{ByteCursor, line_end};
use crate::position::{OneBased, SourcePosition};

/// Where a comment sat on its source line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Placement {
    /// Alone on its line.
    OwnLine,
    /// After an indicator such as `-` or `---`, or after node properties.
    Trailing,
    /// After the last content read, on the same line.
    Tail,
}

/// A source comment, from `#` to the last non-blank character of its line.
#[derive(Debug, Clone, Copy)]
pub(super) struct Comment<'a> {
    pub(super) text: &'a str,
    /// Byte offset just past the text.
    pub(super) end: usize,
    pub(super) position: SourcePosition,
    pub(super) placement: Placement,
}

/// One item found between two events.
#[derive(Debug, Clone, Copy)]
pub(super) enum Trivia<'a> {
    Blank,
    Comment(Comment<'a>),
}

/// Forward-only reader of the text between the tokens the parser reports.
///
/// The caller declares which spans are content; everything else holds only indicators,
/// properties, directives, comments and blanks, so a `#` after a blank starts a comment.
pub(super) struct TriviaReader<'a> {
    source: &'a str,
    cursor: ByteCursor<'a>,
    policy: CommentPolicy,
    pos: usize,
    line: usize,
    line_start: usize,
    /// Whether the line at `pos` holds anything before `pos`.
    has_text: bool,
    /// Whether content ends on the line at `pos`.
    after_content: bool,
    content_end: usize,
    read: usize,
}

impl<'a> TriviaReader<'a> {
    pub(super) const fn new(source: &'a str, policy: CommentPolicy) -> Self {
        Self {
            source,
            cursor: ByteCursor::new(source),
            policy,
            pos: 0,
            line: 0,
            line_start: 0,
            has_text: false,
            after_content: false,
            content_end: 0,
            read: 0,
        }
    }

    pub(super) const fn source(&self) -> &'a str {
        self.source
    }

    /// Byte offset just past the last content.
    pub(super) const fn content_end(&self) -> usize {
        self.content_end
    }

    /// Number of comments read so far.
    pub(super) const fn read(&self) -> usize {
        self.read
    }

    /// Byte offset of a parser marker.
    pub(super) fn offset(&mut self, marker: Marker) -> usize {
        self.cursor.offset(SourcePosition::from_marker(marker))
    }

    /// Reads up to `to`, appending to `before` what precedes the first node property and to
    /// `after` what follows it.
    pub(super) fn gap(
        &mut self,
        to: usize,
        before: &mut Vec<Trivia<'a>>,
        after: &mut Vec<Trivia<'a>>,
    ) {
        let mut in_properties = false;
        let bytes = self.source.as_bytes();
        let to = to.min(bytes.len());
        while self.pos < to {
            let i = self.pos;
            self.pos += 1;
            let out = if in_properties {
                &mut *after
            } else {
                &mut *before
            };
            match bytes[i] {
                b'\n' => self.end_line(out),
                b'\r' if bytes.get(i + 1) != Some(&b'\n') => self.end_line(out),
                b' ' | b'\t' | b'\r' => {}
                b'#' if i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b'\r') => {
                    self.comment(i, out);
                }
                // Directive lines are written by the directive scanner.
                b'%' if i == self.line_start => {
                    self.pos = line_end(self.source, i);
                    self.has_text = true;
                }
                // An anchor or tag: what follows lies between the properties and the node.
                b'&' | b'!' => {
                    self.has_text = true;
                    in_properties = true;
                }
                // A comment after a flow opener belongs to what follows it, not to the
                // content before.
                b'[' | b'{' => {
                    self.has_text = true;
                    self.after_content = false;
                }
                // Another entry: the properties belonged to an earlier, empty node.
                b'-' | b':' | b'?' | b','
                    if matches!(bytes.get(i + 1), None | Some(b' ' | b'\t' | b'\r' | b'\n')) =>
                {
                    self.has_text = true;
                    before.append(after);
                    in_properties = false;
                }
                _ => self.has_text = true,
            }
        }
    }

    /// Consumes a `:` left on the current line, so that [`Self::next_dash`] can pass it.
    pub(super) fn skip_value_indicator(&mut self) {
        let bytes = self.source.as_bytes();
        let mut i = self.pos;
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        if bytes.get(i) == Some(&b':') {
            self.pos = i + 1;
            self.has_text = true;
        }
    }

    /// Position of the next `-` entry indicator, past blanks, comments and properties.
    pub(super) fn next_dash(&self) -> Option<usize> {
        let bytes = self.source.as_bytes();
        let mut i = self.pos;
        while let Some(&byte) = bytes.get(i) {
            match byte {
                b' ' | b'\t' | b'\r' | b'\n' => i += 1,
                b'#' => i = line_end(self.source, i),
                b'&' | b'!' => {
                    while !is_blank_or_end(bytes, i) {
                        i += 1;
                    }
                }
                b'-' if is_blank_or_end(bytes, i + 1) => return Some(i),
                _ => return None,
            }
        }
        None
    }

    /// Reads the comment on the line of the `- ` of an entry that holds no content.
    pub(super) fn empty_entry(
        &mut self,
        before: &mut Vec<Trivia<'a>>,
        after: &mut Vec<Trivia<'a>>,
    ) {
        let bytes = self.source.as_bytes();
        let Some(mut i) = self.next_dash() else {
            return;
        };
        while let Some(&byte) = bytes.get(i) {
            match byte {
                b' ' | b'\t' => i += 1,
                b'-' if is_blank_or_end(bytes, i + 1) => i += 1,
                b'&' | b'!' => {
                    while !is_blank_or_end(bytes, i) {
                        i += 1;
                    }
                }
                b'#' => return self.gap(line_end(self.source, i), before, after),
                _ => return,
            }
        }
    }

    /// Reads the comments and blank lines above the `?` or `:` of an entry with an empty key.
    ///
    /// Such a key has no text to read up to, so its comments would otherwise go to the value.
    pub(super) fn empty_key(&mut self, before: &mut Vec<Trivia<'a>>, after: &mut Vec<Trivia<'a>>) {
        let bytes = self.source.as_bytes();
        let mut i = self.pos;
        // The last `:` met: an earlier one belongs to the previous entry.
        let mut colon = None;
        while let Some(&byte) = bytes.get(i) {
            match byte {
                b' ' | b'\t' | b'\r' | b'\n' => i += 1,
                b'#' => i = line_end(self.source, i),
                b'?' if is_blank_or_end(bytes, i + 1) => return self.gap(i, before, after),
                b':' if is_blank_or_end(bytes, i + 1) => {
                    colon = Some(i);
                    i += 1;
                }
                b'&' | b'!' => {
                    while !is_blank_or_end(bytes, i) {
                        i += 1;
                    }
                }
                _ => break,
            }
        }
        if let Some(colon) = colon {
            self.gap(colon, before, after);
        }
    }

    /// Reads the comment ending the line of the last content, if nothing else follows it.
    pub(super) fn tail(&mut self, out: &mut Vec<Trivia<'a>>) {
        if !self.after_content {
            return;
        }
        // Only the first non-blank byte: finding the line end for every node is quadratic.
        let bytes = self.source.as_bytes();
        let mut at = self.pos;
        while matches!(bytes.get(at), Some(b' ' | b'\t')) {
            at += 1;
        }
        if bytes.get(at) == Some(&b'#') {
            self.gap(line_end(self.source, at), out, &mut Vec::new());
        }
    }

    /// Declares `start..end` as content: opaque, with no comments inside.
    pub(super) fn content(&mut self, start: usize, end: usize) {
        let bytes = self.source.as_bytes();
        let end = end.min(bytes.len());
        if end < self.pos {
            return;
        }
        let from = start.max(self.pos).min(end);
        for i in memchr::memchr2_iter(b'\n', b'\r', &bytes[from..end]).map(|at| from + at) {
            if bytes[i] == b'\n' || bytes.get(i + 1) != Some(&b'\n') {
                self.line += 1;
                self.line_start = i + 1;
            }
        }
        self.pos = end;
        self.content_end = end;
        // A block scalar may end inside the indentation of the following line.
        self.has_text = bytes[self.line_start.min(end)..end]
            .iter()
            .any(|b| !matches!(b, b' ' | b'\t' | b'\r'));
        self.after_content = self.has_text;
    }

    fn end_line(&mut self, out: &mut Vec<Trivia<'a>>) {
        if !self.has_text {
            out.push(Trivia::Blank);
        }
        self.line += 1;
        self.line_start = self.pos;
        self.has_text = false;
        self.after_content = false;
    }

    fn comment(&mut self, at: usize, out: &mut Vec<Trivia<'a>>) {
        let end = line_end(self.source, at);
        let text = self.source[at..end].trim_end_matches([' ', '\t']);
        let placement = if self.after_content {
            Placement::Tail
        } else if self.has_text {
            Placement::Trailing
        } else {
            Placement::OwnLine
        };
        self.pos = end;
        self.has_text = true;
        if self.policy == CommentPolicy::Keep {
            self.read += 1;
            let column = self.source[self.line_start..at].chars().count();
            out.push(Trivia::Comment(Comment {
                text,
                end: at + text.len(),
                position: SourcePosition::new(
                    OneBased::from_index(self.line),
                    OneBased::from_index(column),
                ),
                placement,
            }));
        }
    }
}

fn is_blank_or_end(bytes: &[u8], i: usize) -> bool {
    matches!(bytes.get(i), None | Some(b' ' | b'\t' | b'\r' | b'\n'))
}

/// Whether `source` holds a line of nothing but blanks.
pub(super) fn has_blank_line(source: &str) -> bool {
    let bytes = source.as_bytes();
    let mut start = 0;
    memchr::memchr2_iter(b'\n', b'\r', bytes).any(|end| {
        // The `\n` of a CRLF pair ends no line of its own.
        let pair = bytes[end] == b'\n' && start == end && end > 0 && bytes[end - 1] == b'\r';
        let blank = !pair && bytes[start..end].iter().all(|b| matches!(b, b' ' | b'\t'));
        start = end + 1;
        blank
    })
}

/// Whether `text` is the `# fy: format-ignore` directive.
pub(super) fn is_format_ignore(text: &str) -> bool {
    text.strip_prefix('#')
        .and_then(|body| body.trim_start().strip_prefix("fy:"))
        .is_some_and(|rest| rest.split_whitespace().next() == Some("format-ignore"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_lines_are_found_with_every_line_break() {
        for source in ["a\n\nb", "a\r\n\r\nb", "a\r\rb", "a\n \t\nb", "\na"] {
            assert!(has_blank_line(source), "{source:?}");
        }
        for source in ["", "a", "a\nb\n", "a\r\nb\r\n", "a\rb"] {
            assert!(!has_blank_line(source), "{source:?}");
        }
    }
}
