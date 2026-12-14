//! YAML embedded in Markdown: front matter and fenced code blocks.
//!
//! [`embedded_yaml`] locates the blocks of a Markdown file and [`format_embedded`] rewrites them
//! while keeping every other byte. `pulldown-cmark` only finds the blocks; their text is always
//! cut from the source, so line endings and offsets refer to the file as it is on disk.
//!
//! A block is YAML front matter at the very start of the file (after a byte order mark), or a
//! closed code fence whose first info word is `yaml` or `yml` and whose opening line is indented
//! with spaces only. Fences in blockquotes, unclosed fences and empty blocks are not blocks.

use std::ops::Range;
use std::path::Path;

use pulldown_cmark::{CodeBlockKind, Event, MetadataBlockKind, Options, Parser, Tag, TagEnd};

const BOM: char = '\u{feff}';

/// Whether `.md` and `.markdown` files are read as YAML or as Markdown with YAML blocks.
///
/// # Examples
///
/// ```
/// use fast_yaml_parallel::markdown::MarkdownFiles;
///
/// assert_eq!(MarkdownFiles::default(), MarkdownFiles::AsYaml);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkdownFiles {
    /// Every file is one YAML stream.
    #[default]
    AsYaml,
    /// Markdown files are processed block by block.
    Embedded,
}

impl MarkdownFiles {
    /// Whether the file at `path` is processed block by block.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    /// use fast_yaml_parallel::markdown::MarkdownFiles;
    ///
    /// assert!(MarkdownFiles::Embedded.embeds(Path::new("README.MD")));
    /// assert!(!MarkdownFiles::AsYaml.embeds(Path::new("README.md")));
    /// ```
    #[must_use]
    pub fn embeds(self, path: &Path) -> bool {
        self == Self::Embedded && is_markdown_path(path)
    }
}

/// Whether `path` has the `.md` or `.markdown` extension, in any ASCII case.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use fast_yaml_parallel::markdown::is_markdown_path;
///
/// assert!(is_markdown_path(Path::new("docs/a.Markdown")));
/// assert!(!is_markdown_path(Path::new("a.yaml")));
/// ```
#[must_use]
pub fn is_markdown_path(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
    })
}

/// How a block is written in the Markdown file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    /// YAML front matter between `---` lines at the start of the file.
    FrontMatter,
    /// A fenced code block marked `yaml` or `yml`.
    Fence,
}

/// The terminator of the opening line of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }
}

/// Where one line of a block's text comes from.
#[derive(Debug, Clone, Copy)]
struct BlockLine {
    /// Byte offset of the line in [`EmbeddedYaml::text`].
    text_start: usize,
    /// Byte offset of the line in the file, byte order mark included.
    file_start: usize,
    /// Leading spaces removed from the line.
    stripped: usize,
}

/// A position in a Markdown file, or in the text of one of its blocks.
///
/// # Examples
///
/// ```
/// use fast_yaml_parallel::markdown::{Position, embedded_yaml};
///
/// let blocks = embedded_yaml("# T\n\n```yaml\na: 1\n```\n");
/// let start = blocks[0].file_position(Position { line: 1, column: 1, offset: 0 });
/// assert_eq!(start, Position { line: 4, column: 1, offset: 13 });
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// Line, counted from 1.
    pub line: usize,
    /// Column, counted from 1.
    pub column: usize,
    /// Byte offset, counted from 0.
    pub offset: usize,
}

/// One YAML block of a Markdown file.
#[derive(Debug, Clone)]
pub struct EmbeddedYaml {
    kind: BlockKind,
    text: String,
    first_line: usize,
    /// One entry per line of `text`, then one for the closing line.
    lines: Vec<BlockLine>,
    /// Bytes of the lines between the opening and the closing line, in the BOM-free file.
    content: Range<usize>,
    indent: usize,
    ending: LineEnding,
}

impl EmbeddedYaml {
    /// How the block is written.
    #[must_use]
    pub const fn kind(&self) -> BlockKind {
        self.kind
    }

    /// The YAML of the block, without the indentation of the block.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The file line, counted from 1, of the first line of [`text`](Self::text).
    #[must_use]
    pub const fn first_line(&self) -> usize {
        self.first_line
    }

    /// Maps a position in [`text`](Self::text) to the position in the Markdown file.
    ///
    /// Positions past the last line point at the closing line.
    #[must_use]
    pub fn file_position(&self, at: Position) -> Position {
        let index = at.line.saturating_sub(1);
        let Some(line) = self.lines.get(index).or_else(|| self.lines.last()) else {
            return at;
        };
        Position {
            line: self.first_line.saturating_add(index),
            column: at.column.saturating_add(line.stripped),
            offset: line.file_start + line.stripped + at.offset.saturating_sub(line.text_start),
        }
    }
}

/// Why [`format_embedded`] left a Markdown file alone.
#[derive(Debug, thiserror::Error)]
pub enum MarkdownError<E> {
    /// The formatter rejected a block.
    #[error("in the YAML block at line {line}: {cause}")]
    Block {
        /// File line of the first line of the block.
        line: usize,
        /// The formatter's error. Not an error source: the message already holds it.
        cause: E,
    },
    /// Writing the formatted block back would change the Markdown structure, for example
    /// because a line of a block scalar would close the fence.
    #[error("formatting the YAML block at line {line} would change the Markdown structure")]
    Unstable {
        /// File line of the first line of the block.
        line: usize,
    },
}

/// A line of `text` as byte offsets: start, end without terminator, end with terminator.
#[derive(Debug, Clone, Copy)]
struct Line {
    start: usize,
    end: usize,
    next: usize,
}

/// The lines of `text`, split at `\n`, `\r\n` and `\r` as `CommonMark` and YAML do.
fn lines(text: &str) -> impl Iterator<Item = Line> + '_ {
    let mut start = 0;
    std::iter::from_fn(move || {
        if start >= text.len() {
            return None;
        }
        let end = text[start..]
            .find(['\n', '\r'])
            .map_or(text.len(), |at| start + at);
        let next = end
            + match &text.as_bytes()[end..] {
                [b'\r', b'\n', ..] => 2,
                [] => 0,
                _ => 1,
            };
        let line = Line { start, end, next };
        start = next;
        Some(line)
    })
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind(['\n', '\r']).map_or(0, |found| found + 1)
}

/// Counts the lines before ascending offsets, reading each byte of the text once.
struct LineCounter<'a> {
    text: &'a str,
    at: usize,
    lines: usize,
}

impl<'a> LineCounter<'a> {
    const fn new(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            lines: 0,
        }
    }

    /// Lines that end before `offset`, which is a line start not below the previous one.
    fn before(&mut self, offset: usize) -> usize {
        self.lines += lines(&self.text[self.at..offset]).count();
        self.at = offset;
        self.lines
    }
}

/// A block `pulldown-cmark` reports, before the source is checked.
struct Candidate {
    kind: BlockKind,
    range: Range<usize>,
    /// End of the last content the parser saw, to tell a closing line from a content line.
    text_end: usize,
}

/// The front matter that starts at the first byte of `body`.
///
/// `pulldown-cmark` reads a metadata block after any thematic break and hides the fences in it,
/// so the option is used for this one question only.
fn front_matter(body: &str) -> Option<Candidate> {
    let parser = Parser::new_ext(body, Options::ENABLE_YAML_STYLE_METADATA_BLOCKS);
    match parser.into_offset_iter().next()? {
        (Event::Start(Tag::MetadataBlock(MetadataBlockKind::YamlStyle)), range)
            if range.start == 0 =>
        {
            Some(Candidate {
                kind: BlockKind::FrontMatter,
                range,
                text_end: 0,
            })
        }
        _ => None,
    }
}

fn candidates(body: &str) -> Vec<Candidate> {
    let front = front_matter(body);
    let rest = front.as_ref().map_or(0, |front| front.range.end);
    let mut found: Vec<Candidate> = front.into_iter().collect();
    let mut open: Option<Candidate> = None;
    let parser = Parser::new_ext(&body[rest..], Options::empty());
    for (event, range) in parser.into_offset_iter() {
        let range = rest + range.start..rest + range.end;
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                let yaml = info.split_ascii_whitespace().next().is_some_and(|word| {
                    word.eq_ignore_ascii_case("yaml") || word.eq_ignore_ascii_case("yml")
                });
                open = yaml.then_some(Candidate {
                    kind: BlockKind::Fence,
                    range,
                    text_end: 0,
                });
            }
            Event::Text(_) => {
                if let Some(candidate) = &mut open {
                    candidate.text_end = candidate.text_end.max(range.end);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                found.extend(open.take());
            }
            _ => {}
        }
    }
    found
}

/// Cuts a candidate out of `body`, or `None` when it is not a block.
fn cut(
    body: &str,
    candidate: &Candidate,
    bom: usize,
    counter: &mut LineCounter<'_>,
) -> Option<EmbeddedYaml> {
    let start = candidate.range.start;
    let outer = body.get(candidate.range.clone())?;
    let marker = start + (outer.len() - outer.trim_start_matches(' ').len());
    let open_start = line_start(body, marker);
    let prefix = &body[open_start..marker];
    if !prefix.bytes().all(|byte| byte == b' ') {
        return None;
    }
    let open = lines(&body[open_start..]).next()?;
    let ending = match &body[open_start + open.end..open_start + open.next] {
        "\r\n" => LineEnding::CrLf,
        "\r" => LineEnding::Cr,
        _ => LineEnding::Lf,
    };
    let content_start = open_start + open.next;

    let end = start + outer.trim_end().len();
    let close_start = line_start(body, end);
    if close_start < content_start {
        return None;
    }
    let close = body[close_start..end].trim_start_matches(' ');
    let closed = match candidate.kind {
        BlockKind::FrontMatter => matches!(close, "---" | "..."),
        BlockKind::Fence => {
            let opener = body[marker..].chars().next()?;
            let length = |text: &str| text.len() - text.trim_start_matches(opener).len();
            let run = length(close);
            candidate.text_end <= close_start
                && run >= length(&body[marker..])
                && close[run..].trim_matches([' ', '\t']).is_empty()
        }
    };
    if !closed || content_start == close_start {
        return None;
    }

    let content = content_start..close_start;
    let source = &body[content.clone()];
    let mut text = String::with_capacity(source.len());
    let mut table = Vec::new();
    for line in lines(source) {
        let raw = &source[line.start..line.next];
        let stripped = raw
            .bytes()
            .take(prefix.len())
            .take_while(|byte| *byte == b' ')
            .count();
        table.push(BlockLine {
            text_start: text.len(),
            file_start: bom + content_start + line.start,
            stripped,
        });
        text.push_str(&raw[stripped..]);
    }
    table.push(BlockLine {
        text_start: text.len(),
        file_start: bom + close_start,
        stripped: 0,
    });
    Some(EmbeddedYaml {
        kind: candidate.kind,
        text,
        first_line: counter.before(content_start) + 1,
        lines: table,
        content,
        indent: prefix.len(),
        ending,
    })
}

fn split_bom(markdown: &str) -> (&str, &str) {
    markdown
        .strip_prefix(BOM)
        .map_or(("", markdown), |body| (&markdown[..BOM.len_utf8()], body))
}

fn locate(body: &str, bom: usize) -> Vec<EmbeddedYaml> {
    let mut counter = LineCounter::new(body);
    candidates(body)
        .iter()
        .filter_map(|candidate| cut(body, candidate, bom, &mut counter))
        .collect()
}

/// The YAML blocks of `markdown`, in file order.
///
/// # Examples
///
/// ```
/// use fast_yaml_parallel::markdown::{BlockKind, embedded_yaml};
///
/// let blocks = embedded_yaml("---\ntitle: T\n---\n\n```yml\nkey: 1\n```\n");
/// assert_eq!(blocks.len(), 2);
/// assert_eq!(blocks[0].kind(), BlockKind::FrontMatter);
/// assert_eq!(blocks[1].text(), "key: 1\n");
/// ```
#[must_use]
pub fn embedded_yaml(markdown: &str) -> Vec<EmbeddedYaml> {
    let (bom, body) = split_bom(markdown);
    locate(body, bom.len())
}

/// Re-indents the LF-terminated `formatted` text of a block for its place in the file.
fn indented(formatted: &str, block: &EmbeddedYaml) -> String {
    let pad = " ".repeat(block.indent);
    let mut out = String::with_capacity(formatted.len());
    for line in lines(formatted) {
        let content = &formatted[line.start..line.end];
        if !content.is_empty() {
            out.push_str(&pad);
            out.push_str(content);
        }
        out.push_str(block.ending.as_str());
    }
    out
}

/// The error of a rejected block with the positions of the file.
///
/// A uniformly indented document is the same YAML, so formatting the source lines of the block
/// below empty lines reports file lines and columns. A block with a line indented less than its
/// fence parses differently that way, so its unindented text is used: the lines are those of the
/// file, the columns those of the text.
fn in_file_positions<E>(
    body: &str,
    block: &EmbeddedYaml,
    cause: E,
    format: &mut impl FnMut(&str) -> Result<String, E>,
) -> E {
    let source = &body[block.content.clone()];
    let fully_indented = lines(source).zip(&block.lines).all(|(line, at)| {
        at.stripped == block.indent || source[line.start..line.end].trim().is_empty()
    });
    let mut placed = "\n".repeat(block.first_line.saturating_sub(1));
    placed.push_str(if fully_indented { source } else { &block.text });
    format(&placed).err().unwrap_or(cause)
}

/// The text between the blocks, which formatting must keep.
fn gaps<'a>(body: &'a str, blocks: &[EmbeddedYaml]) -> Vec<&'a str> {
    let mut start = 0;
    let mut out = Vec::with_capacity(blocks.len() + 1);
    for block in blocks {
        out.push(&body[start..block.content.start]);
        start = block.content.end;
    }
    out.push(&body[start..]);
    out
}

/// Applies `format` to every YAML block of `markdown` and keeps every other byte.
///
/// `format` receives the text of a block and returns it formatted, with LF or other line
/// terminators; the result is written with the line ending of the opening line. A block that is
/// already formatted, or that `format` turns into nothing, keeps its bytes. The output is re-read and must hold the same blocks and the
/// same text between them.
///
/// # Errors
///
/// Returns [`MarkdownError::Block`] with the error of `format` for the first block it rejects,
/// with positions in the file: the rejected block is handed to `format` once more, unindented
/// and below as many empty lines as precede it. It returns [`MarkdownError::Unstable`]
/// when the formatted text would not stay inside its block.
///
/// # Examples
///
/// ```
/// use fast_yaml_parallel::markdown::format_embedded;
///
/// let formatted = format_embedded("```yaml\na:   1\n```\n", |_| {
///     Ok::<_, std::convert::Infallible>("a: 1\n".to_string())
/// })?;
/// assert_eq!(formatted, "```yaml\na: 1\n```\n");
/// # Ok::<(), fast_yaml_parallel::markdown::MarkdownError<std::convert::Infallible>>(())
/// ```
pub fn format_embedded<E>(
    markdown: &str,
    mut format: impl FnMut(&str) -> Result<String, E>,
) -> Result<String, MarkdownError<E>> {
    let (bom, body) = split_bom(markdown);
    let blocks = locate(body, bom.len());
    let mut out = String::from(bom);
    let mut copied = 0;
    let mut expected = Vec::with_capacity(blocks.len());
    for block in &blocks {
        let formatted = format(&block.text).map_err(|cause| MarkdownError::Block {
            line: block.first_line,
            cause: in_file_positions(body, block, cause, &mut format),
        })?;
        let original = &body[block.content.clone()];
        let replacement = indented(&formatted, block);
        // An emptied block would no longer be a block.
        let unchanged = replacement.is_empty() || replacement == indented(&block.text, block);
        let written = if unchanged { original } else { &replacement };
        out.push_str(&body[copied..block.content.start]);
        out.push_str(written);
        copied = block.content.end;
        expected.push(written.to_string());
    }
    out.push_str(&body[copied..]);
    verify(body, &blocks, &expected, &out[bom.len()..])?;
    Ok(out)
}

fn verify<E>(
    body: &str,
    blocks: &[EmbeddedYaml],
    expected: &[String],
    output: &str,
) -> Result<(), MarkdownError<E>> {
    let found = locate(output, 0);
    let (before, after) = (gaps(body, blocks), gaps(output, &found));
    let broken = blocks.iter().enumerate().find(|&(index, block)| {
        found.get(index).is_none_or(|new| {
            new.kind != block.kind
                || output[new.content.clone()] != expected[index]
                || after[index] != before[index]
        })
    });
    match broken.map(|(_, block)| block) {
        None if before == after => Ok(()),
        block => Err(MarkdownError::Unstable {
            line: block
                .or_else(|| blocks.last())
                .map_or(1, |block| block.first_line),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(markdown: &str) -> Vec<String> {
        embedded_yaml(markdown)
            .iter()
            .map(|block| block.text().to_owned())
            .collect()
    }

    #[test]
    fn blocks_are_cut_from_the_source() {
        assert_eq!(texts("```yaml\r\na: 1\r\n```\r\n"), ["a: 1\r\n"]);
        assert_eq!(
            texts("- i\n\n  ```yaml\n  a:\n    b: 1\n  ```\n"),
            ["a:\n  b: 1\n"]
        );
        assert_eq!(texts("\u{feff}---\na: 1\n---\n"), ["a: 1\n"]);
    }

    #[test]
    fn other_constructs_are_not_blocks() {
        for markdown in [
            "Intro\n\n---\nNote: prose\n---\n",
            "---\n---\n",
            "> ```yaml\n> a: 1\n> ```\n",
            "```yaml\na: 1\n",
            "```yaml\n```\n",
            "```yaml\na: 1\n    ```\n",
            "- ```yaml\n  a: 1\n\ntext\n",
        ] {
            assert!(texts(markdown).is_empty(), "{markdown:?}");
        }
    }

    #[test]
    fn a_later_thematic_break_hides_no_fences() {
        let slides = "x\n\n---\n## Slide\n\n```yaml\na: 1\n```\n\n---\n";
        assert_eq!(texts(slides), ["a: 1\n"]);
        assert_eq!(
            texts(&format!("---\nt: 1\n---\n{slides}")),
            ["t: 1\n", "a: 1\n"]
        );
    }

    #[test]
    fn a_block_formatted_to_nothing_is_kept() {
        let markdown = "```yaml\n# only a comment\n```\n";
        let kept = format_embedded(markdown, |_| {
            Ok::<_, std::convert::Infallible>(String::new())
        });
        assert_eq!(kept.unwrap(), markdown);
    }

    #[test]
    fn positions_map_to_the_file() {
        let block = &embedded_yaml("- i\n\n  ```yaml\n  a: 1\n  b: 2\n  ```\n")[0];
        let at = block.file_position(Position {
            line: 2,
            column: 1,
            offset: 5,
        });
        assert_eq!(
            at,
            Position {
                line: 5,
                column: 3,
                offset: 24
            }
        );
    }

    #[test]
    fn unchanged_blocks_keep_their_bytes() {
        let markdown = "\u{feff}```yaml\r\na: 1\r\n\r\nb: 2\r\n```\r\n";
        let kept = format_embedded(markdown, |text| {
            Ok::<_, std::convert::Infallible>(text.to_owned())
        });
        assert_eq!(kept.unwrap(), markdown);
    }

    #[test]
    fn an_under_indented_block_reports_the_error_of_its_text() {
        let result = format_embedded("  ```yaml\na: 1\n  b: 2\n  ```\n", |text| {
            if text.ends_with("a: 1\nb: 2\n") {
                Err(text.lines().count())
            } else {
                Ok(text.to_owned())
            }
        });
        assert!(
            matches!(result, Err(MarkdownError::Block { line: 2, cause: 3 })),
            "{result:?}"
        );
    }

    #[test]
    fn output_that_leaves_the_block_is_refused() {
        let result = format_embedded("```yaml\na: 1\n```\n", |_| {
            Ok::<_, std::convert::Infallible>("a: 1\n```\n".to_owned())
        });
        assert!(matches!(result, Err(MarkdownError::Unstable { line: 2 })));
    }
}
