//! The `schema` rule: validation of documents against a JSON Schema.
//!
//! Not a member of the built-in rule table, so the bindings never offer it. It reports nothing
//! unless [`LintConfig::schema`](crate::LintConfig::schema) holds a loaded [`Schema`].

mod cost;
mod patterns;

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fast_yaml_core::events::{Event, EventItem};
use fast_yaml_core::fs::DisplayPath;
use fast_yaml_core::limits::{ParseLimits, StreamBudget};
use fast_yaml_core::{NormalizedInput, Parser, Value, resolve_scalar, value_to_json};
use jsonschema::error::ValidationErrorKind;
use jsonschema::paths::LocationSegment;
use jsonschema::{PatternOptions, Retrieve, Uri, ValidationError, Validator};
use serde_json::Value as Json;

use crate::config::{CustomRuleCode, RuleConfigError};
use crate::echo::{MESSAGE_LIMIT, echo, echo_display};
use crate::rules::schema::patterns::PatternBudget;
use crate::rules::{LintRule, RuleId, SourceRule};
use crate::scan::lint_load_options;
use crate::source::offset::ByteRange;
use crate::{DiagnosticSink, Finding, LintConfig, LintContext, OneBased, Severity};

/// Largest schema file read, the root one and each referenced one.
const MAX_SCHEMA_BYTES: u64 = 4 << 20;
/// Most subschema applications one file may need against a confined schema.
const MAX_FILE_APPLICATIONS: usize = 50_000_000;
/// Most bytes of strings and keys that the patterns of a confined schema may scan in one file. A
/// pattern the engine can search at a bounded rate costs a fixed time per byte; the patterns that
/// cannot are refused when the schema is loaded.
const MAX_FILE_PATTERN_BYTES: usize = 512 << 20;
/// Most applications of an invalid file whose violations are listed: unlike a mere validity
/// check, listing keeps an error, hundreds of bytes, for nearly every failed application, and
/// takes time for each.
const MAX_REPORTED_APPLICATIONS: usize = 2_000_000;
/// jsonschema keeps a copy of the instance, path and pattern per failed combinator branch.
const MAX_LISTED_BYTES: usize = 1 << 30;
/// Memory of one copied value beyond its text.
const NODE_BYTES: usize = 64;
/// Memory of one kept error beyond what it copies. Measured on jsonschema 0.65 (the
/// `ValidationError` and its location allocations); measure again when it is bumped.
const ERROR_BYTES: usize = 512;
const REGEX_BACKTRACK_LIMIT: usize = 1_000_000;

/// Why a JSON Schema could not be loaded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SchemaError {
    /// The schema file cannot be read, is not a regular file or exceeds 4 MiB.
    #[error("cannot read schema '{}': {source}", DisplayPath::new(.path))]
    Read {
        /// The schema file.
        path: PathBuf,
        /// What failed.
        #[source]
        source: std::io::Error,
    },
    /// The schema file is outside the directory it is confined to, after symlinks are followed.
    #[error(
        "schema '{}' is outside '{}', the directory of the discovered config file; pass --config or --schema to use it",
        DisplayPath::new(.path),
        DisplayPath::new(.dir)
    )]
    Outside {
        /// The schema file as named.
        path: PathBuf,
        /// The directory it must be in.
        dir: PathBuf,
    },
    /// The schema of a confined file could make validation take too long.
    #[error(
        "schema '{}' of a discovered config file is refused: {reason}; pass --config or --schema to use it",
        DisplayPath::new(.path)
    )]
    Costly {
        /// The schema file.
        path: PathBuf,
        /// What is too costly or cannot be checked.
        reason: String,
    },
    /// The schema file is not JSON.
    #[error("schema '{}' is not valid JSON: {source}", DisplayPath::new(.path))]
    Json {
        /// The schema file.
        path: PathBuf,
        /// What failed.
        #[source]
        source: serde_json::Error,
    },
    /// The schema does not compile, including a `$ref` that is refused.
    #[error("invalid schema '{}': {message}", DisplayPath::new(.path))]
    Compile {
        /// The schema file.
        path: PathBuf,
        /// What the compiler reported.
        message: String,
    },
}

/// A schema file and where it is allowed to be.
///
/// The schema named by a config file that was found, not chosen, is confined to the directory
/// of that file, so that a checked-out project cannot make the linter read, and quote in its
/// diagnostics, other files of the machine. Its patterns are matched by a linear-time engine,
/// so that it cannot stall the linter either; look-around and backreferences are refused. So
/// are `$dynamicRef`, `$recursiveRef`, and a schema whose `$ref`s and combinators can apply
/// more than 10 000 subschemas to one value, as a branching recursion does. Each value is charged
/// with what the schemas that can apply at its path cost. A file whose values would together need
/// more than 50 000 000 applications is reported instead of validated, and so is one that does not
/// match its schema and needs more than 2 000 000, or has a document whose errors could hold more
/// than 1 GiB. A file whose strings and keys the patterns would scan for more than 512 MiB in all is
/// reported as well (256 MiB if the file does not match its schema, as listing the errors scans it
/// again), and a schema whose patterns would need more than 512 MiB to compile and match,
/// or a pattern that no bounded state machine can search, is refused at load, the files it
/// references included.
///
/// # Examples
///
/// ```no_run
/// use fast_yaml_linter::SchemaFile;
///
/// let file = SchemaFile::new("project/schema.json").confined_to("project");
/// let schema = file.load()?;
/// # Ok::<(), fast_yaml_linter::SchemaError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaFile {
    path: PathBuf,
    within: Option<PathBuf>,
}

impl SchemaFile {
    /// A schema file that may be anywhere.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            within: None,
        }
    }

    /// Requires the file to be inside `dir` once symlinks are followed.
    #[must_use]
    pub fn confined_to(mut self, dir: impl Into<PathBuf>) -> Self {
        self.within = Some(dir.into());
        self
    }

    /// The path as named.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads and compiles the schema.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError`] as [`Schema::load`] does, and [`SchemaError::Outside`] when the
    /// file is not where it is confined to.
    pub fn load(&self) -> Result<Schema, SchemaError> {
        Schema::load_within(&self.path, self.within.as_deref())
    }
}

/// A compiled JSON Schema.
///
/// A `$ref` is resolved only to files inside the directory of the schema, after symlinks are
/// followed; every other scheme is refused, so loading a schema never reaches the network or
/// the rest of the file system.
pub struct Schema {
    validator: Validator,
    /// Set for a confined schema only, whose work per file is budgeted.
    cost: Option<cost::CostModel>,
}

impl fmt::Debug for Schema {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Schema")
    }
}

impl Schema {
    /// Reads and compiles the schema file at `path`.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError`] when the file cannot be read, is not JSON or is not a schema
    /// that compiles.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    /// use std::sync::Arc;
    /// use fast_yaml_linter::{LintConfig, Linter, Schema};
    ///
    /// let schema = Schema::load(Path::new("schema.json"))?;
    /// let linter = Linter::with_config(LintConfig::new().with_schema(Arc::new(schema)));
    /// let diagnostics = linter.lint("port: nope\n")?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn load(path: &Path) -> Result<Self, SchemaError> {
        Self::load_within(path, None)
    }

    fn load_within(path: &Path, within: Option<&Path>) -> Result<Self, SchemaError> {
        Self::load_with(path, within, PatternBudget::default())
    }

    /// Loads with `budget` for the patterns, which a confined schema is charged against.
    fn load_with(
        path: &Path,
        within: Option<&Path>,
        budget: PatternBudget,
    ) -> Result<Self, SchemaError> {
        let read_error = |source| SchemaError::Read {
            path: path.to_owned(),
            source,
        };
        let canonical = path.canonicalize().map_err(read_error)?;
        if let Some(dir) = within
            && !canonical.starts_with(dir.canonicalize().map_err(read_error)?)
        {
            return Err(SchemaError::Outside {
                path: path.to_owned(),
                dir: dir.to_owned(),
            });
        }
        let text = read_bounded(&canonical).map_err(read_error)?;
        let schema: Json = serde_json::from_slice(&text).map_err(|source| SchemaError::Json {
            path: path.to_owned(),
            source,
        })?;
        let root = canonical.parent().map_or_default(Path::to_owned);
        let uri = file_uri(&canonical);
        let costly = |reason: String| SchemaError::Costly {
            path: path.to_owned(),
            reason,
        };
        let patterns = within.is_some().then_some(budget);
        if let Some(budget) = &patterns {
            budget.charge(&schema).map_err(&costly)?;
        }
        let options = jsonschema::options()
            .with_base_uri(uri.clone())
            .with_retriever(Sandbox {
                root: root.clone(),
                patterns: patterns.clone(),
            });
        // Backtracking is bounded per match only, which strings times patterns multiplies
        let options = if within.is_some() {
            options.with_pattern_options(
                PatternOptions::regex()
                    .size_limit(patterns::ENGINE_BYTES)
                    .dfa_size_limit(patterns::CACHE_BYTES),
            )
        } else {
            options.with_pattern_options(
                PatternOptions::fancy_regex().backtrack_limit(REGEX_BACKTRACK_LIMIT),
            )
        };
        let validator = options.build(&schema).map_err(|error| {
            if let Some(reason) = patterns.as_ref().and_then(PatternBudget::refusal) {
                return costly(reason);
            }
            let mut message = compile_message(&schema, &error);
            if within.is_some() && message.contains("regex") {
                message.push_str(
                    " (a discovered config's schema may not use look-around or backreferences; \
                     pass --config or --schema)",
                );
            }
            SchemaError::Compile {
                path: path.to_owned(),
                message,
            }
        })?;
        let cost = within
            .is_some()
            .then(|| {
                cost::check(
                    &schema,
                    &uri,
                    Sandbox {
                        root,
                        patterns: None,
                    },
                )
            })
            .transpose()
            .map_err(|refusal| costly(echo_display(&refusal, 4 * MESSAGE_LIMIT)))?;
        Ok(Self { validator, cost })
    }
}

/// A root `$id` with another scheme is what relative references resolve against, so a refusal
/// names it.
fn compile_message(schema: &Json, message: &dyn fmt::Display) -> String {
    let message = echo_display(message, 4 * MESSAGE_LIMIT);
    match schema.get("$id").and_then(Json::as_str) {
        Some(id) if id.contains(':') && !id.starts_with("file:") => format!(
            "{message} (relative references resolve against the schema's $id '{}')",
            echo(id, MESSAGE_LIMIT)
        ),
        _ => message,
    }
}

fn read_bounded(path: &Path) -> std::io::Result<Vec<u8>> {
    let refuse = |reason| std::io::Error::new(std::io::ErrorKind::InvalidInput, reason);
    if !fs::metadata(path)?.is_file() {
        return Err(refuse("not a regular file"));
    }
    let mut text = Vec::new();
    File::open(path)?
        .take(MAX_SCHEMA_BYTES + 1)
        .read_to_end(&mut text)?;
    if text.len() as u64 > MAX_SCHEMA_BYTES {
        return Err(refuse("larger than 4 MiB"));
    }
    Ok(text)
}

/// The `file://` URI of an absolute path.
fn file_uri(path: &Path) -> String {
    let text = path.to_string_lossy();
    // Windows canonical paths are verbatim and use backslashes
    let text = if cfg!(windows) {
        text.strip_prefix(r"\\?\")
            .unwrap_or(&text)
            .replace('\\', "/")
    } else {
        text.into_owned()
    };
    let mut uri = String::from("file://");
    if !text.starts_with('/') {
        uri.push('/');
    }
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push('%');
            uri.push(hex_digit(byte >> 4));
            uri.push(hex_digit(byte & 0x0F));
        }
    }
    uri
}

fn hex_digit(nibble: u8) -> char {
    char::from_digit(u32::from(nibble), 16)
        .unwrap_or('0')
        .to_ascii_uppercase()
}

fn percent_decode(path: &str) -> Option<String> {
    let mut bytes = path.bytes();
    let mut decoded = Vec::with_capacity(path.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut digit = || char::from(bytes.next()?).to_digit(16);
            let (high, low) = (digit()?, digit()?);
            decoded.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).ok()
}

/// Serves `$ref` targets from inside `root`, the canonical directory of the schema.
struct Sandbox {
    root: PathBuf,
    /// Charged with the patterns of each file served, for a confined schema.
    patterns: Option<PatternBudget>,
}

impl Retrieve for Sandbox {
    fn retrieve(
        &self,
        uri: &Uri<String>,
    ) -> Result<Json, Box<dyn std::error::Error + Send + Sync>> {
        let refused = || format!("refused: only files inside the schema directory, not '{uri}'");
        if uri.scheme().as_str() != "file" {
            return Err(refused().into());
        }
        let decoded = percent_decode(uri.path().as_str()).ok_or_else(refused)?;
        // `/C:/dir` on Windows
        let decoded = if cfg!(windows) {
            decoded.strip_prefix('/').unwrap_or(&decoded)
        } else {
            &decoded
        };
        let target = Path::new(decoded).canonicalize()?;
        if !target.starts_with(&self.root) {
            return Err(refused().into());
        }
        let schema: Json = serde_json::from_slice(&read_bounded(&target)?)?;
        if let Some(budget) = &self.patterns {
            budget.charge(&schema)?;
        }
        Ok(schema)
    }
}

/// Rule that reports where a document breaks its JSON Schema.
pub struct SchemaRule(CustomRuleCode);

impl SchemaRule {
    /// Creates the rule under the code `schema`.
    pub fn new() -> Result<Self, RuleConfigError> {
        CustomRuleCode::new("schema").map(Self)
    }
}

impl LintRule for SchemaRule {
    fn id(&self) -> RuleId<'_> {
        RuleId::Custom(&self.0)
    }

    fn default_severity(&self) -> Severity {
        Severity::Error
    }
}

impl SourceRule for SchemaRule {
    fn check_into(
        &self,
        context: &LintContext,
        config: &LintConfig,
        sink: &mut DiagnosticSink<'_>,
    ) {
        let Some(schema) = &config.schema else {
            return;
        };
        let Ok(input) = NormalizedInput::new(context.source()) else {
            return;
        };
        check_documents(schema, &input, context, config.parse_limits, sink);
    }
}

/// The key path of a violation's instance.
fn path_of<'a>(error: &'a ValidationError<'_>) -> impl Iterator<Item = Cow<'a, str>> {
    error
        .instance_path()
        .segments()
        .map(|segment| match segment {
            LocationSegment::Property(name) => name,
            LocationSegment::Index(index) => Cow::Owned(index.to_string()),
        })
}

/// Reports every schema error of the documents of `input`.
///
/// Suppression and the diagnostic cap are the sink's, so no error is left out before it. The
/// documents are validated twice: to learn which nodes need a position, then to report.
fn check_documents(
    schema: &Schema,
    input: &NormalizedInput<'_>,
    context: &LintContext,
    limits: ParseLimits,
    sink: &mut DiagnosticSink<'_>,
) {
    // The linter has already parsed the input, so a failure here has been reported
    let documents: Vec<Value> =
        Parser::parse_normalized(input, &StreamBudget::new(limits), lint_load_options())
            .unwrap_or_default();
    if let Some(cost) = &schema.cost
        && let Some(reason) = over_budget(&schema.validator, cost, &documents)
    {
        let source = context.source_context();
        let span = source.span_at(source.line_start(OneBased::FIRST), 1);
        sink.push(Finding::new(
            format!(
                "schema validation refused: {reason} (discovered config); pass --config or --schema"
            ),
            span,
        ));
        return;
    }
    let validator = &schema.validator;
    let mut nodes = Nodes::default();
    let mut failed = false;
    for value in &documents {
        let root = nodes.add_document();
        match value_to_json(value) {
            Ok(json) => {
                for error in validator.iter_errors(&json) {
                    failed = true;
                    nodes.want(root, path_of(&error));
                }
            }
            Err(_) => failed = true,
        }
    }
    if !failed {
        return;
    }
    nodes.locate(input, limits);
    let source = context.source_context();
    let mut messages = Messages::default();
    for (document, (value, &root)) in documents.iter().zip(&nodes.documents).enumerate() {
        let start = || {
            let line = context
                .documents()
                .get(document)
                .map_or(OneBased::FIRST, |d| d.first_line);
            source.span_at(source.line_start(line), 1)
        };
        match value_to_json(value) {
            Ok(json) => {
                for error in validator.iter_errors(&json) {
                    let span = nodes
                        .nearest(root, path_of(&error))
                        .map_or_else(start, |range| source.span_of_bytes(range));
                    sink.push_with(span, false, || Finding::new(messages.of(&error), span));
                }
            }
            Err(error) => {
                let span = nodes
                    .nearest(root, std::iter::empty())
                    .map_or_else(start, |range| source.span_of_bytes(range));
                sink.push(Finding::new(error.to_string(), span));
            }
        }
    }
}

/// The messages of the `const` violations of one file. Such a message only depends on the expected
/// value, and serializing a huge one anew for every violation is too slow (#846).
#[derive(Default)]
struct Messages(HashMap<*const Json, (Arc<Json>, String)>);

impl Messages {
    fn of(&mut self, error: &ValidationError<'_>) -> String {
        let render = || echo_display(error, MESSAGE_LIMIT);
        match error.kind() {
            // The `Arc` is held so that no other value can take its address
            ValidationErrorKind::Constant { expected_value } => self
                .0
                .entry(Arc::as_ptr(expected_value))
                .or_insert_with(|| (Arc::clone(expected_value), render()))
                .1
                .clone(),
            _ => render(),
        }
    }
}

/// Why a confined schema does not report on `documents`, if their cost is over a budget.
fn over_budget(
    validator: &Validator,
    cost: &cost::CostModel,
    documents: &[Value],
) -> Option<String> {
    let usage = usage(cost, documents);
    if usage.file_applications > MAX_FILE_APPLICATIONS {
        return Some(format!(
            "the file needs more than {MAX_FILE_APPLICATIONS} schema applications"
        ));
    }
    if usage.pattern_bytes > MAX_FILE_PATTERN_BYTES {
        return Some(format!(
            "the file needs more than {MAX_FILE_PATTERN_BYTES} bytes scanned by patterns"
        ));
    }
    let listing = if usage.file_applications > MAX_REPORTED_APPLICATIONS {
        format!("{MAX_REPORTED_APPLICATIONS} schema applications")
    } else if usage.pattern_bytes > MAX_FILE_PATTERN_BYTES / 2 {
        // Listing the errors validates the document a second time
        format!("{} bytes scanned by patterns", MAX_FILE_PATTERN_BYTES / 2)
    } else if usage.document_bytes > MAX_LISTED_BYTES {
        format!("{MAX_LISTED_BYTES} bytes of errors")
    } else {
        return None;
    };
    // A document without a JSON form is one diagnostic, whatever the schema
    let invalid = documents
        .iter()
        .any(|value| value_to_json(value).is_ok_and(|json| !validator.is_valid(&json)));
    invalid.then(|| {
        format!("the file does not match the schema, and listing why needs more than {listing}")
    })
}

/// What validating a file can cost. Applications, which are time, sum over the file; errors are
/// dropped once a document is reported, so what they hold is the largest of any one document.
#[derive(Debug, Default, PartialEq, Eq)]
struct Usage {
    file_applications: usize,
    document_bytes: usize,
    /// Bytes of strings and keys the patterns scan, which is time of its own: a scan costs by
    /// length, not by application.
    pattern_bytes: usize,
}

/// One value still to be charged.
struct Pending<'v, 'm> {
    value: &'v Value,
    state: &'m cost::State,
    /// The state of the key the value is under, if keys are validated.
    key_state: Option<&'m cost::State>,
    /// How many `patternProperties` patterns scan the key the value is under.
    key_patterns: usize,
    /// Summed cost of the ancestors.
    above: usize,
    /// Length of its path and of the key it is under.
    path: usize,
    key: usize,
}

/// Bytes the patterns scan to validate one value: a string by the `pattern` of its schemas, and
/// its key by the `patternProperties` of the mapping it is in and by the `propertyNames`.
fn scan_bytes(pending: &Pending<'_, '_>) -> usize {
    let value = match pending.value {
        Value::String(text) => text.len().saturating_mul(pending.state.patterns()),
        _ => 0,
    };
    let patterns = pending.key_patterns + pending.key_state.map_or(0, cost::State::patterns);
    value.saturating_add(pending.key.saturating_mul(patterns))
}

/// The usage of `documents`, each value charged with the cost of its state: its applications, and
/// the bytes its errors and those of its ancestors, which copy it, could hold. Stops once the
/// file is over [`MAX_FILE_APPLICATIONS`] or [`MAX_FILE_PATTERN_BYTES`].
fn usage(model: &cost::CostModel, documents: &[Value]) -> Usage {
    let mut usage = Usage::default();
    let mut pending = Vec::new();
    for document in documents {
        let (mut applications, mut bytes, mut scanned) = (0_usize, 0_usize, 0_usize);
        pending.push(Pending {
            value: document,
            state: model.state(model.root()),
            key_state: None,
            key_patterns: 0,
            above: 0,
            path: 0,
            key: 0,
        });
        while let Some(next) = pending.pop() {
            let scan = scan_bytes(&next);
            let Pending {
                value,
                state,
                key_state,
                above,
                path,
                key,
                ..
            } = next;
            applications = applications.saturating_add(state.cost());
            if usage.file_applications.saturating_add(applications) > MAX_FILE_APPLICATIONS {
                usage.file_applications = usage.file_applications.saturating_add(applications);
                return usage;
            }
            scanned = scanned.saturating_add(scan);
            if usage.pattern_bytes.saturating_add(scanned) > MAX_FILE_PATTERN_BYTES {
                usage.pattern_bytes = usage.pattern_bytes.saturating_add(scanned);
                return usage;
            }
            let text = match value {
                Value::String(text) => text.len(),
                Value::BigInt(int) => int.canonical().len(),
                Value::Float(float) => float.to_string().len(),
                _ => 0,
            };
            // A value is part of the subtree of each of its ancestors and itself
            let through = above.saturating_add(state.cost());
            let copied = (NODE_BYTES + key).saturating_add(text);
            bytes = bytes
                .saturating_add(copied.saturating_mul(through))
                .saturating_add(
                    (ERROR_BYTES + path + state.longest()).saturating_mul(state.cost()),
                );
            if let Some(names) = key_state {
                // Errors of `propertyNames` copy the key
                applications = applications.saturating_add(names.cost());
                bytes = bytes.saturating_add(
                    (ERROR_BYTES + NODE_BYTES + key + path + names.longest())
                        .saturating_mul(names.cost()),
                );
            }
            let keys = state.keys().map(|id| model.state(id));
            // `/` and, at worst, every byte of the key escaped
            let member = |value, name: &Value| {
                let name = name.key_text();
                let key = name.as_ref().map_or(0, |name| name.len());
                Pending {
                    value,
                    state: model.state(state.member(name.as_deref().unwrap_or_default())),
                    key_state: keys,
                    key_patterns: state.key_patterns(),
                    above: through,
                    path: path + 2 * key + 1,
                    key,
                }
            };
            match value {
                Value::Sequence(items) => {
                    pending.extend(items.iter().enumerate().map(|(index, value)| Pending {
                        value,
                        state: model.state(state.item(index)),
                        key_state: None,
                        key_patterns: 0,
                        above: through,
                        path: path + 21,
                        key: 0,
                    }));
                }
                Value::Mapping(entries) => {
                    pending.extend(entries.iter().map(|(name, value)| member(value, name)));
                }
                Value::Set(members) => {
                    pending.extend(members.into_iter().map(|name| member(&Value::Null, name)));
                }
                _ => {}
            }
        }
        usage.file_applications = usage.file_applications.saturating_add(applications);
        usage.pattern_bytes = usage.pattern_bytes.saturating_add(scanned);
        usage.document_bytes = usage.document_bytes.max(bytes);
    }
    usage
}

/// A node that a violation names, or an ancestor of one.
#[derive(Default)]
struct Node {
    children: HashMap<String, usize>,
    range: Option<ByteRange>,
}

/// The instance paths of the violations as a tree, so that each node is held once.
#[derive(Default)]
struct Nodes {
    nodes: Vec<Node>,
    /// The root of each document.
    documents: Vec<usize>,
}

impl Nodes {
    fn push(&mut self) -> usize {
        self.nodes.push(Node::default());
        self.nodes.len() - 1
    }

    fn add_document(&mut self) -> usize {
        let root = self.push();
        self.documents.push(root);
        root
    }

    fn child(&self, node: usize, segment: &str) -> Option<usize> {
        self.nodes.get(node)?.children.get(segment).copied()
    }

    fn want<'a>(&mut self, mut node: usize, path: impl Iterator<Item = Cow<'a, str>>) {
        for segment in path {
            node = if let Some(child) = self.child(node, &segment) {
                child
            } else {
                let child = self.push();
                if let Some(parent) = self.nodes.get_mut(node) {
                    parent.children.insert(segment.into_owned(), child);
                }
                child
            };
        }
    }

    /// Where the node at `path`, or its nearest ancestor with a position, is in the source.
    fn nearest<'a>(
        &self,
        root: usize,
        path: impl Iterator<Item = Cow<'a, str>>,
    ) -> Option<ByteRange> {
        let mut node = root;
        let mut found = self.nodes.get(node)?.range;
        for segment in path {
            let Some(child) = self.child(node, &segment) else {
                break;
            };
            node = child;
            found = self.nodes.get(node)?.range.or(found);
        }
        found
    }

    /// Records where the wanted nodes start in the source of `input`.
    fn locate(&mut self, input: &NormalizedInput<'_>, limits: ParseLimits) {
        let context = crate::SourceContext::new(input.as_str());
        let mut walker = Walker {
            tree: self,
            context: &context,
            document: 0,
            open: Vec::new(),
            frames: Vec::new(),
        };
        // A failure leaves the positions found so far
        let _ = Parser::validate_normalized_observed(
            input,
            &StreamBudget::new(limits),
            lint_load_options(),
            |item| walker.observe(item),
        );
    }
}

/// An open collection and where its next node goes.
enum Frame {
    Sequence {
        next: usize,
    },
    /// `key` is the key read and waiting for its value
    Mapping {
        key: Option<String>,
    },
}

struct Walker<'w, 'c> {
    tree: &'w mut Nodes,
    context: &'c crate::SourceContext<'c>,
    /// Documents started so far.
    document: usize,
    /// The wanted node, if any, of each open node.
    open: Vec<Option<usize>>,
    frames: Vec<Frame>,
}

impl Walker<'_, '_> {
    fn observe(&mut self, item: &EventItem<'_>) {
        match &item.event {
            Event::DocumentStart { .. } => {
                self.document += 1;
                self.open.clear();
                self.frames.clear();
            }
            Event::Scalar {
                value, style, tag, ..
            } => {
                if let Some(Frame::Mapping { key: key @ None }) = self.frames.last_mut() {
                    let resolved = Value::from(resolve_scalar(value, *style, tag.as_ref()));
                    *key = Some(resolved.key_text().unwrap_or_default().into_owned());
                } else {
                    self.node(item);
                    self.open.pop();
                }
            }
            Event::Alias(_) => {
                if let Some(Frame::Mapping { key: key @ None }) = self.frames.last_mut() {
                    *key = Some(String::new());
                } else {
                    self.node(item);
                    self.open.pop();
                }
            }
            Event::SequenceStart { .. } => {
                self.node(item);
                self.frames.push(Frame::Sequence { next: 0 });
            }
            Event::MappingStart { .. } => {
                self.node(item);
                self.frames.push(Frame::Mapping { key: None });
            }
            Event::SequenceEnd | Event::MappingEnd => {
                self.frames.pop();
                self.open.pop();
            }
            _ => {}
        }
    }

    /// Enters the node `item` starts and records its position if wanted.
    fn node(&mut self, item: &EventItem<'_>) {
        let segment = match self.frames.last_mut() {
            Some(Frame::Sequence { next }) => {
                *next += 1;
                Some((*next - 1).to_string())
            }
            Some(Frame::Mapping { key }) => Some(key.take().unwrap_or_default()),
            None => None,
        };
        let found = match segment {
            Some(segment) => self
                .open
                .last()
                .copied()
                .flatten()
                .and_then(|parent| self.tree.child(parent, &segment)),
            None => self
                .document
                .checked_sub(1)
                .and_then(|index| self.tree.documents.get(index))
                .copied(),
        };
        if let Some(node) = found.and_then(|index| self.tree.nodes.get_mut(index)) {
            node.range = Some(self.context.byte_range_between(item.at, item.end));
        }
        self.open.push(found);
    }
}

#[cfg(test)]
mod budget_tests;

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use tempfile::TempDir;

    use super::*;
    use crate::Linter;

    fn load(dir: &Path, schema: &str) -> Result<Schema, SchemaError> {
        let path = dir.join("s.json");
        fs::write(&path, schema).unwrap();
        Schema::load(&path)
    }

    fn cost_model(schema: &Json) -> cost::CostModel {
        let sandbox = Sandbox {
            root: PathBuf::new(),
            patterns: None,
        };
        cost::check(schema, "file:///s.json", sandbox).unwrap()
    }

    /// Line and column of every schema diagnostic of `yaml`.
    fn positions_of(schema: &str, yaml: &str) -> Vec<(usize, usize)> {
        let dir = TempDir::new().unwrap();
        let schema = Arc::new(load(dir.path(), schema).unwrap());
        Linter::with_config(LintConfig::new().with_schema(schema))
            .lint(yaml)
            .unwrap()
            .iter()
            .filter(|d| d.code.as_str() == "schema")
            .map(|d| (d.span.start.line().get(), d.span.start.column().get()))
            .collect()
    }

    #[test]
    fn both_budgets_are_exceeded_only_beyond_their_boundary() {
        // Each item costs 1000: its own schema and 999 required names
        let names: Vec<String> = (0..999).map(|i| i.to_string()).collect();
        let schema = serde_json::json!({"items": {"required": names}});
        let validator = jsonschema::validator_for(&schema).unwrap();
        let model = cost_model(&schema);
        // Two sequences that hold `values` values besides themselves, and cost 1 each: one
        // document alone would reach the bytes bound first
        let over = |values: usize, item: Value| {
            let half = |len| Value::Sequence(vec![item.clone(); len]);
            let documents = [half(values / 2), half(values - values / 2)];
            over_budget(&validator, &model, &documents)
        };
        // Only objects need the names, so strings match and empty mappings do not
        let valid = || Value::String(String::new());
        let invalid = || Value::Mapping(fast_yaml_core::Mapping::new());

        // The most values that stay within the applications of the two sequences
        let listed = (MAX_REPORTED_APPLICATIONS - 2) / 1000;
        assert_eq!(over(listed, invalid()), None);
        let reason = over(listed + 1, invalid()).unwrap();
        assert!(reason.contains("does not match the schema"), "{reason}");
        assert_eq!(over(listed + 1, valid()), None);

        let validated = (MAX_FILE_APPLICATIONS - 2) / 1000;
        assert_eq!(over(validated, valid()), None);
        assert_eq!(
            over(validated + 1, valid()).unwrap(),
            format!("the file needs more than {MAX_FILE_APPLICATIONS} schema applications")
        );
    }

    #[test]
    fn mapping_keys_are_counted_only_under_property_names() {
        let entries: fast_yaml_core::Mapping =
            (0..10).map(|i| (Value::Int(i), Value::Null)).collect();
        let documents = [Value::Mapping(entries)];
        let applications = |schema: &Json| usage(&cost_model(schema), &documents).file_applications;
        // The mapping and its 10 values, then its 10 keys as well
        assert_eq!(
            applications(&serde_json::json!({"additionalProperties": {}})),
            11
        );
        assert_eq!(applications(&serde_json::json!({"propertyNames": {}})), 21);
    }

    #[test]
    fn retained_bytes_charge_each_value_with_the_schemas_at_its_path() {
        let model = cost_model(&serde_json::json!({"items": {"pattern": "abcdefghij"}}));
        let documents = [Value::Sequence(vec![Value::String("x".repeat(100))])];
        // The sequence: 64; its item: (64 + 100) * 2 + 21 + 10; one error each
        assert_eq!(
            usage(&model, &documents).document_bytes,
            64 + 359 + 2 * ERROR_BYTES
        );
    }

    #[test]
    fn time_sums_over_the_file_and_memory_takes_the_largest_document() {
        let model = cost_model(&serde_json::json!({"items": {"required": ["a", "b"]}}));
        let small = Value::Sequence(vec![Value::Null]);
        let large = Value::Sequence(vec![Value::Null; 4]);
        let one = usage(&model, std::slice::from_ref(&large));
        let both = usage(&model, &[small, large]);
        assert_eq!(one.file_applications, 1 + 4 * 3);
        assert_eq!(both.file_applications, one.file_applications + 1 + 3);
        assert_eq!(both.document_bytes, one.document_bytes);
    }

    #[test]
    fn listed_applications_sum_over_the_documents() {
        let names: Vec<String> = (0..999).map(|i| i.to_string()).collect();
        let schema = serde_json::json!({"items": {"required": names}});
        let validator = jsonschema::validator_for(&schema).unwrap();
        let model = cost_model(&schema);
        let invalid = Value::Mapping(fast_yaml_core::Mapping::new());
        let document = Value::Sequence(vec![invalid; MAX_REPORTED_APPLICATIONS / 1000 * 3 / 4]);
        let one = std::slice::from_ref(&document);
        assert_eq!(over_budget(&validator, &model, one), None);
        let two = [document.clone(), document];
        let reason = over_budget(&validator, &model, &two).unwrap();
        assert!(reason.contains("2000000 schema applications"), "{reason}");
    }

    #[test]
    fn the_errors_themselves_are_charged() {
        assert!(ERROR_BYTES >= size_of::<ValidationError<'static>>());
        let branches: Vec<Json> = (0..100)
            .map(|i| serde_json::json!({"type": "string", "minLength": i}))
            .collect();
        let schema = serde_json::json!({"items": {"anyOf": branches}});
        let validator = jsonschema::validator_for(&schema).unwrap();
        let documents = [Value::Sequence(vec![Value::Int(1); 18_800])];
        // About 970 MB of errors in few enough applications
        let reason = over_budget(&validator, &cost_model(&schema), &documents).unwrap();
        assert!(reason.contains("1073741824 bytes of errors"), "{reason}");
    }

    #[test]
    fn a_value_is_charged_only_with_the_schemas_that_apply_at_its_path() {
        let model = cost_model(&serde_json::json!({
            "properties": {"costly": {"required": ["a", "b", "c"]}},
            "additionalProperties": {"$ref": "#/$defs/item"},
            "$defs": {"item": {"prefixItems": [{"required": ["a"]}], "items": {}}}
        }));
        let cost = |path: &[&str]| {
            let mut state = model.state(model.root());
            for segment in path {
                let next = segment
                    .parse()
                    .map_or_else(|_| state.member(segment), |index| state.item(index));
                state = model.state(next);
            }
            state.cost()
        };
        assert_eq!(cost(&["costly"]), 4);
        // The `$ref` and its target, then the first item and every later one
        assert_eq!(cost(&["other"]), 2);
        assert_eq!(cost(&["other", "0"]), 2);
        assert_eq!(cost(&["other", "7"]), 1);
        assert_eq!(cost(&["costly", "nothing", "applies"]), 1);
    }

    #[test]
    fn property_names_from_every_branch_apply_to_one_key() {
        let branch = serde_json::json!({"propertyNames": {"required": ["a"]}});
        let model = cost_model(&serde_json::json!({"allOf": [branch, branch]}));
        let keys = model.state(model.root()).keys().unwrap();
        assert_eq!(model.state(keys).cost(), 4);
    }

    #[test]
    fn keys_are_looked_up_as_their_json_text() {
        let schema = serde_json::json!({
            "propertyNames": {"maxLength": 9},
            "properties": {
                "1": {"required": ["a", "b"]},
                "true": {"required": ["a", "b"]},
                "null": {"required": ["a", "b"]}
            }
        });
        let model = cost_model(&schema);
        let applications = |yaml: &str| {
            let documents = Parser::parse_all(yaml).unwrap();
            usage(&model, &documents).file_applications
        };
        let named = applications("'1': 0\n'true': 0\n'null': 0\n");
        // The mapping, three values of cost 3 and three keys
        assert_eq!(named, 1 + 3 * 3 + 3);
        assert_eq!(applications("1: 0\ntrue: 0\nnull: 0\n"), named);
        assert_eq!(applications("!!set\n? 1\n? true\n? null\n"), named);
    }

    /// The estimate of the previous model: every value charged with the costliest state.
    fn uniform_estimate(model: &cost::CostModel, documents: &[Value]) -> (usize, usize) {
        fn walk(value: &Value, depth: usize, path: usize, key: usize, sum: &mut (usize, usize)) {
            let text = match value {
                Value::String(text) => text.len(),
                _ => 0,
            };
            sum.0 += 1;
            sum.1 += (NODE_BYTES + key + text) * depth + path;
            match value {
                Value::Sequence(items) => {
                    for item in items {
                        walk(item, depth + 1, path + 21, 0, sum);
                    }
                }
                Value::Mapping(entries) => {
                    for (name, value) in entries {
                        let key = name.key_text().map_or(0, |name| name.len());
                        walk(value, depth + 1, path + 2 * key + 1, key, sum);
                    }
                }
                _ => {}
            }
        }
        let states = || (0..model.len()).map(|id| model.state(cost::StateId::new(id)));
        let cost = states().map(cost::State::cost).max().unwrap();
        let longest = states().map(cost::State::longest).max().unwrap();
        let per_member = if states().any(|state| state.keys().is_some()) {
            2
        } else {
            1
        };
        documents
            .iter()
            .fold((0, 0), |(applications, bytes), value| {
                let mut sum = (0, 0);
                walk(value, 1, 0, 0, &mut sum);
                (
                    applications + sum.0 * per_member * cost,
                    bytes.max((sum.1 + sum.0 * (longest + ERROR_BYTES)) * per_member * cost),
                )
            })
    }

    /// The one exception, left out here, is several `propertyNames` applying to one key: they are
    /// summed, where the uniform model charged the largest and so undercounted.
    #[test]
    fn no_estimate_is_above_the_uniform_one_but_for_summed_property_names() {
        let schemas = [
            serde_json::json!({}),
            serde_json::json!({"items": {"required": ["a", "b", "c"]}}),
            serde_json::json!({"propertyNames": {"pattern": "^[a-z]+$"}}),
            serde_json::json!({"properties": {"a": {"anyOf": [{"type": "string"}, {}]}}}),
            serde_json::json!({
                "additionalProperties": {"$ref": "#"},
                "patternProperties": {"^x-": {"const": [1, 2]}},
                "items": {"enum": [1, 2, 3]},
                "required": ["a"]
            }),
        ];
        let documents = [
            "a",
            "[a, bb, [ccc, {a: 1}]]",
            "{a: {b: {c: [1, 2]}}, x-y: zz}",
            "- {a: x}\n- {b: [y]}\n---\n{a: [{a: deep}]}\n",
        ];
        for schema in &schemas {
            let model = cost_model(schema);
            for yaml in documents {
                let documents = Parser::parse_all(yaml).unwrap();
                let found = usage(&model, &documents);
                let (applications, bytes) = uniform_estimate(&model, &documents);
                assert!(
                    found.file_applications <= applications && found.document_bytes <= bytes,
                    "{schema} {yaml}: {found:?} above {applications}, {bytes}"
                );
            }
        }
    }

    #[test]
    fn a_large_openapi_description_is_within_every_budget() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../fast-yaml-cli/tests/fixtures/schema_budget");
        let schema = Schema::load_within(&dir.join("oas30.json"), Some(&dir)).unwrap();
        let mut spec =
            String::from("openapi: 3.0.3\ninfo: {title: generated, version: '1'}\npaths:\n");
        let properties: serde_json::Map<String, Json> = (0..6)
            .map(|i| {
                let field = serde_json::json!(
                    {"type": "string", "description": "a field", "maxLength": 64}
                );
                (format!("f{i}"), field)
            })
            .collect();
        for path in 0..1600 {
            let response = if path == 800 {
                "5".to_owned()
            } else {
                serde_json::json!({"200": {"description": "ok", "content": {"application/json":
                    {"schema": {"type": "object", "properties": properties}}}}})
                .to_string()
            };
            writeln!(spec, "  /r{path}:\n    get:\n      responses: {response}").unwrap();
        }
        let documents = Parser::parse_all(&spec).unwrap();
        let model = schema.cost.as_ref().unwrap();
        assert_eq!(over_budget(&schema.validator, model, &documents), None);
    }

    #[test]
    fn a_cached_const_message_is_the_uncached_one() {
        let schema = serde_json::json!({
            "items": {"const": "c\u{1b}".repeat(400)},
            "contains": {"const": 1}
        });
        let validator = jsonschema::validator_for(&schema).unwrap();
        let instance = serde_json::json!(["a", "b", "c"]);
        let mut messages = Messages::default();
        let errors: Vec<_> = validator.iter_errors(&instance).collect();
        assert_eq!(errors.len(), 4);
        for error in &errors {
            assert_eq!(messages.of(error), echo(&error.to_string(), MESSAGE_LIMIT));
        }
        // One per expected value of a `const`; the `contains` error is not one
        assert_eq!(messages.0.len(), 1);
    }

    #[test]
    fn errors_point_at_the_instance_or_its_nearest_ancestor() {
        let integers = r#"{"additionalProperties":{"items":{"type":"integer"}}}"#;
        assert_eq!(
            positions_of(integers, "a:\n  - 1\n  - x\n\"b c\": [y]\n"),
            [(3, 5), (4, 9)]
        );
        // The item of an alias has no events of its own
        assert_eq!(
            positions_of(integers, "a: &n [x]\nb: *n\n"),
            [(1, 8), (2, 4)]
        );
        assert_eq!(
            positions_of(r#"{"required":["a"]}"#, "---\n# c\nb: 1\n"),
            [(3, 1)]
        );
    }

    #[test]
    fn suppressed_errors_do_not_take_the_places_of_reported_ones() {
        let dir = TempDir::new().unwrap();
        let schema = Arc::new(load(dir.path(), r#"{"items":{"type":"integer"}}"#).unwrap());
        let cap = crate::config::MaxDiagnostics::new(std::num::NonZeroUsize::MIN);
        let config = LintConfig::new()
            .with_schema(schema)
            .with_max_diagnostics(cap);
        let yaml = "- x  # fy: disable-line schema\n".repeat(5) + "- y\n";
        let found = Linter::with_config(config).lint(&yaml).unwrap();
        let [only] = found.as_slice() else {
            panic!("{found:?}");
        };
        assert_eq!(only.code.as_str(), "schema");
        assert_eq!(only.span.start.line().get(), 6);
    }

    #[test]
    fn a_document_without_a_json_form_is_one_diagnostic() {
        assert_eq!(positions_of("{}", "a: .nan\n"), [(1, 1)]);
    }

    #[test]
    fn a_schema_in_a_directory_with_spaces_resolves_its_refs() {
        let dir = TempDir::new().unwrap();
        let nested = dir.path().join("my schemas #1");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("a b.json"), r#"{"type":"integer"}"#).unwrap();
        assert!(load(&nested, r#"{"$ref":"a%20b.json"}"#).is_ok());
    }

    #[test]
    fn a_refused_ref_under_a_foreign_id_names_the_id() {
        let dir = TempDir::new().unwrap();
        let error = load(
            dir.path(),
            r#"{"$id":"https://example.invalid/s.json","$ref":"port.json"}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("$id 'https://example.invalid/s.json'"),
            "{error}"
        );
    }

    #[test]
    fn a_schema_over_the_size_cap_or_not_json_is_refused() {
        let dir = TempDir::new().unwrap();
        let huge = " ".repeat(usize::try_from(MAX_SCHEMA_BYTES).unwrap()) + "{}";
        assert!(matches!(
            load(dir.path(), &huge),
            Err(SchemaError::Read { .. })
        ));
        assert!(matches!(
            load(dir.path(), "type: object"),
            Err(SchemaError::Json { .. })
        ));
    }

    #[test]
    fn patterns_are_charged_by_the_length_of_what_they_scan() {
        let pattern_bytes = |schema: &Json, yaml: &str| {
            let documents = Parser::parse_all(yaml).unwrap();
            usage(&cost_model(schema), &documents).pattern_bytes
        };
        // Two patterns apply to each of the three strings; the integer is not scanned
        let two = serde_json::json!({"items": {"pattern": "a", "allOf": [{"pattern": "b"}]}});
        assert_eq!(
            pattern_bytes(&two, "[abcd, ef, ghijk, 1234]"),
            2 * (4 + 2 + 5)
        );
        // Each key meets both patterns, and `additionalProperties` tests them again
        let keys = serde_json::json!({
            "patternProperties": {"^a": {}, "^b": {}},
            "additionalProperties": false
        });
        assert_eq!(pattern_bytes(&keys, "{xx: 1, yyy: 2}"), (2 + 3) * 4);
        let names = serde_json::json!({"propertyNames": {"pattern": "^a"}});
        assert_eq!(pattern_bytes(&names, "{xx: 1, yyy: 2}"), 2 + 3);
        assert_eq!(
            pattern_bytes(&serde_json::json!({"minLength": 1}), "[abcd]"),
            0
        );
    }

    #[test]
    fn the_bytes_scanned_by_patterns_are_bounded_per_file() {
        let patterns: Vec<Json> = (0..9)
            .map(|_| serde_json::json!({"pattern": "^[a-z]*$"}))
            .collect();
        let schema = serde_json::json!({"allOf": patterns});
        let validator = jsonschema::validator_for(&schema).unwrap();
        let model = cost_model(&schema);
        let document = |len: usize| [Value::String("a".repeat(len))];
        // Nine patterns over 56 MiB, then over 57 MiB; the limit is 512 MiB
        assert_eq!(over_budget(&validator, &model, &document(56 << 20)), None);
        let reason = over_budget(&validator, &model, &document(57 << 20)).unwrap();
        assert_eq!(
            reason,
            format!("the file needs more than {MAX_FILE_PATTERN_BYTES} bytes scanned by patterns")
        );
    }

    #[test]
    fn many_patterns_over_long_strings_are_refused_before_they_are_run() {
        let dir = TempDir::new().unwrap();
        let patterns: Vec<Json> = (0..150)
            .map(|_| serde_json::json!({"pattern": "^[a-z]*$"}))
            .collect();
        let schema = serde_json::json!({"items": {"allOf": patterns}}).to_string();
        let path = dir.path().join("s.json");
        fs::write(&path, schema).unwrap();
        let schema = Arc::new(Schema::load_within(&path, Some(dir.path())).unwrap());
        let yaml = ("- ".to_owned() + &"a".repeat(1 << 20) + "\n").repeat(4);
        let started = std::time::Instant::now();
        let found = Linter::with_config(LintConfig::new().with_schema(schema))
            .lint(&yaml)
            .unwrap();
        let [refused] = found.as_slice() else {
            panic!("{found:?}");
        };
        assert!(
            refused.message.contains("scanned by patterns"),
            "{refused:?}"
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(30));
    }

    fn confined(dir: &Path, schema: &str) -> Result<Schema, SchemaError> {
        let path = dir.join("s.json");
        fs::write(&path, schema).unwrap();
        Schema::load_within(&path, Some(dir))
    }

    fn patterns_schema(count: usize, source: impl Fn(usize) -> String) -> String {
        let properties: serde_json::Map<String, Json> = (0..count)
            .map(|i| (format!("p{i}"), serde_json::json!({"pattern": source(i)})))
            .collect();
        serde_json::json!({"properties": properties}).to_string()
    }

    #[test]
    fn the_compiled_size_of_all_the_patterns_is_bounded() {
        let dir = TempDir::new().unwrap();
        // Each pattern is allowed alone, and 20 000 of them took 3.5 GB to compile
        let heavy = patterns_schema(20_000, |i| format!("^[a-z]{{3000}}{i:x}$"));
        let error = confined(dir.path(), &heavy).unwrap_err();
        assert!(
            matches!(&error, SchemaError::Costly { reason, .. } if reason.contains("to compile")),
            "{error}"
        );
        let light = patterns_schema(500, |i| format!("^[a-z]{{1,64}}-{i}$"));
        assert!(confined(dir.path(), &light).is_ok());
        // Without confinement the schema is trusted
        let path = dir.path().join("trusted.json");
        fs::write(
            &path,
            patterns_schema(300, |i| format!("^[a-z]{{1,64}}-{i}$")),
        )
        .unwrap();
        assert!(Schema::load(&path).is_ok());
    }

    #[test]
    fn patterns_of_referenced_files_count_against_the_same_budget() {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("heavy.json"),
            patterns_schema(2_000, |i| format!("^[a-z]{{3000}}{i:x}$")),
        )
        .unwrap();
        let error = confined(dir.path(), r#"{"$ref":"heavy.json"}"#).unwrap_err();
        assert!(
            matches!(&error, SchemaError::Costly { reason, .. } if reason.contains("to compile")),
            "{error}"
        );
    }

    #[test]
    fn a_pattern_whose_searches_would_thrash_is_refused_at_load() {
        let dir = TempDir::new().unwrap();
        for source in ["[ab]*a[ab]{20}c|q", "[a-z]{3000}x"] {
            let schema = patterns_schema(1, |_| source.to_owned());
            let error = confined(dir.path(), &schema).unwrap_err();
            assert!(
                matches!(&error, SchemaError::Costly { reason, .. } if reason.contains("bounded rate")),
                "{source}: {error}"
            );
        }
        // Anchored, the same repetition needs no state per start
        assert!(
            confined(
                dir.path(),
                &patterns_schema(1, |_| "^[a-z]{3000}x$".to_owned())
            )
            .is_ok()
        );
    }

    #[test]
    fn ecma_class_syntax_does_not_hide_a_pattern_from_the_budget() {
        let dir = TempDir::new().unwrap();
        // `[` inside a class, which the engine reads as one class; a Rust class would end later
        let schema = patterns_schema(8_000, |i| format!("[[][a-z]{{3000}}{i:x}"));
        assert!(
            matches!(
                confined(dir.path(), &schema),
                Err(SchemaError::Costly { .. })
            ),
            "a pattern the engine builds is charged by its size"
        );
        // An empty class is not accepted by the validator, or is charged
        let schema = patterns_schema(8_000, |i| format!("[][a-z]{{3000}}{i:x}"));
        assert!(confined(dir.path(), &schema).is_err());
    }

    #[test]
    fn a_property_names_pattern_is_charged_to_the_scan_budget() {
        let patterns: Vec<Json> = (0..9)
            .map(|_| serde_json::json!({"pattern": "^[a-z]*$"}))
            .collect();
        let schema = serde_json::json!({"propertyNames": {"allOf": patterns}});
        let validator = jsonschema::validator_for(&schema).unwrap();
        let model = cost_model(&schema);
        let key = |len: usize| {
            let entries: fast_yaml_core::Mapping =
                std::iter::once((Value::String("k".repeat(len)), Value::Null)).collect();
            [Value::Mapping(entries)]
        };
        // Nine patterns over 56 MiB of key, then over 57 MiB
        assert_eq!(over_budget(&validator, &model, &key(56 << 20)), None);
        let reason = over_budget(&validator, &model, &key(57 << 20)).unwrap();
        assert!(reason.contains("scanned by patterns"), "{reason}");
    }

    #[test]
    fn listing_the_errors_of_an_invalid_file_scans_it_twice() {
        let patterns: Vec<Json> = (0..9)
            .map(|_| serde_json::json!({"pattern": "^[a-z]*$"}))
            .collect();
        let schema = serde_json::json!({"allOf": patterns});
        let validator = jsonschema::validator_for(&schema).unwrap();
        let model = cost_model(&schema);
        // 40 MiB x 9 patterns is within the budget, but above half of it
        let valid = [Value::String("a".repeat(40 << 20))];
        assert_eq!(over_budget(&validator, &model, &valid), None);
        let invalid = [Value::String("A".repeat(40 << 20))];
        let reason = over_budget(&validator, &model, &invalid).unwrap();
        assert!(reason.contains("listing why needs more than"), "{reason}");
    }
}
