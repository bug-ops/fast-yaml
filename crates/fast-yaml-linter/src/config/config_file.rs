//! Config file loading, discovery, and merging into `LintConfig`.

use std::cell::RefCell;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use fast_yaml_core::fs::{DisplayPath, ReadFileError};
use fast_yaml_core::limits::{
    Bounded, Bounds, LimitRangeError, MaxInputBytes, MaxScanAhead, ParseLimits,
};
use fast_yaml_core::{DecodeError, FormatStyle, ParseError, Parser};
use serde_norway::Value;

use crate::config::format_section;
use crate::config::ignore_source::{
    IgnoreFileCause, TextReadError, ignore_file_names, ignore_file_patterns, ignore_lines,
    read_config_text, string_items,
};
use crate::config::path_patterns::PatternState;
use crate::config::rules::{ApplyMode, value_kind};
use crate::config::{
    BudgetKind, IgnoreBase, IgnorePatterns, IndentSize, InvalidPathPattern, LocaleName,
    MaxDiagnostics, Preset, RuleConfigError, RuleName, RulesConfig, YamlFiles,
};
use crate::echo::{KEY_LIMIT, MESSAGE_LIMIT, echo};
use crate::linter::LintConfig;

/// Depth limit for config file discovery walk-up.
const MAX_DISCOVERY_DEPTH: usize = 20;

/// Longest chain of config files linked by `extends`, the extending file included.
pub const MAX_EXTENDS_DEPTH: usize = 8;

/// Largest config file, `extends` target or `ignore-from-file` file, in bytes.
pub const MAX_CONFIG_FILE_BYTES: usize = 1 << 20;

/// Top-level structure of a `.fast-yaml.yaml` config file.
///
/// With `extends` set to a preset name (`default`, `relaxed`, `kubernetes`, `github-actions`,
/// `compose` or `gitlab-ci`, see [`Preset`]) the rules start from that preset, even when a file
/// of that name exists; without `extends` they start from the fast-yaml defaults. Any other
/// `extends` value is the path of another config file, resolved against the directory of the
/// file that names it (yamllint resolves it against the working directory). The extended file is
/// loaded first, recursively (at most [`MAX_EXTENDS_DEPTH`] files deep, cycles are rejected), and
/// the rules of the extending file are applied over it like over a preset. `max-input-bytes`,
/// `max-scan-ahead`, `max-diagnostics` and `ignore` are inherited when the extending file does not
/// set them; `yaml-files` is not inherited, as in yamllint.
///
/// `ignore` and `yaml-files` select the files `fy lint` visits and follow yamllint's semantics.
/// `ignore-from-file` names one file or a list of files (relative to the config file's
/// directory) whose lines are ignore patterns; it replaces `ignore`, and the two cannot be used
/// together. The patterns are read when the config is loaded, so they end up in
/// [`FileSelection::ignore`], anchored at the config file's directory.
///
/// Each rule entry also accepts `ignore` (gitignore patterns, as a string with one pattern per
/// line or a list) or `ignore-from-file` (file names), but not both: the rule is skipped for the
/// files they match, anchored at the directory of the file that declares them and inherited
/// through `extends` like the other options. Rules are keyed by their fast-yaml code or by the
/// name yamllint uses (`key-duplicates`, `trailing-spaces`, `anchors`). `rule: enable` keeps the
/// options, severity and ignore of an enabled entry inherited from a config file or preset, and
/// resets any other (a disabled or fast-yaml default one) to yamllint's defaults at `error`.
///
/// `locale` is accepted for yamllint compatibility. `key-ordering` compares code points, as the
/// `C`, `POSIX` and `C.UTF-8` locales do, so any other locale is rejected by [`ConfigFile::load`]
/// while `key-ordering` is enabled and is otherwise inert. It is not inherited through `extends`.
///
/// The `max-input-bytes` key is specific to fast-yaml: an integer number of bytes (no size
/// suffixes) that caps the input the linter accepts. The `max-scan-ahead` key is likewise an
/// integer, in characters, that sets [`MaxScanAhead`]. The `max-diagnostics` key is a positive
/// integer that caps the diagnostics `fy lint` prints per file ([`MaxDiagnostics`]). Omit all
/// three from files shared with yamllint. A discovered file may only lower the two memory limits
/// (see [`ConfigFile::restrict_to_default_limits`]).
///
/// # Examples
///
/// ```no_run
/// use std::path::Path;
/// use fast_yaml_linter::ConfigFile;
///
/// let config = ConfigFile::load(Path::new(".fast-yaml.yaml")).unwrap();
/// let (lint_config, files) = config.into_parts();
/// ```
#[derive(Debug, Clone, Default)]
pub struct ConfigFile {
    /// Typed settings of the built-in rules.
    pub rules: RulesConfig,
    /// Input size limit from `max-input-bytes`, or `None` when the file does not set it.
    pub max_input_bytes: Option<MaxInputBytes>,
    /// Scan-ahead limit from `max-scan-ahead`, or `None` when the file does not set it.
    pub max_scan_ahead: Option<MaxScanAhead>,
    /// Per-file diagnostic cap from `max-diagnostics`, or `None` when the file does not set it.
    ///
    /// A CLI setting that [`ConfigFile::into_parts`] does not carry into the [`LintConfig`]; the
    /// caller reads it before splitting the file.
    pub max_diagnostics: Option<MaxDiagnostics>,
    /// The `ignore` and `yaml-files` settings.
    pub selection: FileSelection,
    /// The file's own `locale`, or `None` when it has none; never inherited through `extends`.
    pub locale: Option<LocaleName>,
    /// Formatter style from the `format` section, inherited through `extends` key by key, or
    /// `None` when no file of the chain has one.
    ///
    /// A CLI setting that [`ConfigFile::into_parts`] does not carry into the [`LintConfig`].
    pub format: Option<FormatStyle>,
    /// JSON Schema file from `rules.schema.path`, resolved against the directory of the file
    /// that sets it and inherited through `extends`.
    ///
    /// The caller loads it, as [`ConfigFile::into_parts`] reads no file.
    #[cfg(feature = "schema")]
    pub schema: Option<crate::SchemaFile>,
}

/// The `ignore` and `yaml-files` settings of a config file.
#[derive(Debug, Clone, Default)]
pub struct FileSelection {
    /// Files excluded from linting (`ignore`), anchored at the config file's directory.
    pub ignore: Option<IgnorePatterns>,
    /// File-name patterns that select the files of a directory walk (`yaml-files`).
    pub yaml_files: Option<YamlFiles>,
}

/// Top-level keys of a config file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TopLevelKey {
    /// `rules`
    Rules,
    /// `extends`
    Extends,
    /// `ignore`
    Ignore,
    /// `ignore-from-file`
    IgnoreFromFile,
    /// `yaml-files`
    YamlFiles,
    /// `max-input-bytes`
    MaxInputBytes,
    /// `max-scan-ahead`
    MaxScanAhead,
    /// `max-diagnostics`
    MaxDiagnostics,
    /// `locale`
    Locale,
    /// `format`
    Format,
}

impl TopLevelKey {
    /// Returns the key as written in the config file.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rules => "rules",
            Self::Extends => "extends",
            Self::Ignore => "ignore",
            Self::IgnoreFromFile => "ignore-from-file",
            Self::YamlFiles => "yaml-files",
            Self::MaxInputBytes => "max-input-bytes",
            Self::MaxScanAhead => "max-scan-ahead",
            Self::MaxDiagnostics => "max-diagnostics",
            Self::Locale => "locale",
            Self::Format => "format",
        }
    }

    fn parse(key: &str) -> Option<Self> {
        [
            Self::Rules,
            Self::Extends,
            Self::Ignore,
            Self::IgnoreFromFile,
            Self::YamlFiles,
            Self::MaxInputBytes,
            Self::MaxScanAhead,
            Self::MaxDiagnostics,
            Self::Locale,
            Self::Format,
        ]
        .into_iter()
        .find(|candidate| candidate.as_str() == key)
    }
}

impl std::fmt::Display for TopLevelKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Errors from config file loading.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigFileError {
    /// I/O error reading config file.
    #[error("failed to read config file '{}'", DisplayPath::new(.path))]
    Io {
        /// Path that failed.
        path: PathBuf,
        /// Underlying I/O error.
        source: std::io::Error,
    },

    /// The config file is not UTF-8 text (unsupported encoding or invalid bytes).
    #[error("failed to decode config file '{}'", DisplayPath::new(.path))]
    Decode {
        /// Path that failed.
        path: PathBuf,
        /// Why the bytes could not be decoded.
        source: DecodeError,
    },

    /// The config text parsed under the core parser but failed in `serde_norway`, for example
    /// on duplicate keys, several documents or a malformed scalar.
    #[error("failed to parse config file '{}'", DisplayPath::new(.path))]
    Parse {
        /// Path that failed.
        path: PathBuf,
        /// Underlying parse error.
        source: serde_norway::Error,
    },

    /// The core parser rejected the config file: a syntax error, or nesting depth or alias
    /// expansion beyond the default parser limits.
    #[error("failed to parse config file '{}'", DisplayPath::new(.path))]
    Rejected {
        /// Path that failed.
        path: PathBuf,
        /// Why the parser rejected the file.
        source: ParseError,
    },

    /// The `rules:` section is invalid.
    #[error("invalid rules in config file '{}'", DisplayPath::new(.path))]
    InvalidRules {
        /// Path that failed.
        path: PathBuf,
        /// What is wrong with the rules.
        source: RuleConfigError,
    },

    /// The file is not a mapping.
    #[error("config file '{}': expected a mapping with a 'rules' key", DisplayPath::new(.path))]
    NotAMapping {
        /// Path that failed.
        path: PathBuf,
    },

    /// `locale` names a locale that `key-ordering` cannot honor while the rule is enabled.
    #[error(
        "config file '{}': locale '{}' is not supported while 'key-ordering' is enabled; keys are ordered by code point, as in the 'C', 'POSIX' and 'C.UTF-8' locales",
        DisplayPath::new(.path),
        echo(.locale, KEY_LIMIT)
    )]
    UnsupportedLocale {
        /// Path that failed.
        path: PathBuf,
        /// The locale as written.
        locale: String,
    },

    /// A limit key is not a positive integer (negative, fractional, suffixed or not a number).
    #[error(
        "config file '{}': '{key}' must be a positive integer without a size suffix, got {found}",
        DisplayPath::new(.path)
    )]
    LimitNotPositive {
        /// Path that failed.
        path: PathBuf,
        /// The limit key.
        key: TopLevelKey,
        /// The rejected value as written.
        found: String,
    },

    /// A limit key is outside the accepted range.
    #[error("config file '{}': invalid '{key}'", DisplayPath::new(.path))]
    LimitOutOfRange {
        /// Path that failed.
        path: PathBuf,
        /// The limit key.
        key: TopLevelKey,
        /// The accepted range.
        source: LimitRangeError,
    },

    /// A top-level key is not recognized.
    #[error(
        "config file '{}': unknown top-level key '{}', expected 'rules', 'extends', 'ignore', 'ignore-from-file', 'yaml-files', 'locale', 'format', 'max-input-bytes', 'max-scan-ahead' or 'max-diagnostics'",
        DisplayPath::new(.path),
        echo(.key, KEY_LIMIT)
    )]
    UnknownKey {
        /// Path that failed.
        path: PathBuf,
        /// The unknown key.
        key: String,
    },

    /// A config, `extends` or `ignore-from-file` path is not a regular file (a directory, a pipe
    /// or a device), so it is not opened.
    #[error("'{}' is not a regular file", DisplayPath::new(.path))]
    NotRegularFile {
        /// The rejected path.
        path: PathBuf,
    },

    /// A config, `extends` or `ignore-from-file` file is larger than [`MAX_CONFIG_FILE_BYTES`].
    #[error("'{}' is larger than {MAX_CONFIG_FILE_BYTES} bytes", DisplayPath::new(.path))]
    TooLarge {
        /// The oversized file.
        path: PathBuf,
    },

    /// The `ignore`, `ignore-from-file` and `yaml-files` patterns of a config, with those of the
    /// files it extends, are over the budget; no pattern text is echoed.
    #[error("config file '{}': the patterns exceed the budget of {kind}", DisplayPath::new(.path))]
    PatternBudget {
        /// The config file whose load ran out of budget.
        path: PathBuf,
        /// What ran out.
        kind: BudgetKind,
    },

    /// A file named by `extends` is not a valid config file; its content is not echoed.
    #[error("'{}' is not a valid config file (its content is not shown)", DisplayPath::new(.path))]
    Malformed {
        /// The extended file.
        path: PathBuf,
    },

    /// The file named by `extends` could not be loaded.
    #[error("config file '{}': failed to load the file named by 'extends'", DisplayPath::new(.path))]
    Extended {
        /// The extending config file.
        path: PathBuf,
        /// Why the extended file failed.
        source: Box<Self>,
    },

    /// A config file is its own ancestor through `extends`.
    #[error("config file '{}': 'extends' leads back to this file", DisplayPath::new(.path))]
    ExtendsCycle {
        /// The file met twice.
        path: PathBuf,
    },

    /// The `extends` chain is longer than [`MAX_EXTENDS_DEPTH`] files.
    #[error("config file '{}': 'extends' is nested more than {MAX_EXTENDS_DEPTH} files deep", DisplayPath::new(.path))]
    ExtendsTooDeep {
        /// The first file beyond the limit.
        path: PathBuf,
    },

    /// The value of `extends`, `ignore`, `ignore-from-file`, `yaml-files` or `locale` is invalid.
    #[error(
        "config file '{}': invalid '{key}': {}",
        DisplayPath::new(.path),
        echo(.message, MESSAGE_LIMIT)
    )]
    InvalidKey {
        /// Path that failed.
        path: PathBuf,
        /// The key with the invalid value.
        key: TopLevelKey,
        /// What is wrong with the value.
        message: String,
    },
}

/// Values of the top-level keys, collected before any of them is applied.
#[derive(Default)]
struct TopLevel {
    rules: Value,
    extends: Option<Extends>,
    ignore: Option<Vec<String>>,
    ignore_from_file: Option<Vec<String>>,
    yaml_files: Option<Vec<String>>,
    max_input_bytes: Option<MaxInputBytes>,
    max_scan_ahead: Option<MaxScanAhead>,
    max_diagnostics: Option<MaxDiagnostics>,
    locale: Option<LocaleName>,
    format: Option<Value>,
    #[cfg(feature = "schema")]
    schema: Option<crate::SchemaFile>,
}

/// What `extends` names.
enum Extends {
    Preset(Preset),
    /// A config file, as written.
    File(PathBuf),
}

fn extends_of(value: &Value) -> Result<Extends, String> {
    match value {
        Value::String(name) if name.is_empty() => Err("the path is empty".to_owned()),
        Value::String(name) => Ok(name
            .parse::<Preset>()
            .map_or_else(|_| Extends::File(PathBuf::from(name)), Extends::Preset)),
        _ => Err("expected 'default', 'relaxed' or the path of a config file".to_owned()),
    }
}

/// Directory of the config file, where relative paths in it start.
fn config_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// Removes `rules.schema`, which is not a built-in rule, and returns its schema file.
#[cfg(feature = "schema")]
fn take_schema(
    path: &Path,
    rules: &mut Value,
) -> Result<Option<crate::SchemaFile>, ConfigFileError> {
    let Value::Mapping(rules) = rules else {
        return Ok(None);
    };
    let Some(entry) = rules.shift_remove("schema") else {
        return Ok(None);
    };
    match &entry {
        Value::Mapping(options) if options.len() == 1 => {
            options.get("path").and_then(Value::as_str)
        }
        _ => None,
    }
    .filter(|file| !file.is_empty())
    .map(|file| Some(crate::SchemaFile::new(config_dir(path).join(file))))
    .ok_or_else(|| ConfigFileError::InvalidKey {
        path: path.to_owned(),
        key: TopLevelKey::Rules,
        message: "'schema' takes exactly one option, 'path'".to_owned(),
    })
}

/// Reads a config file, mapping each way it can fail to the matching [`ConfigFileError`].
fn read_text(path: &Path) -> Result<String, ConfigFileError> {
    read_config_text(path).map_err(|error| ConfigFileError::from_read(path, error))
}

/// Patterns of the `ignore-from-file` files, named relative to the config file's directory.
fn ignore_files(
    path: &Path,
    root: &Path,
    names: &[String],
    state: &mut PatternState,
) -> Result<IgnorePatterns, ConfigFileError> {
    ignore_file_patterns(config_dir(path), root, names, state)
        .map(|shared| shared.patterns)
        .map_err(|error| match error.cause {
            IgnoreFileCause::Text(cause) => ConfigFileError::from_read(&error.path, cause),
            IgnoreFileCause::OverBudget(kind) => ConfigFileError::PatternBudget {
                path: path.to_owned(),
                kind,
            },
            _ => ConfigFileError::InvalidKey {
                path: path.to_owned(),
                key: TopLevelKey::IgnoreFromFile,
                message: error.to_string(),
            },
        })
}

/// What one load of a config and its `extends` chain carries along.
struct LoadState {
    /// Canonical paths of the files being extended from
    chain: Vec<PathBuf>,
    patterns: RefCell<PatternState>,
}

/// Canonical directory of the config file, the anchor of `ignore` patterns.
fn config_root(path: &Path) -> Result<PathBuf, ConfigFileError> {
    config_dir(path)
        .canonicalize()
        .map_err(|source| ConfigFileError::Io {
            path: path.to_owned(),
            source,
        })
}

impl ConfigFileError {
    fn from_read(path: &Path, error: TextReadError) -> Self {
        let path = path.to_owned();
        match error {
            TextReadError::Decode(source) => Self::Decode { path, source },
            TextReadError::Read(ReadFileError::NotRegular(_)) => Self::NotRegularFile { path },
            TextReadError::Read(ReadFileError::TooLarge(_)) => Self::TooLarge { path },
            TextReadError::Read(ReadFileError::Io(source)) => Self::Io { path, source },
            TextReadError::Read(other) => Self::Io {
                path,
                source: std::io::Error::other(other),
            },
        }
    }

    /// Replaces errors that may quote the file's text by [`ConfigFileError::Malformed`], for a
    /// file that the user's config merely points at. Every variant is classified, so a new one
    /// does not compile until it is.
    fn without_content(self) -> Self {
        match self {
            Self::Decode { path, .. }
            | Self::Parse { path, .. }
            | Self::Rejected { path, .. }
            | Self::InvalidRules { path, .. }
            | Self::UnsupportedLocale { path, .. }
            | Self::LimitNotPositive { path, .. }
            | Self::LimitOutOfRange { path, .. }
            | Self::UnknownKey { path, .. }
            | Self::InvalidKey { path, .. } => Self::Malformed { path },
            Self::Io { .. }
            | Self::NotAMapping { .. }
            | Self::NotRegularFile { .. }
            | Self::TooLarge { .. }
            | Self::PatternBudget { .. }
            | Self::Malformed { .. }
            | Self::Extended { .. }
            | Self::ExtendsCycle { .. }
            | Self::ExtendsTooDeep { .. } => self,
        }
    }
}

impl ConfigFile {
    /// Load and parse a config file from disk.
    ///
    /// # Errors
    ///
    /// Returns `ConfigFileError` on I/O failure, when the core parser rejects the file (syntax error or
    /// the default [`fast_yaml_core::limits::ParseLimits`] exceeded), or when `rules:` contains an
    /// unknown rule, an unknown or mistyped option, or an invalid severity.
    ///
    /// The file must be valid YAML 1.2, like every input of `fy`: a tab as the indentation of a
    /// flow collection's continuation line is rejected, and the error names its line and column.
    /// Indent with spaces.
    pub fn load(path: &Path) -> Result<Self, ConfigFileError> {
        let mut state = LoadState {
            chain: Vec::new(),
            patterns: RefCell::new(PatternState::new()),
        };
        let config = Self::load_chain(path, &mut state)?;
        match &config.locale {
            Some(LocaleName::Other(locale)) if config.rules.key_ordering.enabled => {
                Err(ConfigFileError::UnsupportedLocale {
                    path: path.to_owned(),
                    locale: locale.clone(),
                })
            }
            _ => Ok(config),
        }
    }

    /// Loads `path`, with `state.chain` holding the canonical paths of the files it is extending from.
    fn load_chain(path: &Path, state: &mut LoadState) -> Result<Self, ConfigFileError> {
        let canonical = path.canonicalize().map_err(|source| ConfigFileError::Io {
            path: path.to_owned(),
            source,
        })?;
        if state.chain.contains(&canonical) {
            return Err(ConfigFileError::ExtendsCycle {
                path: path.to_owned(),
            });
        }
        if state.chain.len() >= MAX_EXTENDS_DEPTH {
            return Err(ConfigFileError::ExtendsTooDeep {
                path: path.to_owned(),
            });
        }
        state.chain.push(canonical);
        let loaded = Self::load_file(path, state);
        state.chain.pop();
        loaded
    }

    fn read_entries(path: &Path) -> Result<serde_norway::Mapping, ConfigFileError> {
        let content = read_text(path)?;
        // serde_norway has no depth or alias limits, so the core parser vets the text first.
        if let Err(source) = Parser::parse_all(&content) {
            return Err(ConfigFileError::Rejected {
                path: path.to_owned(),
                source,
            });
        }
        let parse_error = |source| ConfigFileError::Parse {
            path: path.to_owned(),
            source,
        };
        match serde_norway::from_str(&content).map_err(parse_error)? {
            Value::Null => Ok(serde_norway::Mapping::new()),
            Value::Mapping(entries) => Ok(entries),
            _ => Err(ConfigFileError::NotAMapping {
                path: path.to_owned(),
            }),
        }
    }

    fn load_file(path: &Path, state: &mut LoadState) -> Result<Self, ConfigFileError> {
        let entries = Self::read_entries(path)?;
        let top = Self::collect_keys(path, entries)?;
        let invalid_rules = |source| ConfigFileError::InvalidRules {
            path: path.to_owned(),
            source,
        };
        let root = config_root(path)?;
        let ignore_base = IgnoreBase::Dir(config_dir(path));
        let (rules, base) = match top.extends {
            Some(Extends::Preset(preset)) => {
                let mut rules = preset.rules();
                rules
                    .apply_over_preset(top.rules, ignore_base, &state.patterns)
                    .map_err(invalid_rules)?;
                (rules, None)
            }
            Some(Extends::File(name)) => {
                let base =
                    Self::load_chain(&config_dir(path).join(name), state).map_err(|source| {
                        ConfigFileError::Extended {
                            path: path.to_owned(),
                            source: Box::new(source.without_content()),
                        }
                    })?;
                let mut rules = base.rules.clone();
                rules
                    .apply_over_preset(top.rules, ignore_base, &state.patterns)
                    .map_err(invalid_rules)?;
                (rules, Some(base))
            }
            None => {
                let mut rules = RulesConfig::default();
                rules
                    .apply_entries(top.rules, ApplyMode::Patch, ignore_base, &state.patterns)
                    .map_err(invalid_rules)?;
                (rules, None)
            }
        };
        let invalid_key = |key, error: InvalidPathPattern| match error {
            InvalidPathPattern::OverBudget { kind } => ConfigFileError::PatternBudget {
                path: path.to_owned(),
                kind,
            },
            error => ConfigFileError::InvalidKey {
                path: path.to_owned(),
                key,
                message: error.to_string(),
            },
        };
        let patterns = state.patterns.get_mut();
        let ignore = match (top.ignore, top.ignore_from_file) {
            (Some(_), Some(_)) => {
                return Err(ConfigFileError::InvalidKey {
                    path: path.to_owned(),
                    key: TopLevelKey::IgnoreFromFile,
                    message: "cannot be used together with 'ignore'".to_owned(),
                });
            }
            (Some(lines), None) => Some(
                patterns
                    .compile_inline(&root, &lines)
                    .map(|shared| shared.patterns)
                    .map_err(|error| invalid_key(TopLevelKey::Ignore, error))?,
            ),
            (None, Some(names)) => Some(ignore_files(path, &root, &names, patterns)?),
            (None, None) => None,
        };
        let yaml_files = top
            .yaml_files
            .map(|lines| {
                YamlFiles::with_budget(&lines, patterns.budget_mut())
                    .map_err(|error| invalid_key(TopLevelKey::YamlFiles, error))
            })
            .transpose()?;
        let inherited = base.unwrap_or_default();
        let format = match top.format {
            Some(section) => Some(format_section::apply(path, &section, inherited.format)?),
            None => inherited.format,
        };
        Ok(Self {
            format,
            rules,
            max_input_bytes: top.max_input_bytes.or(inherited.max_input_bytes),
            max_scan_ahead: top.max_scan_ahead.or(inherited.max_scan_ahead),
            max_diagnostics: top.max_diagnostics.or(inherited.max_diagnostics),
            selection: FileSelection {
                ignore: ignore.or(inherited.selection.ignore),
                yaml_files,
            },
            locale: top.locale,
            #[cfg(feature = "schema")]
            schema: top.schema.or(inherited.schema),
        })
    }

    fn collect_keys(
        path: &Path,
        entries: serde_norway::Mapping,
    ) -> Result<TopLevel, ConfigFileError> {
        let mut top = TopLevel::default();
        for (key, value) in entries {
            let key = match key {
                Value::String(key) => key,
                other => format!("{other:?}"),
            };
            let Some(known) = TopLevelKey::parse(&key) else {
                return Err(ConfigFileError::UnknownKey {
                    path: path.to_owned(),
                    key,
                });
            };
            let invalid = |message| ConfigFileError::InvalidKey {
                path: path.to_owned(),
                key: known,
                message,
            };
            match known {
                TopLevelKey::Rules => {
                    top.rules = value;
                    #[cfg(feature = "schema")]
                    {
                        top.schema = take_schema(path, &mut top.rules)?;
                    }
                }
                TopLevelKey::Extends => top.extends = Some(extends_of(&value).map_err(invalid)?),
                TopLevelKey::Ignore => {
                    top.ignore = Some(ignore_lines(value).map_err(|e| invalid(e.to_string()))?);
                }
                TopLevelKey::IgnoreFromFile => {
                    top.ignore_from_file =
                        Some(ignore_file_names(value).map_err(|e| invalid(e.to_string()))?);
                }
                TopLevelKey::YamlFiles => {
                    top.yaml_files = Some(
                        string_items(value, "file name patterns")
                            .map_err(|e| invalid(e.to_string()))?,
                    );
                }
                TopLevelKey::MaxInputBytes => {
                    top.max_input_bytes = Some(parse_limit(path, known, &value)?);
                }
                TopLevelKey::MaxScanAhead => {
                    top.max_scan_ahead = Some(parse_limit(path, known, &value)?);
                }
                TopLevelKey::MaxDiagnostics => {
                    top.max_diagnostics = Some(parse_max_diagnostics(path, known, &value)?);
                }
                TopLevelKey::Locale => {
                    let Value::String(name) = &value else {
                        return Err(invalid("expected a string".to_owned()));
                    };
                    top.locale = Some(LocaleName::from(name.as_str()));
                }
                TopLevelKey::Format => top.format = Some(value),
            }
        }
        Ok(top)
    }

    /// Walk up the directory tree from `start_dir` looking for `.fast-yaml.yaml`
    /// or `.fast-yaml.yml`. Returns the first found path, or `None` if not found.
    ///
    /// Uses iterative `parent()` instead of `canonicalize()` to avoid following
    /// symlinks across filesystems. Depth is capped at `MAX_DISCOVERY_DEPTH`.
    pub fn discover(start_dir: &Path) -> Option<PathBuf> {
        let mut dir = start_dir.to_owned();
        for _ in 0..MAX_DISCOVERY_DEPTH {
            for name in [".fast-yaml.yaml", ".fast-yaml.yml"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            if !dir.pop() {
                return None;
            }
        }
        None
    }

    /// Unsets `max-input-bytes`, `max-scan-ahead` and `max-diagnostics` unless they lower the
    /// default.
    ///
    /// For a config the user did not name, such as one found by [`ConfigFile::discover`]: the
    /// repository being linted controls that file, so it must not raise the bounds on parser
    /// and diagnostic memory. A value equal to the default is unset too, as it would still pin every parallel
    /// worker to the full scan-ahead limit. Returns the keys that asked for more than the
    /// default, so the caller can report them.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    /// use fast_yaml_linter::ConfigFile;
    ///
    /// let found = ConfigFile::load(Path::new(".fast-yaml.yaml")).unwrap();
    /// let (config, refused) = found.restrict_to_default_limits();
    /// assert!(config.max_input_bytes.is_none() || refused.is_empty());
    /// ```
    #[must_use]
    pub fn restrict_to_default_limits(mut self) -> (Self, Vec<TopLevelKey>) {
        let mut refused = Vec::new();
        if let Some(limit) = self.max_input_bytes
            && limit.get() >= MaxInputBytes::DEFAULT.get()
        {
            if limit.get() > MaxInputBytes::DEFAULT.get() {
                refused.push(TopLevelKey::MaxInputBytes);
            }
            self.max_input_bytes = None;
        }
        if let Some(limit) = self.max_scan_ahead
            && limit.get() >= MaxScanAhead::DEFAULT.get()
        {
            if limit.get() > MaxScanAhead::DEFAULT.get() {
                refused.push(TopLevelKey::MaxScanAhead);
            }
            self.max_scan_ahead = None;
        }
        if let Some(limit) = self.max_diagnostics
            && limit.get() >= MaxDiagnostics::DEFAULT.get()
        {
            if limit.get() > MaxDiagnostics::DEFAULT.get() {
                refused.push(TopLevelKey::MaxDiagnostics);
            }
            self.max_diagnostics = None;
        }
        (self, refused)
    }

    /// Splits into the `LintConfig` of the configured rules and the file selection.
    ///
    /// The file selection is not part of a `LintConfig`, so it is returned explicitly for the
    /// caller that discovers files.
    #[must_use]
    pub fn into_parts(self) -> (LintConfig, FileSelection) {
        (
            LintConfig {
                rules: self.rules,
                max_input_bytes: self.max_input_bytes.unwrap_or_default(),
                parse_limits: ParseLimits {
                    max_scan_ahead: self.max_scan_ahead.unwrap_or_default(),
                    ..ParseLimits::default()
                },
                ..LintConfig::default()
            },
            self.selection,
        )
    }

    /// Apply CLI flag overrides on top of a config-derived `LintConfig`.
    /// Only overrides fields where the CLI option was explicitly provided
    /// (`Some(_)` values). `allow_duplicate_keys: Some(true)` disables the
    /// `duplicate-key` rule; `Some(false)` leaves it as configured.
    #[must_use]
    pub fn merge_cli_overrides(
        mut config: LintConfig,
        max_line_length: Option<NonZeroUsize>,
        indent_size: Option<IndentSize>,
        allow_duplicate_keys: Option<bool>,
    ) -> LintConfig {
        if let Some(max) = max_line_length {
            config.rules.line_length.options.max = Some(max);
        }
        if let Some(size) = indent_size {
            config = config.with_indent_size(size);
        }
        if allow_duplicate_keys == Some(true) {
            config.rules.set_enabled(RuleName::DuplicateKey, false);
        }
        config
    }
}

fn not_positive(path: &Path, key: TopLevelKey, value: &Value) -> ConfigFileError {
    ConfigFileError::LimitNotPositive {
        path: path.to_owned(),
        key,
        found: match value {
            Value::Number(n) => n.to_string(),
            Value::String(text) => format!("'{}'", echo(text, KEY_LIMIT)),
            other => value_kind(other).to_owned(),
        },
    }
}

fn parse_max_diagnostics(
    path: &Path,
    key: TopLevelKey,
    value: &Value,
) -> Result<MaxDiagnostics, ConfigFileError> {
    value
        .as_u64()
        .map(|number| usize::try_from(number).unwrap_or(usize::MAX))
        .and_then(NonZeroUsize::new)
        .map(MaxDiagnostics::new)
        .ok_or_else(|| not_positive(path, key, value))
}

fn parse_limit<K: Bounds>(
    path: &Path,
    key: TopLevelKey,
    value: &Value,
) -> Result<Bounded<K>, ConfigFileError> {
    let number = value
        .as_u64()
        .ok_or_else(|| not_positive(path, key, value))?;
    usize::try_from(number)
        .ok()
        .map_or(
            Err(LimitRangeError {
                value: usize::MAX,
                min: 1,
                max: K::MAX,
            }),
            Bounded::new,
        )
        .map_err(|source| ConfigFileError::LimitOutOfRange {
            path: path.to_owned(),
            key,
            source,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Linter;
    use std::assert_matches;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn write_temp(content: &str) -> NamedTempFile {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(content.as_bytes()).unwrap();
        f
    }

    fn load_str(content: &str) -> Result<ConfigFile, ConfigFileError> {
        ConfigFile::load(write_temp(content).path())
    }

    #[cfg(feature = "schema")]
    #[test]
    fn schema_path_is_relative_to_the_file_that_sets_it() {
        let file = write_temp("rules:\n  schema:\n    path: s.json\n");
        let config = ConfigFile::load(file.path()).unwrap();
        assert_eq!(
            config.schema,
            Some(crate::SchemaFile::new(
                config_dir(file.path()).join("s.json")
            ))
        );
        for invalid in ["enable", "{}", "{path: ''}", "{path: s.json, level: error}"] {
            let error = load_str(&format!("rules:\n  schema: {invalid}\n")).unwrap_err();
            assert!(error.to_string().contains("'schema'"), "{error}");
        }
    }

    #[test]
    fn restrict_to_default_limits_refuses_a_higher_diagnostic_cap() {
        let default = MaxDiagnostics::DEFAULT.get();
        for (value, kept, refused) in [
            (10, true, false),
            (default, false, false),
            (default + 1, false, true),
        ] {
            let (config, keys) = load_str(&format!("max-diagnostics: {value}\n"))
                .unwrap()
                .restrict_to_default_limits();
            assert_eq!(config.max_diagnostics.is_some(), kept, "{value}");
            assert_eq!(
                keys.contains(&TopLevelKey::MaxDiagnostics),
                refused,
                "{value}"
            );
        }
    }

    #[test]
    fn restrict_to_default_limits_unsets_from_the_default_up_and_reports_above_it() {
        let input = MaxInputBytes::DEFAULT.get();
        let scan = MaxScanAhead::DEFAULT.get();
        for (key, default, reported) in [
            ("max-input-bytes", input, TopLevelKey::MaxInputBytes),
            ("max-scan-ahead", scan, TopLevelKey::MaxScanAhead),
        ] {
            for (value, kept, refused) in [
                (default - 1, true, false),
                (default, false, false),
                (default + 1, false, true),
            ] {
                let (config, keys) = load_str(&format!("{key}: {value}\n"))
                    .unwrap()
                    .restrict_to_default_limits();
                let set = config.max_input_bytes.is_some() || config.max_scan_ahead.is_some();
                assert_eq!(set, kept, "{key}: {value}");
                let expected = if refused { vec![reported] } else { Vec::new() };
                assert_eq!(keys, expected, "{key}: {value}");
            }
        }
    }

    fn rule_error(error: ConfigFileError) -> String {
        match error {
            ConfigFileError::InvalidRules { source, .. } => source.to_string(),
            other => panic!("expected InvalidRules, got {other:?}"),
        }
    }

    fn indent(size: u64) -> IndentSize {
        IndentSize::try_from(size).unwrap()
    }

    #[test]
    fn test_load_valid_config() {
        let cfg = load_str(
            "rules:\n  line-length:\n    enabled: true\n    max: 100\n  key-ordering:\n    enabled: false\n",
        )
        .unwrap();
        assert!(cfg.rules.line_length.enabled);
        assert_eq!(cfg.rules.line_length.options.max, NonZeroUsize::new(100));
        assert!(!cfg.rules.key_ordering.enabled);
    }

    #[test]
    fn test_max_diagnostics_key_and_inheritance() {
        let cfg = load_str("max-diagnostics: 25\n").unwrap();
        assert_eq!(cfg.max_diagnostics.map(MaxDiagnostics::get), Some(25));
        assert_eq!(load_str("rules: {}\n").unwrap().max_diagnostics, None);

        let base = write_temp("max-diagnostics: 7\n");
        let child = write_temp(&format!("extends: {}\n", base.path().display()));
        let cfg = ConfigFile::load(child.path()).unwrap();
        assert_eq!(cfg.max_diagnostics.map(MaxDiagnostics::get), Some(7));

        let over = write_temp(&format!(
            "extends: {}\nmax-diagnostics: 3\n",
            base.path().display()
        ));
        let cfg = ConfigFile::load(over.path()).unwrap();
        assert_eq!(cfg.max_diagnostics.map(MaxDiagnostics::get), Some(3));
    }

    #[test]
    fn test_max_diagnostics_rejects_invalid_values() {
        for (content, found) in [
            ("max-diagnostics: 0\n", "got 0"),
            ("max-diagnostics: -1\n", "got -1"),
            ("max-diagnostics: 1.5\n", "got 1.5"),
            ("max-diagnostics: many\n", "got 'many'"),
            ("max-diagnostics: [1]\n", "got a list"),
        ] {
            let message = load_str(content).unwrap_err().to_string();
            assert!(
                message.contains("'max-diagnostics' must be a positive integer"),
                "{message}"
            );
            assert!(message.contains(found), "{content:?}: {message}");
        }
    }

    #[test]
    fn test_max_input_bytes_key() {
        let cfg = load_str("max-input-bytes: 4096\n").unwrap();
        assert_eq!(cfg.max_input_bytes, Some(MaxInputBytes::new(4096).unwrap()));
        assert_eq!(
            cfg.into_parts().0.max_input_bytes,
            MaxInputBytes::new(4096).unwrap()
        );
        let unset = load_str("rules: {}\n").unwrap();
        assert_eq!(unset.max_input_bytes, None);
        assert_eq!(unset.into_parts().0.max_input_bytes, MaxInputBytes::DEFAULT);
    }

    #[test]
    fn test_max_input_bytes_rejects_invalid_values() {
        for (text, found) in [
            ("max-input-bytes: 1MiB\n", "got '1MiB'"),
            ("max-input-bytes: -5\n", "got -5"),
            ("max-input-bytes: 1.5\n", "got 1.5"),
            ("max-input-bytes: [1]\n", "got a list"),
        ] {
            let err = load_str(text).unwrap_err();
            assert_matches!(
                err,
                ConfigFileError::LimitNotPositive { .. },
                "{text}: {err:?}"
            );
            let message = err.to_string();
            assert!(
                message.contains("positive integer") && message.contains(found),
                "{message}"
            );
        }
        for text in [
            "max-input-bytes: 0\n",
            "max-input-bytes: 4294967296000000\n",
        ] {
            let err = load_str(text).unwrap_err();
            assert_matches!(
                err,
                ConfigFileError::LimitOutOfRange { .. },
                "{text}: {err:?}"
            );
        }
    }

    #[test]
    fn test_max_scan_ahead_key() {
        let cfg = load_str("max-scan-ahead: 4096\n").unwrap();
        assert_eq!(cfg.max_scan_ahead, Some(MaxScanAhead::new(4096).unwrap()));
        assert_eq!(
            cfg.into_parts().0.parse_limits.max_scan_ahead,
            MaxScanAhead::new(4096).unwrap()
        );
        let unset = load_str("rules: {}\n").unwrap();
        assert_eq!(unset.max_scan_ahead, None);
        assert_eq!(
            unset.into_parts().0.parse_limits.max_scan_ahead,
            MaxScanAhead::DEFAULT
        );
        for text in ["max-scan-ahead: 4MiB\n", "max-scan-ahead: -1\n"] {
            assert_matches!(
                load_str(text).unwrap_err(),
                ConfigFileError::LimitNotPositive {
                    key: TopLevelKey::MaxScanAhead,
                    ..
                }
            );
        }
        assert_matches!(
            load_str("max-scan-ahead: 0\n").unwrap_err(),
            ConfigFileError::LimitOutOfRange {
                key: TopLevelKey::MaxScanAhead,
                ..
            }
        );
    }

    #[test]
    fn test_max_input_bytes_out_of_range_message_names_the_range() {
        let err = load_str("max-input-bytes: 0\n").unwrap_err();
        let source = std::error::Error::source(&err).unwrap().to_string();
        assert!(source.contains("between 1 and"), "{source}");
    }

    #[test]
    fn test_max_input_bytes_beyond_u64_is_a_parse_error_naming_the_key() {
        let err = load_str("max-input-bytes: 99999999999999999999\n").unwrap_err();
        assert_matches!(err, ConfigFileError::Parse { .. }, "{err:?}");
        let source = std::error::Error::source(&err).unwrap().to_string();
        assert!(source.contains("max-input-bytes"), "{source}");
    }

    #[test]
    fn test_load_missing_file_returns_error() {
        let result = ConfigFile::load(Path::new("/nonexistent/path/.fast-yaml.yaml"));
        assert_matches!(result, Err(ConfigFileError::Io { .. }));
    }

    #[test]
    fn test_load_utf16_config_returns_decode_error() {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(&[0xFF, 0xFE, b'r', 0x00]).unwrap();
        let err = ConfigFile::load(f.path()).unwrap_err();
        assert_matches!(err, ConfigFileError::Decode { .. }, "{err:?}");
        let source = std::error::Error::source(&err).unwrap().to_string();
        assert!(source.contains("UTF-16LE"), "{source}");
    }

    #[test]
    fn test_load_invalid_yaml_returns_rejected_error() {
        assert_matches!(
            load_str("rules: [broken yaml: {"),
            Err(ConfigFileError::Rejected { .. })
        );
    }

    #[test]
    fn test_tab_indented_flow_collection_is_rejected_with_its_position() {
        let err = load_str("rules: {\n\tline-length: {max: 10}\n}\n").unwrap_err();
        let ConfigFileError::Rejected { source, .. } = err else {
            panic!("rejection expected, got {err:?}");
        };
        assert!(source.reason().contains("tab"), "{source}");
        assert_eq!(source.position().line().get(), 2);
    }

    #[test]
    fn test_top_level_typo_is_rejected() {
        let err = load_str("rulez:\n  line-length: {max: 10}\n").unwrap_err();
        assert_matches!(err, ConfigFileError::UnknownKey { .. }, "{err:?}");
        let message = err.to_string();
        assert!(
            message.contains("rulez") && message.contains("'rules'"),
            "{message}"
        );
    }

    #[test]
    fn test_non_mapping_file_is_rejected() {
        assert_matches!(
            load_str("- a\n- b\n"),
            Err(ConfigFileError::NotAMapping { .. })
        );
        assert_matches!(load_str("5\n"), Err(ConfigFileError::NotAMapping { .. }));
    }

    #[test]
    fn test_rules_must_be_a_mapping() {
        let err = load_str("rules: 5\n").unwrap_err();
        assert!(rule_error(err).contains("mapping of rule names"));
    }

    #[test]
    fn test_hostile_key_is_bounded_and_escaped() {
        let long = "k".repeat(100_000);
        let err = load_str(&format!("rules:\n  ? {long}\n  : 1\n")).unwrap_err();
        assert!(rule_error(err).len() < 1_000);
        let err = load_str("rules:\n  \"a\\e[2Jb\": 1\n").unwrap_err();
        let message = rule_error(err);
        assert!(!message.contains('\u{1b}'), "{message:?}");
        let err = load_str(&format!("? {long}\n: 1\n")).unwrap_err();
        assert!(err.to_string().len() < 1_000);
    }

    #[test]
    fn test_load_without_rules_section_uses_defaults() {
        assert_eq!(load_str("").unwrap().rules, RulesConfig::default());
        assert_eq!(load_str("rules:\n").unwrap().rules, RulesConfig::default());
        assert_eq!(load_str("rules: {}").unwrap().rules, RulesConfig::default());
    }

    #[test]
    fn test_unknown_rule_is_hard_error() {
        let err = load_str("rules:\n  unknown-rule-xyz:\n    enabled: true\n").unwrap_err();
        assert_matches!(
            err,
            ConfigFileError::InvalidRules {
                source: RuleConfigError::UnknownRule(_),
                ..
            }
        );
        assert!(rule_error(err).contains("unknown-rule-xyz"));
    }

    #[test]
    fn test_option_typo_names_rule_and_key() {
        let err = load_str("rules:\n  quoted-strings:\n    quote-type: singel\n").unwrap_err();
        let message = rule_error(err);
        assert!(message.contains("quoted-strings"), "{message}");
        assert!(message.contains("quote-type"), "{message}");
    }

    #[test]
    fn test_into_parts_disables_rule() {
        let lint_config = load_str("rules:\n  key-ordering:\n    enabled: false\n")
            .unwrap()
            .into_parts()
            .0;
        assert!(!lint_config.is_rule_enabled(crate::rules::RuleId::BuiltIn(RuleName::KeyOrdering)));
    }

    #[test]
    fn test_line_length_max_actually_affects_linting() {
        let long_line = "name: a-sixty-character-line-that-exceeds-fifty-chars-limit!!";
        assert_eq!(long_line.len(), 61);
        let lint_config = load_str("rules:\n  line-length:\n    max: 50\n")
            .unwrap()
            .into_parts()
            .0;
        let diagnostics = Linter::with_config(lint_config).lint(long_line).unwrap();
        assert!(diagnostics.iter().any(|d| d.code.as_str() == "line-length"));
    }

    #[test]
    fn test_line_length_default_not_triggered_for_short_line() {
        let short_line = "name: this-line-is-about-sixty-characters-long-no-more-here";
        let lint_config = load_str("rules: {}").unwrap().into_parts().0;
        let diagnostics = Linter::with_config(lint_config).lint(short_line).unwrap();
        assert!(!diagnostics.iter().any(|d| d.code.as_str() == "line-length"));
    }

    #[test]
    fn test_indentation_indent_size_actually_affects_linting() {
        let yaml = "list:\n  - item\n";
        let lint_config = load_str("rules:\n  indentation:\n    indent-size: 4\n")
            .unwrap()
            .into_parts()
            .0;
        let diagnostics = Linter::with_config(lint_config).lint(yaml).unwrap();
        assert!(diagnostics.iter().any(|d| d.code.as_str() == "indentation"));
    }

    #[test]
    fn test_indentation_default_not_triggered_for_2space() {
        let yaml = "list:\n  - item\n";
        let lint_config = load_str("rules: {}").unwrap().into_parts().0;
        let diagnostics = Linter::with_config(lint_config).lint(yaml).unwrap();
        assert!(!diagnostics.iter().any(|d| d.code.as_str() == "indentation"));
    }

    #[test]
    fn test_merge_cli_overrides_takes_precedence() {
        let result = ConfigFile::merge_cli_overrides(
            LintConfig::default(),
            NonZeroUsize::new(200),
            Some(indent(4)),
            Some(true),
        );
        assert_eq!(result.rules.line_length.options.max, NonZeroUsize::new(200));
        assert_eq!(result.rules.indentation.options.indent_size().get(), 4);
        assert!(!result.rules.duplicate_key.enabled);
    }

    #[test]
    fn test_merge_cli_overrides_none_does_not_override() {
        let base = LintConfig::new()
            .with_max_line_length(NonZeroUsize::new(42))
            .with_indent_size(indent(3));
        let result = ConfigFile::merge_cli_overrides(base, None, None, Some(false));
        assert_eq!(result.rules.line_length.options.max, NonZeroUsize::new(42));
        assert_eq!(result.rules.indentation.options.indent_size().get(), 3);
        assert!(result.rules.duplicate_key.enabled);
    }

    #[test]
    fn test_discover_finds_config_in_same_dir() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join(".fast-yaml.yaml");
        std::fs::write(&config_path, "rules: {}").unwrap();

        let found = ConfigFile::discover(dir.path());
        assert_eq!(found, Some(config_path));
    }

    #[test]
    fn test_discover_finds_config_in_parent() {
        let parent = tempfile::tempdir().unwrap();
        let child = parent.path().join("subdir");
        std::fs::create_dir(&child).unwrap();
        let config_path = parent.path().join(".fast-yaml.yaml");
        std::fs::write(&config_path, "rules: {}").unwrap();

        let found = ConfigFile::discover(&child);
        assert_eq!(found, Some(config_path));
    }

    #[test]
    fn test_discover_returns_none_when_not_found() {
        let found = ConfigFile::discover(Path::new("/"));
        assert!(found.is_none());
    }

    #[test]
    fn load_alias_bomb_config_rejected() {
        use std::fmt::Write as _;
        let mut yaml = format!("a0: &a0 \"{}\"\n", "x".repeat(1024));
        for i in 1..=8 {
            let refs = vec![format!("*a{}", i - 1); 9].join(",");
            writeln!(yaml, "a{i}: &a{i} [{refs}]").unwrap();
        }
        assert_matches!(load_str(&yaml), Err(ConfigFileError::Rejected { .. }));
    }

    fn load_in(dir: &tempfile::TempDir, content: &str) -> Result<ConfigFile, ConfigFileError> {
        let path = dir.path().join(".fast-yaml.yaml");
        std::fs::write(&path, content).unwrap();
        ConfigFile::load(&path)
    }

    fn invalid_key(error: ConfigFileError) -> (TopLevelKey, String) {
        match error {
            ConfigFileError::InvalidKey { key, message, .. } => (key, message),
            other => panic!("expected InvalidKey, got {other:?}"),
        }
    }

    #[test]
    fn extends_starts_from_the_preset() {
        let default = load_str("extends: default\n").unwrap();
        assert_eq!(default.rules, Preset::Default.rules());
        let relaxed = load_str("extends: relaxed\nrules:\n  line-length: {max: 120}\n").unwrap();
        assert_eq!(
            relaxed.rules.line_length.options.max,
            NonZeroUsize::new(120)
        );
        assert_eq!(
            relaxed.rules.line_length.severity,
            Some(crate::Severity::Warning)
        );
        assert!(!relaxed.rules.comments.enabled);
    }

    #[test]
    fn key_order_does_not_matter_for_extends() {
        let first = load_str("extends: relaxed\nrules:\n  colons: disable\n").unwrap();
        let last = load_str("rules:\n  colons: disable\nextends: relaxed\n").unwrap();
        assert_eq!(first.rules, last.rules);
        assert!(!last.rules.colons.enabled);
    }

    #[test]
    fn rules_override_enables_a_preset_disabled_rule_with_error_severity() {
        for rules in [
            "quoted-strings: enable",
            "quoted-strings: {quote-type: single}",
            "quoted-strings: warning",
        ] {
            let cfg = load_str(&format!("extends: default\nrules:\n  {rules}\n")).unwrap();
            assert!(cfg.rules.quoted_strings.enabled, "{rules}");
            assert_eq!(
                cfg.rules.quoted_strings.options.required,
                crate::rules::QuoteRequirement::Always,
                "{rules}"
            );
        }
        let cfg = load_str("extends: relaxed\nrules:\n  truthy: {check-keys: false}\n").unwrap();
        assert!(cfg.rules.truthy.enabled);
        assert_eq!(cfg.rules.truthy.severity, Some(crate::Severity::Error));
        let cfg = load_str("extends: default\nrules:\n  document-end: enable\n").unwrap();
        assert_eq!(
            cfg.rules.document_end.severity,
            Some(crate::Severity::Error)
        );
    }

    #[test]
    fn without_extends_a_mapping_does_not_enable_a_disabled_rule() {
        let cfg = load_str("rules:\n  braces: {enabled: false}\n").unwrap();
        assert!(!cfg.rules.braces.enabled);
        assert_eq!(
            cfg.rules.quoted_strings,
            RulesConfig::default().quoted_strings
        );
    }

    #[test]
    fn invalid_extends_is_reported() {
        for (content, needle) in [
            ("extends: ''\n", "the path is empty"),
            ("extends: [default]\n", "or the path of a config file"),
            ("extends: 5\n", "or the path of a config file"),
        ] {
            let (key, message) = invalid_key(load_str(content).unwrap_err());
            assert_eq!(key, TopLevelKey::Extends);
            assert!(message.contains(needle), "{content}: {message}");
        }
    }

    fn write_file(dir: &tempfile::TempDir, name: &str, content: &str) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn extends_a_file_applies_its_rules_first() {
        let dir = tempfile::tempdir().unwrap();
        write_file(
            &dir,
            "base.yaml",
            "rules:\n  line-length: {max: 100}\n  key-ordering: {enabled: true}\n  colons: disable\n",
        );
        let path = write_file(
            &dir,
            "main.yaml",
            "extends: base.yaml\nrules:\n  line-length: {allow-non-breakable-words: false}\n  colons: enable\n",
        );
        let cfg = ConfigFile::load(&path).unwrap();
        assert_eq!(cfg.rules.line_length.options.max, NonZeroUsize::new(100));
        assert!(!cfg.rules.line_length.options.allow_non_breakable_words);
        assert!(cfg.rules.key_ordering.enabled);
        assert!(cfg.rules.colons.enabled);
    }

    #[test]
    fn extends_resolves_relative_to_the_extending_file_and_nests() {
        let dir = tempfile::tempdir().unwrap();
        write_file(
            &dir,
            "shared/root.yaml",
            "extends: relaxed\nrules:\n  line-length: {max: 90}\n",
        );
        write_file(
            &dir,
            "shared/mid.yaml",
            "extends: root.yaml\nrules:\n  key-ordering: enable\n",
        );
        let path = write_file(
            &dir,
            "project/.fast-yaml.yaml",
            "extends: ../shared/mid.yaml\n",
        );
        let cfg = ConfigFile::load(&path).unwrap();
        assert_eq!(cfg.rules.line_length.options.max, NonZeroUsize::new(90));
        assert!(cfg.rules.key_ordering.enabled);
        assert!(!cfg.rules.document_start.enabled);
    }

    #[test]
    fn extends_inherits_limits_and_ignore_but_not_yaml_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write_file(
            &dir,
            "base.yaml",
            "max-input-bytes: 4096\nmax-scan-ahead: 2048\nignore: ['vendor/']\nyaml-files: ['*.cfg']\n",
        );
        let own = write_file(
            &dir,
            "own.yaml",
            "extends: base.yaml\nmax-input-bytes: 8192\n",
        );
        let cfg = ConfigFile::load(&own).unwrap();
        assert_eq!(cfg.max_input_bytes, Some(MaxInputBytes::new(8192).unwrap()));
        assert_eq!(cfg.max_scan_ahead, Some(MaxScanAhead::new(2048).unwrap()));
        assert!(cfg.selection.yaml_files.is_none());
        let ignore = cfg.selection.ignore.unwrap();
        assert!(ignore.matches(&root.join("vendor/a.yaml"), false));
        let overriding = write_file(
            &dir,
            "over.yaml",
            "extends: base.yaml\nignore: ['other/']\n",
        );
        let ignore = ConfigFile::load(&overriding)
            .unwrap()
            .selection
            .ignore
            .unwrap();
        assert!(!ignore.matches(&root.join("vendor/a.yaml"), false));
        assert!(ignore.matches(&root.join("other/a.yaml"), false));
    }

    #[test]
    fn extends_a_missing_file_names_both_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "main.yaml", "extends: nowhere.yaml\n");
        let err = ConfigFile::load(&path).unwrap_err();
        let ConfigFileError::Extended { source, .. } = &err else {
            panic!("expected Extended, got {err:?}");
        };
        assert_matches!(
            **source,
            ConfigFileError::Io { ref path, .. } if path.ends_with("nowhere.yaml"),
            "{source:?}"
        );
        assert!(err.to_string().contains("'extends'"));
    }

    #[test]
    fn extends_cycles_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let first = write_file(&dir, "a.yaml", "extends: b.yaml\n");
        write_file(&dir, "b.yaml", "extends: a.yaml\n");
        let mut error = ConfigFile::load(&first).unwrap_err();
        while let ConfigFileError::Extended { source, .. } = error {
            error = *source;
        }
        assert_matches!(error, ConfigFileError::ExtendsCycle { .. }, "{error:?}");
        let selfish = write_file(&dir, "self.yaml", "extends: ./self.yaml\n");
        let mut error = ConfigFile::load(&selfish).unwrap_err();
        while let ConfigFileError::Extended { source, .. } = error {
            error = *source;
        }
        assert_matches!(error, ConfigFileError::ExtendsCycle { .. }, "{error:?}");
    }

    #[test]
    fn extends_depth_is_capped() {
        let dir = tempfile::tempdir().unwrap();
        let last = MAX_EXTENDS_DEPTH + 1;
        for level in 0..last {
            write_file(
                &dir,
                &format!("{level}.yaml"),
                &format!("extends: {}.yaml\n", level + 1),
            );
        }
        write_file(&dir, &format!("{last}.yaml"), "rules: {}\n");
        let mut error = ConfigFile::load(&dir.path().join("0.yaml")).unwrap_err();
        while let ConfigFileError::Extended { source, .. } = error {
            error = *source;
        }
        assert_matches!(error, ConfigFileError::ExtendsTooDeep { .. }, "{error:?}");
        let within = MAX_EXTENDS_DEPTH - 1;
        write_file(&dir, &format!("{within}.yaml"), "rules: {}\n");
        assert!(ConfigFile::load(&dir.path().join("0.yaml")).is_ok());
    }

    #[test]
    fn ignore_from_file_reads_patterns_next_to_the_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write_file(&dir, ".yamlignore", "vendor/\n# comment\n*.tmp.yaml\n");
        write_file(&dir, "more.txt", "build/\n");
        for content in [
            "ignore-from-file: .yamlignore\n",
            "ignore-from-file: [.yamlignore, more.txt]\n",
        ] {
            let ignore = load_in(&dir, content).unwrap().selection.ignore.unwrap();
            assert!(
                ignore.matches(&root.join("vendor/a.yaml"), false),
                "{content}"
            );
            assert!(
                ignore.matches(&root.join("x/a.tmp.yaml"), false),
                "{content}"
            );
            assert!(!ignore.matches(&root.join("a.yaml"), false), "{content}");
        }
        let both = load_in(&dir, "ignore-from-file: [.yamlignore, more.txt]\n")
            .unwrap()
            .selection
            .ignore
            .unwrap();
        assert!(both.matches(&root.join("build/a.yaml"), false));
    }

    #[test]
    fn ignore_from_file_errors() {
        let dir = tempfile::tempdir().unwrap();
        write_file(&dir, ".yamlignore", "vendor/\n");
        let (key, message) = invalid_key(
            load_in(&dir, "ignore: ['a']\nignore-from-file: .yamlignore\n").unwrap_err(),
        );
        assert_eq!(key, TopLevelKey::IgnoreFromFile);
        assert!(message.contains("together"), "{message}");
        let err = load_in(&dir, "ignore-from-file: missing.txt\n").unwrap_err();
        assert_matches!(err, ConfigFileError::Io { .. }, "{err:?}");
        let (key, _) = invalid_key(load_in(&dir, "ignore-from-file: 5\n").unwrap_err());
        assert_eq!(key, TopLevelKey::IgnoreFromFile);
    }

    fn innermost(mut error: ConfigFileError) -> ConfigFileError {
        while let ConfigFileError::Extended { source, .. } = error {
            error = *source;
        }
        error
    }

    #[test]
    fn oversized_files_are_rejected_for_every_read() {
        let dir = tempfile::tempdir().unwrap();
        write_file(
            &dir,
            "huge.txt",
            &"a\n".repeat(MAX_CONFIG_FILE_BYTES / 2 + 1),
        );
        let err = load_in(&dir, "ignore-from-file: huge.txt\n").unwrap_err();
        assert_matches!(err, ConfigFileError::TooLarge { .. }, "{err:?}");
        assert!(err.to_string().contains(&MAX_CONFIG_FILE_BYTES.to_string()));
        let huge = write_file(
            &dir,
            "huge.yaml",
            &format!("#{}\n", "a".repeat(MAX_CONFIG_FILE_BYTES)),
        );
        assert_matches!(
            ConfigFile::load(&huge).unwrap_err(),
            ConfigFileError::TooLarge { .. }
        );
        let main = write_file(&dir, "main.yaml", "extends: huge.yaml\n");
        let err = innermost(ConfigFile::load(&main).unwrap_err());
        assert_matches!(err, ConfigFileError::TooLarge { .. }, "{err:?}");
        let exact = write_file(&dir, "exact.yaml", &"#".repeat(MAX_CONFIG_FILE_BYTES));
        assert!(ConfigFile::load(&exact).is_ok());
    }

    #[test]
    fn directories_are_not_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        for content in ["extends: sub\n", "ignore-from-file: sub\n"] {
            let err = innermost(load_in(&dir, content).unwrap_err());
            assert_matches!(
                err,
                ConfigFileError::NotRegularFile { .. },
                "{content}: {err:?}"
            );
        }
        let err = ConfigFile::load(&dir.path().join("sub")).unwrap_err();
        assert_matches!(err, ConfigFileError::NotRegularFile { .. }, "{err:?}");
    }

    #[cfg(unix)]
    #[test]
    fn pipes_and_devices_are_never_opened() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        for content in ["extends: pipe\n", "ignore-from-file: pipe\n"] {
            let err = innermost(load_in(&dir, content).unwrap_err());
            assert_matches!(
                err,
                ConfigFileError::NotRegularFile { .. },
                "{content}: {err:?}"
            );
        }
        assert_matches!(
            ConfigFile::load(&fifo).unwrap_err(),
            ConfigFileError::NotRegularFile { .. }
        );
        for device in ["/dev/zero", "/dev/null"] {
            for content in [
                format!("extends: {device}\n"),
                format!("ignore-from-file: {device}\n"),
            ] {
                let err = innermost(load_in(&dir, &content).unwrap_err());
                assert_matches!(
                    err,
                    ConfigFileError::NotRegularFile { .. },
                    "{content}: {err:?}"
                );
            }
        }
    }

    #[test]
    fn errors_of_an_extended_file_do_not_quote_its_content() {
        let dir = tempfile::tempdir().unwrap();
        for (base, secret) in [
            ("sekret-key: 1\n", "sekret-key"),
            ("rules: [sekret-value\n", "sekret-value"),
            ("rules: {sekret-rule: enable}\n", "sekret-rule"),
            ("rules: {braces: {sekret-option: 1}}\n", "sekret-option"),
            ("rules: {braces: sekret-severity}\n", "sekret-severity"),
            ("max-input-bytes: sekret-value\n", "sekret-value"),
            ("max-input-bytes: 0\n# sekret-value\n", "sekret-value"),
            ("locale: [sekret-value]\n", "sekret-value"),
            ("extends: [sekret-value]\n", "sekret-value"),
            ("ignore: 5\n# sekret-value\n", "sekret-value"),
            ("ignore: ['[sekret-pattern']\n", "sekret-pattern"),
            ("yaml-files: [sekret-value, 1]\n", "sekret-value"),
            ("- sekret-value\n", "sekret-value"),
        ] {
            write_file(&dir, "base.yaml", base);
            let err = load_in(&dir, "extends: base.yaml\n").unwrap_err();
            let mut chain = err.to_string();
            let mut source = std::error::Error::source(&err);
            while let Some(cause) = source {
                chain.push_str(&cause.to_string());
                source = cause.source();
            }
            assert!(!chain.contains(secret), "{base}: {chain}");
            assert!(chain.contains("base.yaml"), "{base}: {chain}");
        }
        let mut bytes = b"a: 1\n#".to_vec();
        bytes.extend_from_slice(&[0xff, 0xfe, 0xfd]);
        std::fs::write(dir.path().join("base.yaml"), bytes).unwrap();
        let err = load_in(&dir, "extends: base.yaml\n").unwrap_err();
        assert!(innermost(err).to_string().contains("base.yaml"));
    }

    #[test]
    fn extended_ignore_from_file_is_inherited() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write_file(&dir, "shared/.yamlignore", "vendor/\n");
        write_file(&dir, "shared/base.yaml", "ignore-from-file: .yamlignore\n");
        let path = write_file(&dir, "main.yaml", "extends: shared/base.yaml\n");
        let ignore = ConfigFile::load(&path).unwrap().selection.ignore.unwrap();
        assert!(ignore.matches(&root.join("shared/vendor/a.yaml"), false));
    }

    #[test]
    fn ignore_accepts_a_block_string_or_a_list() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for content in [
            "ignore: |\n  vendor/\n  # comment\n  *.tmp.yaml\n",
            "ignore: ['vendor/', '*.tmp.yaml']\n",
        ] {
            let ignore = load_in(&dir, content).unwrap().selection.ignore.unwrap();
            assert!(
                ignore.matches(&root.join("vendor/a.yaml"), false),
                "{content}"
            );
            assert!(
                ignore.matches(&root.join("x/a.tmp.yaml"), false),
                "{content}"
            );
            assert!(!ignore.matches(&root.join("a.yaml"), false), "{content}");
        }
    }

    #[test]
    fn invalid_ignore_and_yaml_files_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        for (content, key) in [
            ("ignore: 5\n", TopLevelKey::Ignore),
            ("ignore: [a, 1]\n", TopLevelKey::Ignore),
            ("ignore: ~\n", TopLevelKey::Ignore),
            ("ignore: ['{a']\n", TopLevelKey::Ignore),
            ("yaml-files: '*.yaml'\n", TopLevelKey::YamlFiles),
            ("yaml-files: [1]\n", TopLevelKey::YamlFiles),
            ("yaml-files: ['{a']\n", TopLevelKey::YamlFiles),
        ] {
            let (found, message) = invalid_key(load_in(&dir, content).unwrap_err());
            assert_eq!(found, key, "{content}");
            assert_ne!(message, "");
        }
    }

    #[test]
    fn yaml_files_match_file_names() {
        let cfg = load_str("yaml-files: ['*.yaml.j2']\n").unwrap();
        let files = cfg.selection.yaml_files.unwrap();
        assert!(files.matches(Path::new("dir/a.yaml.j2")));
        assert!(!files.matches(Path::new("dir/a.yaml")));
        assert!(cfg.selection.ignore.is_none());
    }

    #[test]
    fn load_multi_document_config_errors() {
        assert_matches!(
            load_str("---\nrules: {}\n---\nrules: {}\n"),
            Err(ConfigFileError::Parse { .. })
        );
    }
}
