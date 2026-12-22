use crate::error::{CliError, Doing, Result, WhileDoing as _, names_its_path};
use fast_yaml_core::decode_input_owned;
use fast_yaml_core::fs::{ReadFileError, read_bounded};
use fast_yaml_core::limits::MaxInputBytes;
use fast_yaml_parallel::{FileId, read_file_identified};
use std::io;
use std::path::{Path, PathBuf};

/// Source of input data
#[derive(Debug)]
pub struct InputSource {
    pub content: String,
    pub origin: InputOrigin,
}

/// Origin of input (file or stdin)
#[derive(Debug, Clone)]
pub enum InputOrigin {
    /// A file, with the identity of the file the content was read from when the file system
    /// reports one.
    File {
        path: PathBuf,
        id: Option<FileId>,
    },
    Stdin,
}

impl InputOrigin {
    /// A file origin that carries no identity, for callers that never write back to it.
    #[cfg(any(feature = "linter", test))]
    pub const fn unidentified(path: PathBuf) -> Self {
        Self::File { path, id: None }
    }

    /// The file path when the input is a file.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::File { path, .. } => Some(path),
            Self::Stdin => None,
        }
    }

    /// The identity of the file the content was read from, if known.
    pub const fn file_id(&self) -> Option<FileId> {
        match self {
            Self::File { id, .. } => *id,
            Self::Stdin => None,
        }
    }
}

impl InputSource {
    /// Read input from file or stdin based on arguments, reading at most `max` bytes
    #[expect(
        clippy::option_if_let_else,
        reason = "a match on the file option reads clearer than map_or_else"
    )]
    pub fn from_args(file: Option<PathBuf>, max: MaxInputBytes) -> Result<Self> {
        match file {
            Some(path) => Self::from_file(&path, max),
            None => Self::from_stdin(max),
        }
    }

    /// Read from file; the read never buffers more than `max` bytes plus one
    pub fn from_file(path: &Path, max: MaxInputBytes) -> Result<Self> {
        let (content, id) = read_file_identified(path, max).or_else(|error| {
            if names_its_path(&error) {
                Err(error.into())
            } else {
                Err(error).doing(|| Doing::ReadFile(path.to_path_buf()))
            }
        })?;

        Ok(Self {
            content,
            origin: InputOrigin::File {
                path: path.to_path_buf(),
                id,
            },
        })
    }

    /// Read from stdin; the read never buffers more than `max` bytes plus one
    pub fn from_stdin(max: MaxInputBytes) -> Result<Self> {
        let bytes = read_bounded(io::stdin().lock(), max, 0)
            .map_err(|error| match error {
                // the typed causes keep their raise hint
                ReadFileError::TooLarge(too_large) => CliError::InputTooLarge(too_large),
                ReadFileError::Io(io) => CliError::Io(io),
                other => CliError::ReadInput(other),
            })
            .doing(|| Doing::ReadStdin)?;
        let content = decode_input_owned(bytes).doing(|| Doing::ReadStdin)?;

        Ok(Self {
            content,
            origin: InputOrigin::Stdin,
        })
    }

    /// Get reference to content
    pub fn as_str(&self) -> &str {
        &self.content
    }

    /// Get file path if input is from file
    pub fn file_path(&self) -> Option<&Path> {
        self.origin.path()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn test_from_file() {
        let mut temp_file = NamedTempFile::new().unwrap();
        write!(temp_file, "test: value").unwrap();

        let input = InputSource::from_file(temp_file.path(), MaxInputBytes::DEFAULT).unwrap();
        assert_eq!(input.as_str(), "test: value");
        assert_matches!(input.origin, InputOrigin::File { .. });
        assert_eq!(input.file_path(), Some(temp_file.path()));
    }

    #[test]
    fn test_from_file_not_found() {
        let result =
            InputSource::from_file(Path::new("/nonexistent/file.yaml"), MaxInputBytes::DEFAULT);
        assert!(result.is_err());
    }

    #[test]
    fn test_file_path_stdin() {
        let input = InputSource {
            content: String::from("test"),
            origin: InputOrigin::Stdin,
        };
        assert_eq!(input.file_path(), None);
    }

    #[test]
    fn test_from_file_honors_limit_boundary() {
        let mut temp_file = NamedTempFile::new().unwrap();
        write!(temp_file, "a: 1234").unwrap();

        let exact = MaxInputBytes::new(7).unwrap();
        assert!(InputSource::from_file(temp_file.path(), exact).is_ok());
        let below = MaxInputBytes::new(6).unwrap();
        let err = InputSource::from_file(temp_file.path(), below).unwrap_err();
        assert!(crate::error::RaiseHint::of(&err).is_some(), "{err:?}");
    }

    #[test]
    fn test_from_file_keeps_bom() {
        let mut temp_file = NamedTempFile::new().unwrap();
        write!(temp_file, "\u{FEFF}a: 1").unwrap();

        let input = InputSource::from_file(temp_file.path(), MaxInputBytes::DEFAULT).unwrap();
        assert_eq!(input.as_str(), "\u{FEFF}a: 1");
    }
}
