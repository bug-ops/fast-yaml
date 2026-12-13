//! Conversion of parser line/column positions to source offsets.
//!
//! The parser's own marker index counts characters and drifts after non-ASCII directive names,
//! while line and column stay exact, so offsets are always derived from those two.

use saphyr_parser::Marker;

use crate::position::SourcePosition;

type Chars<'t> = std::iter::Peekable<std::str::Chars<'t>>;

/// Line, column and char index while walking text the way the parser counts them.
struct Walk {
    index: usize,
    line: usize,
    col: usize,
}

impl Walk {
    fn take(&mut self, chars: &mut Chars<'_>) {
        let Some(c) = chars.next() else { return };
        self.index += 1;
        if c == '\n' || (c == '\r' && chars.peek() != Some(&'\n')) {
            self.line += 1;
            self.col = 0;
        } else {
            self.col += 1;
        }
    }

    fn take_while(&mut self, chars: &mut Chars<'_>, keep: impl Fn(char) -> bool) {
        while chars.peek().is_some_and(|&c| keep(c)) {
            self.take(chars);
        }
    }
}

/// Moves `start`, where `text` begins, past the leading `&anchor` and `!tag` tokens, comments and
/// blanks of a node, to the first character of its content.
///
/// saphyr 0.3 reports a node's span from its first property; positions in this crate refer to the
/// content, as they did before.
#[expect(
    clippy::disallowed_methods,
    reason = "advances the parser's own char-based marker"
)]
pub fn skip_properties(text: &str, start: Marker) -> Marker {
    let mut walk = Walk {
        index: start.index(),
        line: start.line(),
        col: start.col(),
    };
    let mut chars = text.chars().peekable();
    let token = |c: char| !matches!(c, ' ' | '\t' | '\r' | '\n' | ',' | '[' | ']' | '{' | '}');
    while let Some(&c) = chars.peek() {
        match c {
            ' ' | '\t' | '\r' | '\n' => walk.take(&mut chars),
            '#' => walk.take_while(&mut chars, |c| !matches!(c, '\n' | '\r')),
            '&' => walk.take_while(&mut chars, token),
            '!' => {
                walk.take(&mut chars);
                if chars.peek() == Some(&'<') {
                    walk.take_while(&mut chars, |c| c != '>');
                    walk.take(&mut chars);
                } else {
                    walk.take_while(&mut chars, token);
                }
            }
            _ => break,
        }
    }
    Marker::new(walk.index, walk.line, walk.col)
}

/// Forward-only converter from line/column to byte offsets in a source text.
///
/// Successive positions of a stream cost one pass over the source; a position before the
/// previous one walks back from it, so any order is correct.
#[derive(Debug)]
pub struct ByteCursor<'a> {
    source: &'a str,
    cursor: LineCursor,
}

impl<'a> ByteCursor<'a> {
    pub const fn new(source: &'a str) -> Self {
        Self {
            source,
            cursor: LineCursor::START,
        }
    }

    /// Returns the byte offset of `position`, clamped to the end of the source.
    pub fn offset(&mut self, position: SourcePosition) -> usize {
        self.cursor.offset(self.source, position)
    }
}

/// The state of a [`ByteCursor`], for owners of their source text.
///
/// Every call must pass the same text.
#[derive(Debug, Clone, Copy)]
pub struct LineCursor {
    line: usize,
    line_start: usize,
    column: usize,
    byte: usize,
}

impl LineCursor {
    pub const START: Self = Self {
        line: 0,
        line_start: 0,
        column: 0,
        byte: 0,
    };

    /// Returns the byte offset of `position` in `source`, clamped to its end.
    pub fn offset(&mut self, source: &str, position: SourcePosition) -> usize {
        let (line, column) = (position.line().index(), position.column().index());
        while line < self.line {
            self.line -= 1;
            self.line_start = previous_line_start(source.as_bytes(), self.line_start);
            (self.column, self.byte) = (0, self.line_start);
        }
        if line == self.line && column < self.column {
            (self.column, self.byte) = (0, self.line_start);
        }
        while self.line < line {
            match self.next_line_start(source) {
                Some(start) => {
                    self.line += 1;
                    (self.line_start, self.column, self.byte) = (start, 0, start);
                }
                None => return source.len(),
            }
        }
        let bytes = source.as_bytes();
        while self.column < column {
            match bytes.get(self.byte) {
                None | Some(b'\n' | b'\r') => break,
                Some(byte) if byte.is_ascii() => self.byte += 1,
                Some(_) => {
                    self.byte += source[self.byte..].chars().next().map_or(1, char::len_utf8);
                }
            }
            self.column += 1;
        }
        self.byte
    }

    fn next_line_start(&self, source: &str) -> Option<usize> {
        let bytes = source.as_bytes();
        let at = self.byte + memchr::memchr2(b'\n', b'\r', &bytes[self.byte..])?;
        let crlf = bytes[at] == b'\r' && bytes.get(at + 1) == Some(&b'\n');
        Some(at + 1 + usize::from(crlf))
    }
}

/// Start of the line before the one starting at `start`, which is not the first.
fn previous_line_start(bytes: &[u8], start: usize) -> usize {
    let mut end = start.saturating_sub(1);
    if end > 0 && bytes[end] == b'\n' && bytes[end - 1] == b'\r' {
        end -= 1;
    }
    memchr::memrchr2(b'\n', b'\r', &bytes[..end]).map_or(0, |i| i + 1)
}

/// Byte offset just past the closing quote of the scalar whose opening quote is at `open`.
pub fn quoted_end(source: &str, open: usize) -> usize {
    let bytes = source.as_bytes();
    let Some(&quote) = bytes.get(open) else {
        return source.len();
    };
    let mut i = open + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if quote == b'"' => i += 1,
            b'\'' if quote == b'\'' && bytes.get(i + 1) == Some(&b'\'') => i += 1,
            b if b == quote => return i + 1,
            _ => {}
        }
        i += 1;
    }
    source.len()
}

/// Byte offset of the line terminator at or after `from`, or the length of `source`.
pub fn line_end(source: &str, from: usize) -> usize {
    let bytes = source.as_bytes();
    let from = from.min(bytes.len());
    memchr::memchr2(b'\n', b'\r', &bytes[from..]).map_or(bytes.len(), |p| from + p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::position::OneBased;

    const fn at(line: usize, column: usize) -> SourcePosition {
        SourcePosition::new(
            OneBased::from_index(line - 1),
            OneBased::from_index(column - 1),
        )
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "reads the char-based marker back"
    )]
    fn skipped(text: &str) -> (usize, usize, usize) {
        let end = skip_properties(text, Marker::new(0, 1, 0));
        (end.index(), end.line(), end.col())
    }

    #[test]
    fn properties_comments_and_blanks_are_skipped_up_to_the_content() {
        assert_eq!(skipped("&a 1"), (3, 1, 3));
        assert_eq!(skipped("!!str &a x"), (9, 1, 9));
        assert_eq!(skipped("&a # c\n  !t\n  [1]"), (14, 3, 2));
        assert_eq!(skipped("!<tag:a,b> v"), (11, 1, 11));
        assert_eq!(skipped("&a\r\n  x"), (6, 2, 2));
        assert_eq!(skipped("&a\r  x"), (5, 2, 2));
        assert_eq!(skipped("&a[1]"), (2, 1, 2));
    }

    #[test]
    fn content_is_never_skipped() {
        assert_eq!(skipped("foo &x"), (0, 1, 0));
        assert_eq!(skipped("'&x'"), (0, 1, 0));
    }

    #[test]
    fn cursor_converts_non_ascii_columns_to_bytes() {
        let mut cursor = ByteCursor::new("é: &x 1\nü: &y 2\n");
        assert_eq!(cursor.offset(at(1, 5)), 5);
        assert_eq!(cursor.offset(at(2, 1)), 9);
        assert_eq!(cursor.offset(at(2, 5)), 14);
    }

    #[test]
    fn cursor_resets_when_moving_backwards() {
        let mut cursor = ByteCursor::new("a\nbb\nccc");
        assert_eq!(cursor.offset(at(3, 3)), 7);
        assert_eq!(cursor.offset(at(2, 2)), 3);
    }

    #[test]
    fn cursor_walks_back_over_every_line_break() {
        let mut cursor = ByteCursor::new("a\r\nb\rc\n\nd");
        assert_eq!(cursor.offset(at(5, 1)), 8);
        for (line, offset) in [(4, 7), (3, 5), (2, 3), (1, 0)] {
            assert_eq!(cursor.offset(at(line, 1)), offset, "line {line}");
        }
    }

    #[test]
    fn cursor_splits_lines_like_the_parser() {
        let mut cursor = ByteCursor::new("a\r\nb\rc\nd");
        assert_eq!(cursor.offset(at(2, 1)), 3);
        assert_eq!(cursor.offset(at(3, 1)), 5);
        assert_eq!(cursor.offset(at(4, 1)), 7);
    }

    #[test]
    fn cursor_clamps_past_the_end() {
        let mut cursor = ByteCursor::new("ab\n");
        assert_eq!(cursor.offset(at(9, 1)), 3);
        assert_eq!(cursor.offset(at(1, 99)), 2);
    }
}
