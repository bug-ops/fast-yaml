//! Bounded, escaped rendering of untrusted text for error messages.

use std::fmt::{self, Write};

use fast_yaml_core::fs::is_terminal_unsafe;

/// Longest echoed rule or option name, in characters.
pub const KEY_LIMIT: usize = 64;

/// Longest echoed diagnostic message that may embed user input, in characters.
pub const MESSAGE_LIMIT: usize = 256;

/// Truncates `text` to `limit` characters and escapes control characters.
pub fn echo(text: &str, limit: usize) -> String {
    echo_display(&text, limit)
}

/// [`echo`] of what `value` displays, stopping it at `limit` instead of building the whole text.
pub fn echo_display(value: &dyn fmt::Display, limit: usize) -> String {
    let mut echo = Bounded {
        out: String::new(),
        left: Some(limit),
    };
    // An error is how `Bounded` stops the producer, and what it has written is the result
    let _ = write!(echo, "{value}");
    echo.out
}

struct Bounded {
    out: String,
    /// Characters still taken; `None` once truncated.
    left: Option<usize>,
}

impl Write for Bounded {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for c in text.chars() {
            let Some(left) = self.left else {
                return Err(fmt::Error);
            };
            let Some(left) = left.checked_sub(1) else {
                self.out.push('…');
                self.left = None;
                return Err(fmt::Error);
            };
            self.left = Some(left);
            if c.is_control() {
                self.out.extend(c.escape_debug());
            } else if is_terminal_unsafe(c) {
                self.out.extend(c.escape_unicode());
            } else {
                self.out.push(c);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn escapes_control_characters() {
        assert_eq!(echo("a\u{1b}[2J\u{7}b", 64), "a\\u{1b}[2J\\u{7}b");
        assert_eq!(echo("line\nbreak", 64), "line\\nbreak");
    }

    #[test]
    fn escapes_bidi_overrides() {
        assert_eq!(echo("a\u{202e}b\u{2028}", 64), "a\\u{202e}b\\u{2028}");
    }

    #[test]
    fn truncates_with_ellipsis() {
        let long = "x".repeat(100_000);
        let shown = echo(&long, KEY_LIMIT);
        assert_eq!(shown.chars().count(), KEY_LIMIT + 1);
        assert!(shown.ends_with('…'));
        assert_eq!(echo("short", KEY_LIMIT), "short");
    }

    /// Writes `pieces` one by one, counting them, and stops at the first refusal.
    struct Pieces<'a> {
        pieces: &'a [&'a str],
        written: Cell<usize>,
    }

    impl fmt::Display for Pieces<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            for piece in self.pieces {
                self.written.set(self.written.get() + 1);
                f.write_str(piece)?;
            }
            Ok(())
        }
    }

    #[test]
    fn echo_display_equals_echo_of_the_built_text() {
        let pieces = ["ab", "", "\n\u{1b}", "ю\u{202e}", "tail"];
        for limit in 0..12 {
            let value = Pieces {
                pieces: &pieces,
                written: Cell::new(0),
            };
            assert_eq!(
                echo_display(&value, limit),
                echo(&value.to_string(), limit),
                "{limit}"
            );
        }
    }

    #[test]
    fn echo_display_stops_the_producer_at_the_limit() {
        let pieces = vec!["x"; 1000];
        let value = Pieces {
            pieces: &pieces,
            written: Cell::new(0),
        };
        assert_eq!(echo_display(&value, 3), "xxx…");
        assert_eq!(value.written.get(), 4);
    }

    #[test]
    fn a_producer_that_ignores_the_refusal_adds_nothing() {
        struct Deaf;
        impl fmt::Display for Deaf {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                for _ in 0..3 {
                    let _ = f.write_str("abc");
                }
                Ok(())
            }
        }
        assert_eq!(echo_display(&Deaf, 4), "abca…");
    }

    #[test]
    fn truncates_by_characters_not_bytes() {
        assert_eq!(echo("ююю", 2), "юю…");
    }
}
