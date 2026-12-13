//! Style choices of the formatter: what it keeps and how it writes what it may choose.

/// What formatting does with the comments of its input.
///
/// # Examples
///
/// ```
/// use fast_yaml_core::CommentPolicy;
///
/// assert_eq!(CommentPolicy::default(), CommentPolicy::Keep);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommentPolicy {
    /// Never lose a comment: an input whose comments cannot be written back is refused.
    #[default]
    Keep,
    /// Drop every comment.
    Strip,
}

/// Quoting of scalars that are already quoted; plain scalars are never quoted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuoteStyle {
    /// Keep the quoting of the source.
    #[default]
    Preserve,
    /// Single quotes where the value needs no escape.
    Single,
    /// Double quotes.
    Double,
}

/// How many of the source's blank lines the output keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlankLines {
    /// No blank lines.
    Strip,
    /// Each run of blank lines becomes one.
    #[default]
    Single,
    /// Runs are kept as written.
    Preserve,
}

/// The configurable part of the formatted layout.
///
/// # Examples
///
/// ```
/// use fast_yaml_core::{BlankLines, FormatStyle, QuoteStyle};
///
/// let style = FormatStyle::default();
/// assert_eq!(style.quote, QuoteStyle::Preserve);
/// assert_eq!(style.blank_lines, BlankLines::Single);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FormatStyle {
    /// Quoting of quoted scalars.
    pub quote: QuoteStyle,
    /// Retention of blank lines.
    pub blank_lines: BlankLines,
}
