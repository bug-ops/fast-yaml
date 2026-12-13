//! Color settings shared by the error printer and the output configuration.

/// What the command line asks of colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorChoice {
    /// Color when the terminal and environment allow it.
    Auto,
    /// Never color (`--no-color`).
    Never,
}

impl ColorChoice {
    /// The choice made by the `--no-color` flag.
    #[must_use]
    pub const fn from_no_color_flag(no_color: bool) -> Self {
        if no_color { Self::Never } else { Self::Auto }
    }
}

/// Whether a piece of output carries ANSI color codes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    /// No escape sequences.
    #[default]
    Plain,
    /// ANSI colors.
    Ansi,
}

#[cfg(feature = "linter")]
impl From<ColorMode> for fast_yaml_linter::Coloring {
    fn from(mode: ColorMode) -> Self {
        match mode {
            ColorMode::Plain => Self::Plain,
            ColorMode::Ansi => Self::Ansi,
        }
    }
}
