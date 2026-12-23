//! Reading JavaScript strings without silent replacement.
//!
//! A JavaScript string may hold a lone surrogate, which has no UTF-8 form, and Node-API would
//! replace it with U+FFFD. Every string whose text the binding uses is read through this module.

use std::borrow::Borrow;
use std::fmt::{self, Display};

use napi::{Status, bindgen_prelude::*};

/// An unpaired UTF-16 surrogate and where it stands in its string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoneSurrogate {
    code: u16,
    /// Index in UTF-16 code units, as JavaScript counts.
    position: usize,
}

impl Display for LoneSurrogate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a lone surrogate U+{:04X} at position {}",
            self.code, self.position
        )
    }
}

impl LoneSurrogate {
    /// The first unpaired surrogate of `units`.
    fn find(units: &[u16]) -> Option<Self> {
        let mut position = 0;
        for unit in char::decode_utf16(units.iter().copied()) {
            match unit {
                Ok(decoded) => position += decoded.len_utf16(),
                Err(error) => {
                    return Some(Self {
                        code: error.unpaired_surrogate(),
                        position,
                    });
                }
            }
        }
        None
    }

    /// The `InvalidArg` error of the argument or option `name` that holds this surrogate.
    pub fn in_argument(self, name: impl Display) -> napi::Error {
        napi::Error::new(Status::InvalidArg, format!("{name} holds {self}"))
    }
}

/// Reads a JavaScript string, or the lone surrogate that keeps it from having a UTF-8 form.
///
/// Meant for text of any size: it is transcoded once unless it holds U+FFFD.
///
/// # Errors
///
/// Returns napi's `StringExpected` error if `value` is not a string.
pub fn read_text(value: Unknown) -> napi::Result<std::result::Result<String, LoneSurrogate>> {
    let text = String::from_unknown(value)?;
    // Only a replacement can hide a lone surrogate, so other strings are read once.
    if text.contains(char::REPLACEMENT_CHARACTER)
        && let Some(lone) = LoneSurrogate::find(&Utf16String::from_unknown(value)?)
    {
        return Ok(Err(lone));
    }
    Ok(Ok(text))
}

/// Reads the string argument `name`, like [`read_text`].
///
/// # Errors
///
/// Fails if `value` is not a string, or with `InvalidArg` if it holds a lone surrogate.
pub fn read_argument(value: Unknown, name: &str) -> napi::Result<String> {
    read_text(value)?.map_err(|lone| lone.in_argument(name))
}

/// The text of a short string napi already copied as UTF-16, such as a path or an option.
///
/// # Errors
///
/// Returns an `InvalidArg` error naming `name` if `text` holds a lone surrogate.
pub fn decode_argument(text: impl Borrow<Utf16String>, name: impl Display) -> napi::Result<String> {
    let units: &Utf16String = text.borrow();
    LoneSurrogate::find(units).map_or_else(
        // Lossless: there is nothing to replace.
        || Ok(String::from_utf16_lossy(units)),
        |lone| Err(lone.in_argument(name)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lone_surrogate_is_found_by_utf16_position() {
        let find = |units: &[u16]| LoneSurrogate::find(units).map(|l| (l.code, l.position));
        assert_eq!(find(&[0xD800]), Some((0xD800, 0)));
        assert_eq!(find(&[0x61, 0xDC00]), Some((0xDC00, 1)));
        assert_eq!(find(&[0xD83D, 0xDE00, 0xDBFF, 0x61]), Some((0xDBFF, 2)));
        assert_eq!(find(&[0xD83D, 0xDE00, 0xFFFD]), None);
    }
}
