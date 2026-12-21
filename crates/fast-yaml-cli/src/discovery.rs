//! File discovery for batch processing.

use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use fast_yaml_core::fs::{DisplayPath, EscapedText};
use fast_yaml_parallel::markdown::MarkdownFiles;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

use crate::error::{DiscoveryError, PathError, StdinLineCause};
use crate::file_filter::FileFilter;

/// Maximum number of paths that can be read from stdin.
const MAX_STDIN_PATHS: usize = 100_000;

/// Maximum line length for stdin input.
const MAX_LINE_LENGTH: usize = 4096;

/// Maximum number of glob matches to prevent memory exhaustion.
const MAX_GLOB_MATCHES: usize = 100_000;

/// Maximum number of entries a glob expansion visits, matching or not.
const MAX_GLOB_VISITED: usize = 1_000_000;

/// Default recursion depth of a directory walk and of a `**` glob.
const DEFAULT_MAX_DEPTH: usize = 100;

/// Name of the yamllint config file, a hidden file that yamllint lints by default.
const YAMLLINT_FILE_NAME: &str = ".yamllint";

/// Glob patterns that select files by name, and whether the user gave them.
///
/// The provenance matters because a lint config's `yaml-files` replaces the default patterns
/// but never an explicit `--include`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncludePatterns {
    /// Built-in `*.yaml` and `*.yml`
    Default,
    /// Built-in `*.yaml`, `*.yml` and `.yamllint`, the yamllint default; lint only
    DefaultWithYamllint,
    /// Patterns from `--include`
    User(Vec<String>),
}

impl IncludePatterns {
    /// Returns the glob patterns to compile.
    #[must_use]
    pub fn patterns(&self) -> Vec<String> {
        match self {
            Self::Default => vec!["*.yaml".into(), "*.yml".into()],
            Self::DefaultWithYamllint => {
                vec!["*.yaml".into(), "*.yml".into(), YAMLLINT_FILE_NAME.into()]
            }
            Self::User(patterns) => patterns.clone(),
        }
    }
}

/// Configuration for file discovery.
///
/// Include and exclude patterns are matched case-insensitively.
#[derive(Debug, Clone)]
pub struct DiscoveryConfig {
    /// Glob patterns for files to include (default: "*.yaml", "*.yml", ".yamllint")
    pub include: IncludePatterns,
    /// Glob patterns for files/directories to exclude (e.g., "**/vendor/**")
    pub exclude_patterns: Vec<String>,
    /// Maximum recursion depth (None = unlimited)
    pub max_depth: Option<usize>,
    /// Whether to include hidden files/directories
    pub include_hidden: bool,
    /// Whether to respect .gitignore files
    pub respect_gitignore: bool,
    /// Whether to follow symbolic links
    pub follow_symlinks: bool,
    /// File selection from a lint config file (`ignore`, `yaml-files`)
    pub file_filter: FileFilter,
    /// Whether Markdown files are selected as well, unless `--include` names the patterns
    pub markdown: MarkdownFiles,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            include: IncludePatterns::Default,
            exclude_patterns: vec![],
            max_depth: Some(DEFAULT_MAX_DEPTH),
            include_hidden: false,
            respect_gitignore: true,
            follow_symlinks: false,
            file_filter: FileFilter::default(),
            markdown: MarkdownFiles::AsYaml,
        }
    }
}

impl DiscoveryConfig {
    /// Create a new configuration with default settings.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set include patterns (builder pattern).
    #[must_use]
    pub fn with_include_patterns(mut self, patterns: Vec<String>) -> Self {
        self.include = IncludePatterns::User(patterns);
        self
    }

    /// Set the config-file file selection (builder pattern).
    #[must_use]
    #[cfg_attr(
        not(feature = "linter"),
        expect(
            clippy::missing_const_for_fn,
            reason = "the linter-feature body is not const"
        )
    )]
    pub fn with_file_filter(mut self, filter: FileFilter) -> Self {
        self.file_filter = filter;
        self
    }

    /// Set whether Markdown files are selected (builder pattern).
    #[must_use]
    pub const fn with_markdown(mut self, markdown: MarkdownFiles) -> Self {
        self.markdown = markdown;
        self
    }

    /// Set exclude patterns (builder pattern).
    #[must_use]
    pub fn with_exclude_patterns(mut self, patterns: Vec<String>) -> Self {
        self.exclude_patterns = patterns;
        self
    }

    /// Set maximum recursion depth.
    #[must_use]
    pub const fn with_max_depth(mut self, depth: Option<usize>) -> Self {
        self.max_depth = depth;
        self
    }

    /// Set unlimited recursion depth (use with caution).
    #[must_use]
    pub const fn with_unlimited_depth(mut self) -> Self {
        self.max_depth = None;
        self
    }

    /// Set whether to include hidden files.
    #[must_use]
    pub const fn with_hidden(mut self, include: bool) -> Self {
        self.include_hidden = include;
        self
    }

    /// Set whether to respect .gitignore.
    #[must_use]
    pub const fn with_gitignore(mut self, respect: bool) -> Self {
        self.respect_gitignore = respect;
        self
    }

    /// Set whether to follow symbolic links.
    #[must_use]
    pub const fn with_follow_symlinks(mut self, follow: bool) -> Self {
        self.follow_symlinks = follow;
        self
    }
}

/// A positional path argument resolved against the filesystem.
///
/// Resolving up front makes a missing path an error instead of an empty glob expansion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputPath {
    /// Existing non-directory path
    File(PathBuf),
    /// Existing directory
    Dir(PathBuf),
    /// Non-existent path containing `*` or `?`
    Glob(String),
}

impl InputPath {
    /// Classifies `path` as a file, directory, or glob pattern.
    ///
    /// # Errors
    ///
    /// Returns [`PathError::PathNotFound`] or [`PathError::BrokenSymlink`] when the path
    /// does not exist and is not a glob pattern, and permission or I/O errors otherwise.
    pub fn resolve(path: PathBuf) -> Result<Self, DiscoveryError> {
        match path.metadata() {
            Ok(meta) if meta.is_dir() => Ok(Self::Dir(path)),
            Ok(_) => Ok(Self::File(path)),
            Err(e) => {
                let lossy = path.to_string_lossy();
                if is_glob_candidate(e.kind(), &lossy) {
                    Ok(Self::Glob(lossy.into_owned()))
                } else {
                    Err(classify_io_error(path, e).into())
                }
            }
        }
    }
}

/// Maps a filesystem error on `path` to the matching [`DiscoveryError`].
fn classify_io_error(path: impl Into<PathBuf>, source: std::io::Error) -> PathError {
    let path = path.into();
    match source.kind() {
        std::io::ErrorKind::NotFound if path.symlink_metadata().is_ok() => {
            PathError::BrokenSymlink { path }
        }
        std::io::ErrorKind::NotFound => PathError::PathNotFound { path },
        std::io::ErrorKind::PermissionDenied => PathError::PermissionDenied { path },
        _ => PathError::IoError { path, source },
    }
}

/// A missing path with `*` or `?` is a pattern; Windows reports `*` and `?` as invalid names.
fn is_glob_candidate(kind: std::io::ErrorKind, s: &str) -> bool {
    matches!(
        kind,
        std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidFilename
    ) && contains_glob_chars(s)
}

/// `[` alone does not make a pattern: `m[1].yaml` is a literal file name, not a character class.
fn contains_glob_chars(s: &str) -> bool {
    s.contains(['*', '?'])
}

/// Where a batch run takes its files from.
#[derive(Debug, Clone)]
pub enum BatchSource {
    /// Resolved positional paths
    Paths(Vec<InputPath>),
    /// One path per line on stdin
    StdinList,
    /// The lines of a stdin list already read, for a command that needs the files twice
    Listed(String),
}

/// Origin of a discovered file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryOrigin {
    /// File was specified directly as a path argument
    DirectPath,
    /// File was found by walking a directory
    DirectoryWalk,
    /// File was found by expanding a glob pattern
    GlobExpansion,
    /// File path was read from stdin
    StdinList,
}

impl DiscoveryOrigin {
    /// Whether the user named the file, as opposed to it being found by a walk or a glob.
    #[must_use]
    pub const fn is_explicit(self) -> bool {
        matches!(self, Self::DirectPath | Self::StdinList)
    }
}

/// A discovered file with its origin information.
#[derive(Debug, Clone)]
pub struct DiscoveredFile {
    /// Canonical path to the file
    pub path: PathBuf,
    /// How this file was discovered
    pub origin: DiscoveryOrigin,
}

/// Files collected so far, and whether the config `ignore` dropped any candidate.
#[derive(Default)]
struct Found {
    files: Vec<DiscoveredFile>,
    /// Canonical path to its index in `files`
    seen: HashMap<PathBuf, usize>,
    dropped_by_config: bool,
}

impl Found {
    /// Records a sighting; an explicit sighting upgrades the origin of a file found implicitly.
    fn record(&mut self, canonical: PathBuf, origin: DiscoveryOrigin) {
        if let Some(&index) = self.seen.get(&canonical) {
            let known = &mut self.files[index];
            if origin.is_explicit() && !known.origin.is_explicit() {
                known.origin = origin;
            }
            return;
        }
        self.seen.insert(canonical.clone(), self.files.len());
        self.files.push(DiscoveredFile {
            path: canonical,
            origin,
        });
    }

    /// A run that found nothing is an error unless the config `ignore` dropped something.
    fn finish(self, empty_is_ok: bool) -> Result<Vec<DiscoveredFile>, DiscoveryError> {
        if self.files.is_empty() && !self.dropped_by_config && !empty_is_ok {
            return Err(DiscoveryError::NoYamlFiles);
        }
        Ok(self.files)
    }
}

/// File discovery engine.
#[derive(Debug)]
pub struct FileDiscovery {
    config: DiscoveryConfig,
    include_matcher: GlobSet,
    exclude_matcher: GlobSet,
}

impl FileDiscovery {
    /// Create a new file discovery instance.
    pub fn new(config: DiscoveryConfig) -> Result<Self, DiscoveryError> {
        let include_matcher = build_globset(&config.include.patterns())?;
        let exclude_matcher = build_globset(&config.exclude_patterns)?;

        Ok(Self {
            config,
            include_matcher,
            exclude_matcher,
        })
    }

    /// Discover files from a [`BatchSource`].
    ///
    /// # Errors
    ///
    /// Returns an error if a file cannot be canonicalized, a glob matches nothing, a stdin line
    /// is overlong or names a missing path, a directory or a file the include patterns reject,
    /// or stdin cannot be read, or every input is filtered out
    /// ([`DiscoveryError::NoYamlFiles`]). An empty stdin list yields no files and no error, and
    /// neither does a run whose candidates were all dropped by the config file's `ignore`.
    pub fn discover_source(
        &self,
        source: &BatchSource,
    ) -> Result<Vec<DiscoveredFile>, DiscoveryError> {
        match source {
            BatchSource::Paths(paths) => self.discover(paths),
            BatchSource::StdinList => self.discover_from_stdin(),
            BatchSource::Listed(list) => self.discover_from_reader(list.as_bytes()),
        }
    }

    /// Discover files from the given paths.
    ///
    /// Paths can be:
    /// - Regular files (an explicit file the include patterns reject is an error)
    /// - Directories (walked recursively)
    /// - Glob patterns (expanded; matching nothing is an error)
    ///
    /// # Errors
    ///
    /// Returns an error if a file cannot be canonicalized or is rejected by the include patterns,
    /// or a glob is malformed or matches nothing, or no file remains after filtering
    /// ([`DiscoveryError::NoYamlFiles`]). Dropping every candidate through the config file's
    /// `ignore` is not an error and yields no files.
    pub fn discover(&self, paths: &[InputPath]) -> Result<Vec<DiscoveredFile>, DiscoveryError> {
        let mut found = Found::default();

        for path in paths {
            match path {
                InputPath::File(file) => {
                    self.discover_file(file, DiscoveryOrigin::DirectPath, &mut found)?;
                }
                InputPath::Dir(dir) => self.discover_directory(dir, &mut found)?,
                InputPath::Glob(pattern) => self.discover_glob(pattern, &mut found)?,
            }
        }

        found.finish(false)
    }

    /// Discover files from stdin (one path per line).
    pub fn discover_from_stdin(&self) -> Result<Vec<DiscoveredFile>, DiscoveryError> {
        self.discover_from_reader(std::io::stdin().lock())
    }

    /// Discover files from any `BufRead` source (for testing).
    ///
    /// # Errors
    ///
    /// Returns an error if a line is overlong (in bytes) or names a path that does not exist, is not a
    /// regular file, or is rejected by the include patterns, or if the reader fails, or if every
    /// listed path is excluded ([`DiscoveryError::NoYamlFiles`]). A list without any path yields
    /// no files and no error.
    pub fn discover_from_reader<R: BufRead>(
        &self,
        reader: R,
    ) -> Result<Vec<DiscoveredFile>, DiscoveryError> {
        let mut found = Found::default();
        let mut count = 0;
        let mut listed = 0_usize;

        for line in reader.lines() {
            let line = line.map_err(|e| DiscoveryError::StdinError { source: e })?;

            count += 1;
            if count > MAX_STDIN_PATHS {
                return Err(DiscoveryError::TooManyPaths {
                    max: MAX_STDIN_PATHS,
                });
            }

            let trimmed = line.trim();

            // Skip empty lines and comments
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }

            listed += 1;
            if trimmed.len() > MAX_LINE_LENGTH {
                return Err(DiscoveryError::StdinLine {
                    line: count,
                    cause: StdinLineCause::TooLong {
                        max: MAX_LINE_LENGTH,
                    },
                });
            }

            self.discover_file(Path::new(trimmed), DiscoveryOrigin::StdinList, &mut found)
                .map_err(|e| DiscoveryError::StdinLine {
                    line: count,
                    cause: e.into(),
                })?;
        }

        found.finish(listed == 0)
    }

    /// Check if a single path should be included.
    #[must_use]
    pub fn should_include(&self, path: &Path) -> bool {
        !self.is_excluded(path) && self.matches_include(path, false)
    }

    fn is_excluded(&self, path: &Path) -> bool {
        self.exclude_matcher
            .is_match(path.strip_prefix(".").unwrap_or(path))
    }

    /// Matches the file name against the include patterns.
    ///
    /// Without `--include`, a config's `yaml-files` replaces the defaults for files found by a
    /// walk or glob, while a file named explicitly also passes the defaults (yamllint lints
    /// explicit files whatever `yaml-files` says).
    fn matches_include(&self, path: &Path, explicit: bool) -> bool {
        let by_name = || {
            path.file_name()
                .is_some_and(|file_name| self.include_matcher.is_match(file_name))
        };
        if !matches!(self.config.include, IncludePatterns::User(_))
            && self.config.markdown.embeds(path)
        {
            return true;
        }
        match (&self.config.include, self.config.file_filter.selects(path)) {
            (IncludePatterns::Default | IncludePatterns::DefaultWithYamllint, Some(selected)) => {
                selected || (explicit && by_name())
            }
            _ => by_name(),
        }
    }

    fn discover_file(
        &self,
        path: &Path,
        origin: DiscoveryOrigin,
        found: &mut Found,
    ) -> Result<(), PathError> {
        if self.is_excluded(path) {
            tracing::debug!("skipped: matches --exclude: {}", DisplayPath::new(path));
            return Ok(());
        }
        let explicit = origin.is_explicit();
        if explicit
            && !path
                .metadata()
                .map_err(|e| classify_io_error(path, e))?
                .is_file()
        {
            return Err(PathError::NotAFile {
                path: path.to_path_buf(),
            });
        }
        let canonicalize = || path.canonicalize().map_err(|e| classify_io_error(path, e));
        let mut ignored_by_config = |canonical: &Path| {
            let ignored = self.config.file_filter.is_ignored(canonical, false);
            if ignored {
                tracing::debug!(
                    "skipped: dropped by config ignore: {}",
                    DisplayPath::new(canonical)
                );
            }
            found.dropped_by_config |= ignored;
            ignored
        };

        // An explicit file that config `ignore` drops is skipped before the include check
        let early = if explicit {
            Some(canonicalize()?)
        } else {
            None
        };
        if early.as_deref().is_some_and(&mut ignored_by_config) {
            return Ok(());
        }
        if !self.matches_include(path, explicit) {
            tracing::debug!(
                "skipped: does not match the include patterns: {}",
                DisplayPath::new(path)
            );
            return if explicit {
                Err(PathError::NotIncluded {
                    path: path.to_path_buf(),
                })
            } else {
                Ok(())
            };
        }

        // Canonicalize for deduplication and config `ignore` matching
        let canonical = if let Some(canonical) = early {
            canonical
        } else {
            let canonical = canonicalize()?;
            if ignored_by_config(&canonical) {
                return Ok(());
            }
            canonical
        };

        found.record(canonical, origin);

        Ok(())
    }

    /// Refuses a walk root that a symlink leads to, unless symlinks are followed.
    fn check_root(&self, root: &Path) -> Result<(), DiscoveryError> {
        if self.config.follow_symlinks {
            return Ok(());
        }
        let cwd = std::env::current_dir().ok();
        let logical = cwd.as_deref().and_then(logical_cwd);
        let cwds: Vec<&Path> = cwd.iter().chain(&logical).map(PathBuf::as_path).collect();
        linked_component(root, &cwds).map_or(Ok(()), |link| {
            Err(DiscoveryError::SymlinkedRoot {
                root: root.to_path_buf(),
                link,
            })
        })
    }

    fn discover_directory(&self, dir: &Path, found: &mut Found) -> Result<(), DiscoveryError> {
        self.check_root(dir)?;
        let mut builder = ignore::WalkBuilder::new(dir);
        builder
            .hidden(false)
            .git_ignore(self.config.respect_gitignore)
            .git_global(self.config.respect_gitignore)
            .git_exclude(self.config.respect_gitignore)
            .follow_links(self.config.follow_symlinks)
            .sort_by_file_name(std::cmp::Ord::cmp);

        if let Some(depth) = self.config.max_depth {
            builder.max_depth(Some(depth));
        }

        let dropped_dir = Arc::new(AtomicBool::new(false));
        let skip_hidden = !self.config.include_hidden;
        let keep_yamllint = self.config.include == IncludePatterns::DefaultWithYamllint;
        let config_ignore = if self.config.file_filter.has_ignore() {
            match dir.canonicalize() {
                Ok(root) => Some((self.config.file_filter.clone(), root)),
                Err(error) => {
                    // Only the early pruning of ignored directories is lost; every file is
                    // still matched against `ignore` by its own canonical path
                    crate::error::stderr_line(format_args!(
                        "Warning: cannot resolve '{}' to prune ignored directories: {error}",
                        DisplayPath::new(dir)
                    ));
                    None
                }
            }
        } else {
            None
        };
        let walk_root = dir.to_owned();
        let dropped = Arc::clone(&dropped_dir);
        builder.filter_entry(move |entry| {
            let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
            if skip_hidden && entry.depth() > 0 && is_skipped_hidden(entry, is_dir, keep_yamllint) {
                tracing::debug!("skipped: hidden entry: {}", DisplayPath::new(entry.path()));
                return false;
            }
            let Some((filter, root)) = &config_ignore else {
                return true;
            };
            let ignored = is_dir
                && entry
                    .path()
                    .strip_prefix(&walk_root)
                    .is_ok_and(|relative| filter.is_ignored(&root.join(relative), true));
            if ignored {
                dropped.store(true, Ordering::Relaxed);
            }
            let pruned = ignored && filter.can_prune();
            if pruned {
                tracing::debug!(
                    "skipped: directory dropped by config ignore: {}",
                    DisplayPath::new(entry.path())
                );
            }
            !pruned
        });

        for entry in builder.build() {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    // Log warning but continue processing
                    crate::error::stderr_line(format_args!(
                        "Warning: failed to read entry: {}",
                        EscapedText(&e.to_string())
                    ));
                    continue;
                }
            };

            if entry.file_type().is_some_and(|ft| ft.is_file()) {
                let path = entry.path();
                if let Err(error) = self.discover_file(path, DiscoveryOrigin::DirectoryWalk, found)
                {
                    warn_skipped(&error);
                }
            }
        }
        found.dropped_by_config |= dropped_dir.load(Ordering::Relaxed);
        Ok(())
    }

    fn discover_glob(&self, pattern: &str, found: &mut Found) -> Result<(), DiscoveryError> {
        self.discover_glob_bounded(pattern, MAX_GLOB_VISITED, found)
    }

    fn discover_glob_bounded(
        &self,
        pattern: &str,
        max_visited: usize,
        found: &mut Found,
    ) -> Result<(), DiscoveryError> {
        let split = GlobSplit::new(pattern);
        let matcher =
            glob::Pattern::new(&split.rest).map_err(|source| DiscoveryError::GlobSyntax {
                pattern: pattern.to_owned(),
                source,
            })?;
        self.check_root(&split.base)?;

        let mut walk = ignore::WalkBuilder::new(&split.base);
        walk.standard_filters(false)
            .follow_links(self.config.follow_symlinks)
            .max_depth(Some(split.max_depth))
            .sort_by_file_name(std::cmp::Ord::cmp);

        let mut visited = 0_usize;
        let mut match_count = 0_usize;
        let mut relative = String::new();
        for entry in walk.build() {
            visited += 1;
            if visited > max_visited {
                crate::error::stderr_line(format_args!(
                    "Warning: glob pattern '{}' visited more than {max_visited} entries, \
                     stopping",
                    EscapedText(pattern)
                ));
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) if is_missing_base(&e) => continue,
                Err(e) => {
                    crate::error::stderr_line(format_args!(
                        "Warning: glob error: {}",
                        EscapedText(&e.to_string())
                    ));
                    continue;
                }
            };
            if entry.depth() == 0 {
                continue;
            }
            if !self.config.follow_symlinks && entry.path_is_symlink() {
                tracing::debug!("skipped: symlink: {}", DisplayPath::new(entry.path()));
                continue;
            }
            if !split.matches(&matcher, entry.path(), &mut relative) {
                continue;
            }

            match_count += 1;
            if match_count > MAX_GLOB_MATCHES {
                crate::error::stderr_line(format_args!(
                    "Warning: glob pattern '{}' exceeded {MAX_GLOB_MATCHES} matches, stopping",
                    EscapedText(pattern)
                ));
                break;
            }
            if entry.file_type().is_some_and(|ft| ft.is_file()) {
                let path = split.display_path(entry.path());
                if let Err(error) = self.discover_file(path, DiscoveryOrigin::GlobExpansion, found)
                {
                    warn_skipped(&error);
                }
            }
        }

        if match_count == 0 {
            return Err(DiscoveryError::GlobNoMatch {
                pattern: pattern.to_owned(),
            });
        }
        Ok(())
    }
}

/// `$PWD`, when it names the current directory through links the user followed to get there.
fn logical_cwd(cwd: &Path) -> Option<PathBuf> {
    let pwd = PathBuf::from(std::env::var_os("PWD")?);
    (pwd.is_absolute() && pwd.canonicalize().is_ok_and(|real| real == cwd)).then_some(pwd)
}

/// The first symlink on the way to `root`, `root` included.
///
/// The leading components `root` shares with the current directory, physical or logical, are
/// trusted: the user is already there. Everything below them counts, as a checkout can put a link
/// anywhere, including one that leads back up. A link directly under the filesystem root is a
/// system alias (`/tmp`, `/var`) and is allowed outside the current directory.
fn linked_component(root: &Path, cwds: &[&Path]) -> Option<PathBuf> {
    let trusted = cwds
        .iter()
        .map(|cwd| {
            root.components()
                .zip(cwd.components())
                .take_while(|(a, b)| a == b)
                .count()
        })
        .max()
        .unwrap_or(0);
    let mut current = PathBuf::new();
    for (index, component) in root.components().enumerate() {
        current.push(component);
        if index < trusted || !matches!(component, Component::Normal(_)) {
            continue;
        }
        let system_alias = trusted <= 1
            && current
                .parent()
                .is_some_and(|parent| parent.has_root() && parent.parent().is_none());
        if !system_alias && current.is_symlink() {
            return Some(current);
        }
    }
    None
}

/// A glob pattern split into the literal directory it starts from and the part to match below it.
struct GlobSplit {
    base: PathBuf,
    /// The base was not typed by the user, so `./` is stripped from reported paths.
    implicit_base: bool,
    rest: String,
    max_depth: usize,
}

impl GlobSplit {
    fn new(pattern: &str) -> Self {
        let mut base = PathBuf::new();
        let mut rest = Vec::new();
        for component in Path::new(pattern).components() {
            let text = component.as_os_str().to_string_lossy();
            if !rest.is_empty() || text.contains(['*', '?', '[']) {
                rest.push(text.into_owned());
            } else {
                base.push(component);
            }
        }
        let implicit_base = base.is_empty();
        if implicit_base {
            base.push(".");
        }
        let max_depth = if rest.iter().any(|c| c.contains("**")) {
            DEFAULT_MAX_DEPTH
        } else {
            rest.len()
        };
        Self {
            base,
            implicit_base,
            rest: rest.join("/"),
            max_depth,
        }
    }

    /// Whether `path` (below the base) matches the pattern; `*` never crosses a separator.
    ///
    /// `relative` is a scratch buffer reused across calls so matching does not allocate per entry.
    fn matches(&self, matcher: &glob::Pattern, path: &Path, relative: &mut String) -> bool {
        const OPTIONS: glob::MatchOptions = glob::MatchOptions {
            case_sensitive: true,
            require_literal_separator: true,
            require_literal_leading_dot: false,
        };
        let Ok(below_base) = path.strip_prefix(&self.base) else {
            return false;
        };
        relative.clear();
        for (index, component) in below_base.components().enumerate() {
            if index > 0 {
                relative.push('/');
            }
            relative.push_str(&component.as_os_str().to_string_lossy());
        }
        matcher.matches_with(relative, OPTIONS)
    }

    fn display_path<'a>(&self, path: &'a Path) -> &'a Path {
        if self.implicit_base {
            path.strip_prefix(".").unwrap_or(path)
        } else {
            path
        }
    }
}

/// The walk root itself does not exist: the pattern matches nothing, as with no matches below it.
fn is_missing_base(error: &ignore::Error) -> bool {
    error.depth() == Some(0)
        && error
            .io_error()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// Reports a file that a walk or glob found but could not use; the run continues without it.
fn warn_skipped(error: &PathError) {
    let message = EscapedText(&error.to_string()).to_string();
    tracing::debug!("skipped during discovery: {message}");
    crate::error::stderr_line(format_args!("Warning: skipped: {message}"));
}

/// Whether a walk entry is a hidden file or directory that the walk skips by default.
///
/// The yamllint config file `.yamllint` is hidden but a lint target, so lint keeps it.
fn is_skipped_hidden(entry: &ignore::DirEntry, is_dir: bool, keep_yamllint: bool) -> bool {
    let name = entry.file_name();
    name.to_string_lossy().starts_with('.')
        && !(keep_yamllint && !is_dir && name == YAMLLINT_FILE_NAME)
}

fn build_globset(patterns: &[String]) -> Result<GlobSet, DiscoveryError> {
    let mut builder = GlobSetBuilder::new();

    for pattern in patterns {
        let glob = GlobBuilder::new(pattern)
            .case_insensitive(true)
            .build()
            .map_err(|e| DiscoveryError::InvalidPattern {
                pattern: pattern.clone(),
                source: e,
            })?;
        builder.add(glob);
    }

    builder.build().map_err(|e| DiscoveryError::InvalidPattern {
        pattern: "<combined>".to_string(),
        source: e,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;
    use std::fs;
    use tempfile::TempDir;

    fn default_config() -> DiscoveryConfig {
        DiscoveryConfig::new()
    }

    fn path_error(err: &DiscoveryError) -> Option<&PathError> {
        match err {
            DiscoveryError::Path(p)
            | DiscoveryError::StdinLine {
                cause: StdinLineCause::Path(p),
                ..
            } => Some(p),
            _ => None,
        }
    }

    fn is_too_long(err: &DiscoveryError) -> bool {
        matches!(
            err,
            DiscoveryError::StdinLine {
                line: 1,
                cause: StdinLineCause::TooLong { .. }
            }
        )
    }

    fn glob_matches(pattern: &str, path: &str) -> bool {
        let split = GlobSplit::new(pattern);
        let matcher = glob::Pattern::new(&split.rest).unwrap();
        let mut buf = String::from("stale");
        split.matches(&matcher, Path::new(path), &mut buf)
    }

    #[test]
    fn test_glob_split_matches_semantics() {
        assert!(glob_matches("dir/*.yaml", "dir/a.yaml"));
        assert!(!glob_matches("dir/*.yaml", "dir/sub/a.yaml"));
        assert!(glob_matches("dir/**/*.yaml", "dir/a/b/c.yaml"));
        assert!(glob_matches("dir/**/*.yaml", "dir/a.yaml"));
        assert!(glob_matches("dir/*/", "dir/sub"));
        assert!(!glob_matches("dir/*.yaml", "other/a.yaml"));
        assert!(glob_matches("*.yaml", "./a.yaml"));
    }

    #[test]
    fn test_glob_split_matches_normalizes_components() {
        assert!(glob_matches("dir/*/*.yaml", "dir//sub///a.yaml"));
        assert!(glob_matches("dir/*.yaml", "dir/a.yaml/"));
        assert!(glob_matches("dir/**", "dir/a/b/"));
    }

    #[test]
    fn test_glob_split_matches_reuses_buffer_without_leaking_state() {
        let split = GlobSplit::new("dir/*.yaml");
        let matcher = glob::Pattern::new(&split.rest).unwrap();
        let mut buf = String::new();
        assert!(split.matches(&matcher, Path::new("dir/a.yaml"), &mut buf));
        assert!(!split.matches(&matcher, Path::new("dir/b.txt"), &mut buf));
        assert!(!split.matches(&matcher, Path::new("elsewhere/a.yaml"), &mut buf));
        assert!(split.matches(&matcher, Path::new("dir/c.yaml"), &mut buf));
    }

    fn input(path: impl Into<PathBuf>) -> InputPath {
        InputPath::resolve(path.into()).unwrap()
    }

    #[test]
    fn test_config_default() {
        let config = DiscoveryConfig::default();
        assert_eq!(config.include, IncludePatterns::Default);
        assert_eq!(config.exclude_patterns, [] as [String; 0]);
        assert_eq!(config.max_depth, Some(100));
        assert!(!config.include_hidden);
        assert!(config.respect_gitignore);
        assert!(!config.follow_symlinks);
    }

    #[test]
    fn test_config_builder() {
        let config = DiscoveryConfig::new()
            .with_include_patterns(vec!["*.yml".to_string()])
            .with_exclude_patterns(vec!["**/vendor/**".to_string()])
            .with_max_depth(Some(5))
            .with_hidden(true)
            .with_gitignore(false)
            .with_follow_symlinks(true);

        assert_eq!(
            config.include,
            IncludePatterns::User(vec!["*.yml".to_string()])
        );
        assert_eq!(config.exclude_patterns, vec!["**/vendor/**"]);
        assert_eq!(config.max_depth, Some(5));
        assert!(config.include_hidden);
        assert!(!config.respect_gitignore);
        assert!(config.follow_symlinks);
    }

    #[test]
    fn test_include_pattern_yaml() {
        let config = default_config();
        let discovery = FileDiscovery::new(config).unwrap();

        assert!(discovery.should_include(Path::new("test.yaml")));
        assert!(discovery.should_include(Path::new("/path/to/test.yaml")));
    }

    #[test]
    fn test_include_pattern_yml() {
        let config = default_config();
        let discovery = FileDiscovery::new(config).unwrap();

        assert!(discovery.should_include(Path::new("test.yml")));
        assert!(discovery.should_include(Path::new("/path/to/test.yml")));
    }

    #[test]
    fn test_exclude_pattern() {
        let config = default_config().with_exclude_patterns(vec!["**/vendor/**".to_string()]);
        let discovery = FileDiscovery::new(config).unwrap();

        assert!(!discovery.should_include(Path::new("vendor/test.yaml")));
        assert!(!discovery.should_include(Path::new("path/vendor/test.yaml")));
        assert!(discovery.should_include(Path::new("test.yaml")));
    }

    #[test]
    fn test_exclude_vendor() {
        let config = default_config().with_exclude_patterns(vec!["**/vendor/**".to_string()]);
        let discovery = FileDiscovery::new(config).unwrap();

        assert!(!discovery.should_include(Path::new("vendor/lib/config.yaml")));
        assert!(discovery.should_include(Path::new("src/config.yaml")));
    }

    #[test]
    fn test_discover_single_file() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("test.yaml");
        fs::write(&file, "key: value").unwrap();

        let config = default_config();
        let discovery = FileDiscovery::new(config).unwrap();
        let files = discovery.discover(&[input(&file)]).unwrap();

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].origin, DiscoveryOrigin::DirectPath);
    }

    #[test]
    fn test_discover_directory() {
        let temp = TempDir::new().unwrap();
        fs::write(temp.path().join("root.yaml"), "a: 1").unwrap();
        fs::create_dir(temp.path().join("subdir")).unwrap();
        fs::write(temp.path().join("subdir/nested.yaml"), "b: 2").unwrap();
        fs::write(temp.path().join("subdir/skip.txt"), "c: 3").unwrap();

        let config = default_config();
        let discovery = FileDiscovery::new(config).unwrap();
        let files = discovery.discover(&[input(temp.path())]).unwrap();

        assert_eq!(files.len(), 2);
        assert!(
            files
                .iter()
                .all(|f| f.origin == DiscoveryOrigin::DirectoryWalk)
        );
    }

    #[test]
    fn test_discover_glob() {
        let temp = TempDir::new().unwrap();
        fs::write(temp.path().join("config.yaml"), "a: 1").unwrap();
        fs::write(temp.path().join("data.yml"), "b: 2").unwrap();
        fs::write(temp.path().join("readme.md"), "# README").unwrap();

        let pattern = format!("{}/*.yaml", temp.path().display());
        let config = default_config();
        let discovery = FileDiscovery::new(config).unwrap();
        let files = discovery.discover(&[input(pattern)]).unwrap();

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].origin, DiscoveryOrigin::GlobExpansion);
    }

    #[test]
    fn test_discover_mixed_paths() {
        let temp = TempDir::new().unwrap();

        // Direct file
        let file = temp.path().join("direct.yaml");
        fs::write(&file, "a: 1").unwrap();

        // Directory
        let dir = temp.path().join("dir");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("in_dir.yaml"), "b: 2").unwrap();

        let config = default_config();
        let discovery = FileDiscovery::new(config).unwrap();
        let files = discovery.discover(&[input(file), input(dir)]).unwrap();

        assert_eq!(files.len(), 2);
        assert!(
            files
                .iter()
                .any(|f| f.origin == DiscoveryOrigin::DirectPath)
        );
        assert!(
            files
                .iter()
                .any(|f| f.origin == DiscoveryOrigin::DirectoryWalk)
        );
    }

    #[test]
    fn test_hidden_files_excluded() {
        let temp = TempDir::new().unwrap();
        fs::write(temp.path().join(".hidden.yaml"), "a: 1").unwrap();
        fs::write(temp.path().join("visible.yaml"), "b: 2").unwrap();

        let config = default_config(); // include_hidden = false
        let discovery = FileDiscovery::new(config).unwrap();
        let files = discovery.discover(&[input(temp.path())]).unwrap();

        assert_eq!(files.len(), 1);
        assert!(files[0].path.ends_with("visible.yaml"));
    }

    #[test]
    fn test_yamllint_file_is_a_lint_default_target_but_other_hidden_entries_are_not() {
        let temp = TempDir::new().unwrap();
        fs::write(temp.path().join(".yamllint"), "rules: {}").unwrap();
        fs::write(temp.path().join(".other"), "a: 1").unwrap();
        fs::create_dir(temp.path().join(".hidden")).unwrap();
        fs::write(temp.path().join(".hidden").join(".yamllint"), "rules: {}").unwrap();
        fs::write(temp.path().join(".hidden").join("a.yaml"), "a: 1").unwrap();

        let mut config = default_config();
        config.include = IncludePatterns::DefaultWithYamllint;
        let files = FileDiscovery::new(config)
            .unwrap()
            .discover(&[input(temp.path())])
            .unwrap();

        assert_eq!(files.len(), 1);
        assert!(files[0].path.ends_with(".yamllint"));

        let plain = FileDiscovery::new(default_config())
            .unwrap()
            .discover(&[input(temp.path())]);
        assert_matches!(plain, Err(DiscoveryError::NoYamlFiles));
    }

    #[test]
    fn test_yamllint_file_is_not_selected_by_a_user_include() {
        let temp = TempDir::new().unwrap();
        fs::write(temp.path().join(".yamllint"), "rules: {}").unwrap();
        fs::write(temp.path().join("a.yml"), "a: 1").unwrap();

        let config = default_config().with_include_patterns(vec!["*.yml".to_string()]);
        let files = FileDiscovery::new(config)
            .unwrap()
            .discover(&[input(temp.path())])
            .unwrap();

        assert_eq!(files.len(), 1);
        assert!(files[0].path.ends_with("a.yml"));
    }

    #[test]
    fn test_hidden_files_included() {
        let temp = TempDir::new().unwrap();
        fs::write(temp.path().join(".hidden.yaml"), "a: 1").unwrap();
        fs::write(temp.path().join("visible.yaml"), "b: 2").unwrap();

        let config = default_config().with_hidden(true);
        let discovery = FileDiscovery::new(config).unwrap();
        let files = discovery.discover(&[input(temp.path())]).unwrap();

        assert_eq!(files.len(), 2);
    }

    #[test]
    fn test_gitignore_respected() {
        // Skip if git is not available
        if std::process::Command::new("git")
            .args(["--version"])
            .output()
            .is_err()
        {
            eprintln!("Skipping test_gitignore_respected: git not available");
            return;
        }

        let temp = TempDir::new().unwrap();

        // Initialize a git repo - required for ignore crate to respect .gitignore
        std::process::Command::new("git")
            .args(["init"])
            .current_dir(temp.path())
            .output()
            .unwrap();

        fs::write(temp.path().join(".gitignore"), "ignored.yaml\n").unwrap();
        fs::write(temp.path().join("ignored.yaml"), "a: 1").unwrap();
        fs::write(temp.path().join("included.yaml"), "b: 2").unwrap();

        let config = default_config(); // respect_gitignore = true
        let discovery = FileDiscovery::new(config).unwrap();
        let files = discovery.discover(&[input(temp.path())]).unwrap();

        // Only included.yaml should be found (ignored.yaml is gitignored)
        assert_eq!(files.len(), 1);
        assert!(files[0].path.ends_with("included.yaml"));
    }

    #[test]
    fn test_max_depth() {
        let temp = TempDir::new().unwrap();
        fs::write(temp.path().join("root.yaml"), "a: 1").unwrap();

        let level1 = temp.path().join("level1");
        fs::create_dir(&level1).unwrap();
        fs::write(level1.join("l1.yaml"), "b: 2").unwrap();

        let level2 = level1.join("level2");
        fs::create_dir(&level2).unwrap();
        fs::write(level2.join("l2.yaml"), "c: 3").unwrap();

        // max_depth = 1 should only find root.yaml
        let config = default_config().with_max_depth(Some(1));
        let discovery = FileDiscovery::new(config).unwrap();
        let files = discovery.discover(&[input(temp.path())]).unwrap();

        assert_eq!(files.len(), 1);
        assert!(files[0].path.ends_with("root.yaml"));
    }

    #[test]
    fn test_deduplication() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("test.yaml");
        fs::write(&file, "key: value").unwrap();

        let config = default_config();
        let discovery = FileDiscovery::new(config).unwrap();

        // Provide the same file twice
        let files = discovery.discover(&[input(&file), input(&file)]).unwrap();

        // Should only be discovered once
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn test_invalid_pattern_error() {
        let config = default_config().with_include_patterns(vec!["[invalid".to_string()]);

        let result = FileDiscovery::new(config);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("invalid glob pattern")
        );
    }

    #[test]
    fn test_discover_from_reader_valid_paths() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("test.yaml");
        fs::write(&file, "key: value").unwrap();

        let input = format!("{}\n", file.display());
        let reader = std::io::Cursor::new(input);

        let config = default_config();
        let discovery = FileDiscovery::new(config).unwrap();
        let files = discovery.discover_from_reader(reader).unwrap();

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].origin, DiscoveryOrigin::StdinList);
    }

    #[test]
    fn test_discover_from_reader_comments_and_empty_lines() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("test.yaml");
        fs::write(&file, "key: value").unwrap();

        let input = format!("# comment\n\n{}\n# another comment\n", file.display());
        let reader = std::io::Cursor::new(input);

        let config = default_config();
        let discovery = FileDiscovery::new(config).unwrap();
        let files = discovery.discover_from_reader(reader).unwrap();

        assert_eq!(files.len(), 1);
    }

    #[test]
    fn test_discover_from_reader_too_many_paths() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("test.yaml");
        fs::write(&file, "key: value").unwrap();

        let mut input = String::new();
        for _ in 0..=MAX_STDIN_PATHS {
            use std::fmt::Write;
            writeln!(&mut input, "{}", file.display()).unwrap();
        }
        let reader = std::io::Cursor::new(input);

        let config = default_config();
        let discovery = FileDiscovery::new(config).unwrap();
        let result = discovery.discover_from_reader(reader);

        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(err.to_string().contains("exceeded maximum"));
    }

    #[test]
    fn test_discover_from_reader_long_line_errors() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("test.yaml");
        fs::write(&file, "key: value").unwrap();

        let long_line = "x".repeat(MAX_LINE_LENGTH + 1);
        let input = format!("{}\n{}\n", long_line, file.display());
        let reader = std::io::Cursor::new(input);

        let config = default_config();
        let discovery = FileDiscovery::new(config).unwrap();
        let err = discovery.discover_from_reader(reader).unwrap_err();

        assert!(is_too_long(&err));
    }

    #[test]
    fn test_stdin_line_length_boundary_is_bytes() {
        let discovery = FileDiscovery::new(default_config()).unwrap();
        let at_limit = "x".repeat(MAX_LINE_LENGTH);
        let err = discovery
            .discover_from_reader(format!("{at_limit}\n").as_bytes())
            .unwrap_err();
        assert_matches!(
            path_error(&err),
            Some(PathError::IoError { .. } | PathError::PathNotFound { .. })
        );

        let over = "x".repeat(MAX_LINE_LENGTH + 1);
        let err = discovery
            .discover_from_reader(format!("{over}\n").as_bytes())
            .unwrap_err();
        assert!(is_too_long(&err));

        let multibyte = "é".repeat(MAX_LINE_LENGTH / 2 + 1);
        let err = discovery
            .discover_from_reader(format!("{multibyte}\n").as_bytes())
            .unwrap_err();
        assert!(is_too_long(&err));
    }

    #[test]
    fn test_stdin_long_comment_and_blank_lines_are_skipped() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("a.yaml");
        fs::write(&file, "a: 1\n").unwrap();
        let discovery = FileDiscovery::new(default_config()).unwrap();
        let list = format!(
            "#{}\r\n\r\n   \r\n{}\r\n",
            "c".repeat(MAX_LINE_LENGTH * 2),
            file.display()
        );

        let files = discovery.discover_from_reader(list.as_bytes()).unwrap();
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn test_stdin_excluded_directory_and_file_leave_no_files() {
        let temp = TempDir::new().unwrap();
        let vendor = temp.path().join("vendor");
        fs::create_dir(&vendor).unwrap();
        let text = temp.path().join("notes.txt");
        fs::write(&text, "x\n").unwrap();
        let config =
            default_config().with_exclude_patterns(vec!["**/vendor".into(), "**/*.txt".into()]);
        let discovery = FileDiscovery::new(config).unwrap();
        let list = format!("{}\n{}\n", vendor.display(), text.display());

        let err = discovery.discover_from_reader(list.as_bytes()).unwrap_err();
        assert_matches!(err, DiscoveryError::NoYamlFiles);
    }

    #[test]
    fn test_explicit_excluded_non_yaml_file_leaves_no_files() {
        let temp = TempDir::new().unwrap();
        let text = temp.path().join("notes.txt");
        fs::write(&text, "x\n").unwrap();
        let config = default_config().with_exclude_patterns(vec!["**/*.txt".into()]);
        let discovery = FileDiscovery::new(config).unwrap();

        let err = discovery.discover(&[input(&text)]).unwrap_err();
        assert_matches!(err, DiscoveryError::NoYamlFiles);
    }

    #[cfg(unix)]
    #[test]
    fn test_symlink_with_non_yaml_name_is_rejected() {
        let temp = TempDir::new().unwrap();
        let target = temp.path().join("real.yaml");
        fs::write(&target, "a: 1\n").unwrap();
        let link = temp.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let discovery = FileDiscovery::new(default_config()).unwrap();

        let err = discovery.discover(&[input(&link)]).unwrap_err();
        assert_matches!(path_error(&err), Some(PathError::NotIncluded { .. }));
    }

    #[test]
    fn test_bracket_and_star_pattern_is_a_glob() {
        let temp = TempDir::new().unwrap();
        let pattern = temp.path().join("m[1]*.yaml").display().to_string();
        assert_eq!(
            InputPath::resolve(PathBuf::from(&pattern)).unwrap(),
            InputPath::Glob(pattern)
        );
    }

    #[test]
    fn test_stdin_directory_line_errors() {
        let temp = TempDir::new().unwrap();
        let discovery = FileDiscovery::new(default_config()).unwrap();
        let list = format!("{}\n", temp.path().display());

        let err = discovery.discover_from_reader(list.as_bytes()).unwrap_err();
        assert_matches!(path_error(&err), Some(PathError::NotAFile { .. }));
    }

    #[test]
    fn test_stdin_non_yaml_line_errors() {
        let temp = TempDir::new().unwrap();
        let text = temp.path().join("notes.txt");
        fs::write(&text, "a: 1\n").unwrap();
        let discovery = FileDiscovery::new(default_config()).unwrap();
        let list = format!("{}\n", text.display());

        let err = discovery.discover_from_reader(list.as_bytes()).unwrap_err();
        assert_matches!(err, DiscoveryError::StdinLine { line: 1, .. });
        assert_matches!(path_error(&err), Some(PathError::NotIncluded { .. }));
    }

    #[test]
    fn test_explicit_non_yaml_file_errors_but_glob_filters() {
        let temp = TempDir::new().unwrap();
        let text = temp.path().join("notes.txt");
        fs::write(&text, "a: 1\n").unwrap();
        let discovery = FileDiscovery::new(default_config()).unwrap();

        let err = discovery.discover(&[input(&text)]).unwrap_err();
        assert_matches!(path_error(&err), Some(PathError::NotIncluded { .. }));

        let glob = InputPath::Glob(temp.path().join("*.txt").display().to_string());
        let err = discovery.discover(&[glob]).unwrap_err();
        assert_matches!(err, DiscoveryError::NoYamlFiles);
    }

    #[test]
    fn test_bracket_only_missing_path_is_not_a_glob() {
        let temp = TempDir::new().unwrap();
        fs::write(temp.path().join("m1.yaml"), "a: 1\n").unwrap();

        let err = InputPath::resolve(temp.path().join("m[1].yaml")).unwrap_err();
        assert_matches!(path_error(&err), Some(PathError::PathNotFound { .. }));

        let existing = temp.path().join("m[2].yaml");
        fs::write(&existing, "a: 1\n").unwrap();
        assert_eq!(
            InputPath::resolve(existing.clone()).unwrap(),
            InputPath::File(existing)
        );
    }

    #[test]
    fn test_resolve_file_dir_glob() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("a.yaml");
        fs::write(&file, "a: 1").unwrap();

        assert_eq!(
            InputPath::resolve(file.clone()).unwrap(),
            InputPath::File(file)
        );
        assert_eq!(
            InputPath::resolve(temp.path().to_path_buf()).unwrap(),
            InputPath::Dir(temp.path().to_path_buf())
        );
        let pattern = format!("{}/*.yaml", temp.path().display());
        assert_eq!(
            InputPath::resolve(PathBuf::from(&pattern)).unwrap(),
            InputPath::Glob(pattern)
        );
    }

    #[test]
    fn test_is_glob_candidate() {
        use std::io::ErrorKind;
        assert!(is_glob_candidate(ErrorKind::NotFound, "dir/*.yaml"));
        assert!(is_glob_candidate(ErrorKind::InvalidFilename, "dir/*.yaml"));
        assert!(!is_glob_candidate(ErrorKind::InvalidFilename, "dir/a.yaml"));
        assert!(!is_glob_candidate(
            ErrorKind::PermissionDenied,
            "dir/*.yaml"
        ));
    }

    #[test]
    fn test_resolve_missing_path_errors() {
        let temp = TempDir::new().unwrap();
        let err = InputPath::resolve(temp.path().join("nonexist.yaml")).unwrap_err();
        assert_matches!(path_error(&err), Some(PathError::PathNotFound { .. }));
        assert!(err.to_string().contains("path does not exist"));
    }

    #[cfg(unix)]
    #[test]
    fn test_resolve_broken_symlink_errors() {
        let temp = TempDir::new().unwrap();
        let link = temp.path().join("link.yaml");
        std::os::unix::fs::symlink(temp.path().join("gone.yaml"), &link).unwrap();
        let err = InputPath::resolve(link).unwrap_err();
        assert_matches!(path_error(&err), Some(PathError::BrokenSymlink { .. }));
    }

    #[test]
    fn test_permission_denied_continues() {
        // Testing permission errors requires platform-specific setup
        // This is better suited for integration tests
    }

    #[test]
    fn test_zero_match_glob_errors() {
        let temp = TempDir::new().unwrap();
        let discovery = FileDiscovery::new(default_config()).unwrap();
        let pattern = temp.path().join("nomatch*.yaml");

        let err = discovery.discover(&[input(pattern)]).unwrap_err();
        assert_matches!(err, DiscoveryError::GlobNoMatch { .. });
    }

    #[test]
    fn test_glob_stops_after_the_visit_cap() {
        let temp = TempDir::new().unwrap();
        for i in 0..20 {
            write(temp.path(), &format!("f{i:02}.yaml"));
        }
        let pattern = temp.path().join("*.yaml").display().to_string();
        let discovery = FileDiscovery::new(default_config()).unwrap();

        let mut found = Found::default();
        discovery
            .discover_glob_bounded(&pattern, 6, &mut found)
            .unwrap();
        assert_eq!(found.files.len(), 5);

        let mut all = Found::default();
        discovery
            .discover_glob_bounded(&pattern, 100, &mut all)
            .unwrap();
        assert_eq!(all.files.len(), 20);
    }

    #[test]
    fn test_malformed_glob_errors() {
        let discovery = FileDiscovery::new(default_config()).unwrap();
        let err = discovery
            .discover(&[InputPath::Glob("[".to_owned())])
            .unwrap_err();
        assert_matches!(err, DiscoveryError::GlobSyntax { .. });
    }

    #[test]
    fn test_stdin_missing_line_errors() {
        let temp = TempDir::new().unwrap();
        let clean = temp.path().join("clean.yaml");
        fs::write(&clean, "a: 1\n").unwrap();
        let discovery = FileDiscovery::new(default_config()).unwrap();
        let list = format!(
            "{}\n{}\n",
            temp.path().join("gone.yaml").display(),
            clean.display()
        );

        let err = discovery.discover_from_reader(list.as_bytes()).unwrap_err();
        assert_matches!(path_error(&err), Some(PathError::PathNotFound { .. }));
    }

    fn write(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, "a: 1\n").unwrap();
        path
    }

    fn with_exclude(pattern: &str) -> FileDiscovery {
        FileDiscovery::new(default_config().with_exclude_patterns(vec![pattern.to_string()]))
            .unwrap()
    }

    #[test]
    fn test_include_is_case_insensitive() {
        let temp = TempDir::new().unwrap();
        write(temp.path(), "UP.YAML");
        write(temp.path(), "Mixed.Yml");
        let discovery = FileDiscovery::new(default_config()).unwrap();

        let files = discovery.discover(&[input(temp.path())]).unwrap();
        assert_eq!(files.len(), 2);
    }

    #[test]
    fn test_explicit_uppercase_extension_is_accepted() {
        let temp = TempDir::new().unwrap();
        let upper = write(temp.path(), "UP.YAML");
        let discovery = FileDiscovery::new(default_config()).unwrap();

        let files = discovery.discover(&[input(upper)]).unwrap();
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn test_user_include_is_case_insensitive() {
        let temp = TempDir::new().unwrap();
        write(temp.path(), "a.TXT");
        let config = default_config().with_include_patterns(vec!["*.txt".to_string()]);
        let discovery = FileDiscovery::new(config).unwrap();

        assert_eq!(discovery.discover(&[input(temp.path())]).unwrap().len(), 1);
    }

    #[test]
    fn test_exclude_is_case_insensitive() {
        let temp = TempDir::new().unwrap();
        write(temp.path(), "A.yaml");
        let keep = write(temp.path(), "keep.yaml");
        let discovery = with_exclude("**/a.yaml");

        let files = discovery.discover(&[input(temp.path())]).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, keep.canonicalize().unwrap());
    }

    #[test]
    fn test_exclude_matches_dot_slash_path() {
        let discovery = with_exclude("notes.txt");

        assert!(discovery.is_excluded(Path::new("./notes.txt")));
        assert!(discovery.is_excluded(Path::new("notes.txt")));
    }

    #[test]
    fn test_non_yaml_glob_errors() {
        let temp = TempDir::new().unwrap();
        write(temp.path(), "notes.txt");
        let discovery = FileDiscovery::new(default_config()).unwrap();
        let pattern = temp.path().join("notes*");

        let err = discovery.discover(&[input(pattern)]).unwrap_err();
        assert_matches!(err, DiscoveryError::NoYamlFiles);
    }

    #[test]
    fn test_non_yaml_directory_errors() {
        let temp = TempDir::new().unwrap();
        write(temp.path(), "notes.txt");
        let discovery = FileDiscovery::new(default_config()).unwrap();

        let err = discovery.discover(&[input(temp.path())]).unwrap_err();
        assert_matches!(err, DiscoveryError::NoYamlFiles);
    }

    #[test]
    fn test_empty_directory_errors() {
        let temp = TempDir::new().unwrap();
        let discovery = FileDiscovery::new(default_config()).unwrap();

        let err = discovery.discover(&[input(temp.path())]).unwrap_err();
        assert_matches!(err, DiscoveryError::NoYamlFiles);
    }

    #[test]
    fn test_all_excluded_errors() {
        let temp = TempDir::new().unwrap();
        write(temp.path(), "a.yaml");
        let discovery = with_exclude("*.yaml");

        let err = discovery.discover(&[input(temp.path())]).unwrap_err();
        assert_matches!(err, DiscoveryError::NoYamlFiles);
    }

    #[test]
    fn test_empty_input_among_files_is_not_an_error() {
        let temp = TempDir::new().unwrap();
        let empty = temp.path().join("empty");
        fs::create_dir(&empty).unwrap();
        let file = write(temp.path(), "a.yaml");
        let discovery = FileDiscovery::new(default_config()).unwrap();

        let files = discovery.discover(&[input(empty), input(file)]).unwrap();
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn test_stdin_without_paths_is_empty_ok() {
        let discovery = FileDiscovery::new(default_config()).unwrap();

        assert!(discovery.discover_from_reader(&b""[..]).unwrap().is_empty());
        assert!(
            discovery
                .discover_from_reader(&b"# only a comment\n\n"[..])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn an_explicit_sighting_upgrades_a_file_found_by_a_walk_in_either_order() {
        use DiscoveryOrigin::{DirectPath, DirectoryWalk, GlobExpansion, StdinList};

        for (first, second, expected) in [
            (DirectoryWalk, DirectPath, DirectPath),
            (DirectPath, DirectoryWalk, DirectPath),
            (GlobExpansion, StdinList, StdinList),
            (DirectoryWalk, GlobExpansion, DirectoryWalk),
            (DirectPath, StdinList, DirectPath),
        ] {
            let mut found = Found::default();
            let path = PathBuf::from("/x/a.yaml");
            found.record(path.clone(), first);
            found.record(path, second);
            assert_eq!(found.files.len(), 1);
            assert_eq!(found.files[0].origin, expected, "{first:?} then {second:?}");
        }
    }

    #[test]
    fn only_named_origins_are_explicit() {
        assert!(DiscoveryOrigin::DirectPath.is_explicit());
        assert!(DiscoveryOrigin::StdinList.is_explicit());
        assert!(!DiscoveryOrigin::DirectoryWalk.is_explicit());
        assert!(!DiscoveryOrigin::GlobExpansion.is_explicit());
    }
}
