//! The `schema` rule: validation of documents against a JSON Schema.
//!
//! Not a member of the built-in rule table, so the bindings never offer it. It reports nothing
//! unless [`LintConfig::schema`](crate::LintConfig::schema) holds a loaded [`Schema`].

mod cost;

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use fast_yaml_core::events::{Event, EventItem};
use fast_yaml_core::fs::DisplayPath;
use fast_yaml_core::limits::{ParseLimits, StreamBudget};
use fast_yaml_core::{NormalizedInput, Parser, Value, resolve_scalar, value_to_json};
use jsonschema::paths::LocationSegment;
use jsonschema::{PatternOptions, Retrieve, Uri, ValidationError, Validator};
use serde_json::Value as Json;

use crate::config::{CustomRuleCode, RuleConfigError};
use crate::echo::{MESSAGE_LIMIT, echo};
use crate::rules::{LintRule, RuleId, SourceRule};
use crate::scan::lint_load_options;
use crate::source::offset::ByteRange;
use crate::{DiagnosticSink, Finding, LintConfig, LintContext, OneBased, Severity};

/// Largest schema file read, the root one and each referenced one.
const MAX_SCHEMA_BYTES: u64 = 4 << 20;
/// Most subschema applications one file may need against a confined schema.
const MAX_FILE_APPLICATIONS: usize = 50_000_000;
/// Most applications of an invalid file whose violations are listed: unlike a mere validity
/// check, listing keeps an error, hundreds of bytes, for nearly every failed application.
const MAX_REPORTED_APPLICATIONS: usize = 2_000_000;
/// jsonschema keeps a copy of the instance, path and pattern per failed combinator branch.
const MAX_LISTED_BYTES: usize = 1 << 30;
/// Memory of one copied value beyond its text.
const NODE_BYTES: usize = 64;
const REGEX_BACKTRACK_LIMIT: usize = 1_000_000;
/// Compiled size and DFA cache of one pattern of a confined schema.
const CONFINED_REGEX_BYTES: usize = 1 << 20;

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
/// more than 10 000 subschemas to one value, as a branching recursion does. A file whose values
/// would together need more than 50 000 000 applications is reported instead of validated, and
/// so is one that does not match its schema and needs more than 2 000 000, or whose errors could
/// hold more than 1 GiB.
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
    per_value: Option<cost::PerValue>,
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
        let options = jsonschema::options()
            .with_base_uri(uri.clone())
            .with_retriever(Sandbox { root: root.clone() });
        // Backtracking is bounded per match only, which strings times patterns multiplies
        let options = if within.is_some() {
            options.with_pattern_options(
                PatternOptions::regex()
                    .size_limit(CONFINED_REGEX_BYTES)
                    .dfa_size_limit(CONFINED_REGEX_BYTES),
            )
        } else {
            options.with_pattern_options(
                PatternOptions::fancy_regex().backtrack_limit(REGEX_BACKTRACK_LIMIT),
            )
        };
        let validator = options.build(&schema).map_err(|error| {
            let mut message = compile_message(&schema, &error.to_string());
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
        let per_value = within
            .is_some()
            .then(|| cost::check(&schema, &uri, Sandbox { root }))
            .transpose()
            .map_err(|refusal| SchemaError::Costly {
                path: path.to_owned(),
                reason: echo(&refusal.to_string(), 4 * MESSAGE_LIMIT),
            })?;
        Ok(Self {
            validator,
            per_value,
        })
    }
}

/// A root `$id` with another scheme is what relative references resolve against, so a refusal
/// names it.
fn compile_message(schema: &Json, message: &str) -> String {
    let message = echo(message, 4 * MESSAGE_LIMIT);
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
        Ok(serde_json::from_slice(&read_bounded(&target)?)?)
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
    if let Some(per_value) = schema.per_value
        && let Some(reason) = over_budget(&schema.validator, per_value, &documents)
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
                    sink.push_with(span, false, || {
                        Finding::new(echo(&error.to_string(), MESSAGE_LIMIT), span)
                    });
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

/// Why a confined schema does not report on `documents`, if their cost is over a budget.
fn over_budget(
    validator: &Validator,
    per_value: cost::PerValue,
    documents: &[Value],
) -> Option<String> {
    let exceeds = |budget| holds_more_than(documents, per_value, budget);
    if exceeds(MAX_FILE_APPLICATIONS) {
        return Some(format!(
            "the file needs more than {MAX_FILE_APPLICATIONS} schema applications"
        ));
    }
    let listing = if exceeds(MAX_REPORTED_APPLICATIONS) {
        format!("{MAX_REPORTED_APPLICATIONS} schema applications")
    } else if retains_more_than(documents, per_value, MAX_LISTED_BYTES) {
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

/// Whether the errors of `documents` could hold more than `budget` bytes: applications per value
/// times the sum over all values of the bytes of the value's subtree, its path and the longest
/// schema string.
fn retains_more_than(documents: &[Value], per_value: cost::PerValue, budget: usize) -> bool {
    let limit = budget / per_value.cost().max(1);
    // A value, its depth, the length of its path and of the key it is under
    let mut pending: Vec<(&Value, usize, usize, usize)> =
        documents.iter().map(|value| (value, 1, 0, 0)).collect();
    let mut total = 0_usize;
    while let Some((value, depth, path, key)) = pending.pop() {
        let text = match value {
            Value::String(text) => text.len(),
            Value::BigInt(int) => int.canonical().len(),
            Value::Float(float) => float.to_string().len(),
            _ => 0,
        };
        // A value is part of the subtree of each of its `depth` ancestors and itself
        let subtrees = (NODE_BYTES + key)
            .saturating_add(text)
            .saturating_mul(depth);
        // Counted again for the key, which errors of `propertyNames` copy
        let copied = subtrees
            .saturating_add(path)
            .saturating_add(per_value.longest());
        total = total.saturating_add(copied.saturating_mul(per_value.per_member()));
        if total > limit {
            return true;
        }
        // `/` and, at worst, every byte of the key escaped
        let member = |value, key: &Value| {
            let key = key.key_text().map_or(0, |text| text.len());
            (value, depth + 1, path + 2 * key + 1, key)
        };
        match value {
            Value::Sequence(items) => {
                pending.extend(items.iter().map(|item| (item, depth + 1, path + 21, 0)));
            }
            Value::Mapping(entries) => {
                pending.extend(entries.iter().map(|(key, value)| member(value, key)));
            }
            Value::Set(members) => pending.extend(members.into_iter().map(|k| member(k, k))),
            _ => {}
        }
    }
    false
}

/// Whether validating `documents` needs more than `budget` applications: one instance per
/// document, sequence item and mapping value or set member, and per key under `propertyNames`.
fn holds_more_than(documents: &[Value], per_value: cost::PerValue, budget: usize) -> bool {
    let max = per_value.values_within(budget);
    let per_member = per_value.per_member();
    let mut pending: Vec<&Value> = documents.iter().collect();
    let mut count = pending.len();
    while let Some(value) = pending.pop() {
        if count > max {
            break;
        }
        match value {
            Value::Sequence(items) => {
                count += items.len();
                pending.extend(items);
            }
            Value::Mapping(entries) => {
                count += entries.len() * per_member;
                pending.extend(entries.values());
            }
            Value::Set(members) => count += members.len() * per_member,
            _ => {}
        }
    }
    count > max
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
mod tests {
    use std::sync::Arc;

    use tempfile::TempDir;

    use super::*;
    use crate::Linter;

    fn load(dir: &Path, schema: &str) -> Result<Schema, SchemaError> {
        let path = dir.join("s.json");
        fs::write(&path, schema).unwrap();
        Schema::load(&path)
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
        let sandbox = Sandbox {
            root: PathBuf::new(),
        };
        let per_value = cost::check(&schema, "file:///s.json", sandbox).unwrap();
        // A sequence that holds `values` values, itself included
        let over = |values: usize, item: Value| {
            let documents = [Value::Sequence(vec![item; values - 1])];
            over_budget(&validator, per_value, &documents)
        };
        // Only objects need the names, so strings match and empty mappings do not
        let valid = || Value::String(String::new());
        let invalid = || Value::Mapping(fast_yaml_core::Mapping::new());

        let listed = MAX_REPORTED_APPLICATIONS / 1000;
        assert_eq!(over(listed, invalid()), None);
        let reason = over(listed + 1, invalid()).unwrap();
        assert!(reason.contains("does not match the schema"), "{reason}");
        assert_eq!(over(listed + 1, valid()), None);

        let validated = MAX_FILE_APPLICATIONS / 1000;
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
        let per_value = |schema: &Json| {
            let sandbox = Sandbox {
                root: PathBuf::new(),
            };
            cost::check(schema, "file:///s.json", sandbox).unwrap()
        };
        // The mapping and its 10 values, then its 10 keys as well
        let values = per_value(&serde_json::json!({"additionalProperties": {}}));
        assert!(!holds_more_than(&documents, values, 11));
        assert!(holds_more_than(&documents, values, 10));
        let keys = per_value(&serde_json::json!({"propertyNames": {}}));
        assert!(!holds_more_than(&documents, keys, 21));
        assert!(holds_more_than(&documents, keys, 20));
    }

    #[test]
    fn retained_bytes_are_exceeded_only_beyond_their_estimate() {
        let schema = serde_json::json!({"items": {"pattern": "abcdefghij"}});
        let sandbox = Sandbox {
            root: PathBuf::new(),
        };
        let per_value = cost::check(&schema, "file:///s.json", sandbox).unwrap();
        assert_eq!((per_value.cost(), per_value.longest()), (1, 10));
        let documents = [Value::Sequence(vec![Value::String("x".repeat(100))])];
        // The sequence: 64 + 10; its item: (64 + 100) * 2 + 21 + 10
        let estimate = 74 + 359;
        assert!(!retains_more_than(&documents, per_value, estimate));
        assert!(retains_more_than(&documents, per_value, estimate - 1));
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
}
