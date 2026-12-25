//! The `schema` rule: validation of documents against a JSON Schema.
//!
//! Not a member of the built-in rule table, so the bindings never offer it. It reports nothing
//! unless [`LintConfig::schema`](crate::LintConfig::schema) holds a loaded [`Schema`].

mod cost;
mod error_bytes;
mod failures;
mod ids;
mod meter;
mod missing;
mod patterns;
mod scans;

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fast_yaml_core::events::{Event, EventItem};
use fast_yaml_core::fs::DisplayPath;
use fast_yaml_core::limits::{ParseLimits, StreamBudget};
use fast_yaml_core::{NormalizedInput, Parser, Value, resolve_scalar, value_to_json};
use jsonschema::error::ValidationErrorKind;
use jsonschema::paths::LocationSegment;
use jsonschema::{
    Draft, PatternCache, PatternOptions, Registry, RegistryBuilder, Resource, Retrieve, Uri,
    ValidationError, Validator,
};
use serde_json::Value as Json;

use crate::config::{CustomRuleCode, RuleConfigError};
use crate::echo::{MESSAGE_LIMIT, echo, echo_display};
use crate::rules::schema::error_bytes::ERROR_BYTES;
use crate::rules::schema::meter::{MeteredSchema, Run};
use crate::rules::schema::patterns::PatternBudget;
use crate::rules::schema::scans::Charge;
use crate::rules::{LintRule, RuleId, SourceRule};
use crate::scan::lint_load_options;
use crate::source::offset::ByteRange;
use crate::{DiagnosticSink, Finding, LintConfig, LintContext, OneBased, Severity};

/// Largest schema file read, the root one and each referenced one.
const MAX_SCHEMA_BYTES: u64 = 4 << 20;
/// The most schemas one path of a document may nest for it to be validated through the meter,
/// which bounds work and not the stack, of which jsonschema takes a few KiB for each schema in a
/// debug build. A tagged union nests about 4 for each level of a document.
const MAX_METERED_NESTING: usize = 256;
/// Most subschema applications one file may need against a confined schema.
const MAX_FILE_APPLICATIONS: usize = 50_000_000;
/// Most bytes that the patterns, formats and other length-dependent checks of a confined schema
/// may scan in one file, rescans included. Each costs at most a fixed time per byte at its weight;
/// the patterns that cannot are refused when the schema is loaded.
const MAX_FILE_SCAN_BYTES: usize = 512 << 20;
/// Most applications of an invalid file whose violations are listed: unlike a mere validity
/// check, listing keeps an error, hundreds of bytes, for nearly every failed application, and
/// takes time for each.
const MAX_REPORTED_APPLICATIONS: usize = 2_000_000;
/// Most applications and scanned bytes that listing the errors of an invalid file once may take:
/// half of the file bounds, as the file is listed twice.
const MAX_LISTING_APPLICATIONS: usize = MAX_FILE_APPLICATIONS / 2;
const MAX_LISTING_SCAN_BYTES: usize = MAX_FILE_SCAN_BYTES / 2;
/// Most bytes of referenced files read again after a failed build, to resolve what it did not and
/// to find a duplicate id.
const MAX_RECOVERY_BYTES: u64 = 16 * MAX_SCHEMA_BYTES;
/// [`MAX_RECOVERY_BYTES`] of a confined schema, which a checked-out project chooses, so that
/// recovering it takes no more memory than before (#975).
const MAX_CONFINED_RECOVERY_BYTES: u64 = MAX_SCHEMA_BYTES;
/// Most bytes of referenced files for which the failing `$ref` to report is sought, which reads
/// and crawls them several times.
const MAX_REREAD_BYTES: u64 = MAX_SCHEMA_BYTES;
/// jsonschema keeps a copy of the instance, path and pattern per failed combinator branch.
const MAX_LISTED_BYTES: usize = 1 << 30;
/// Schemas on the stack of the active marking visits of `unevaluated*`, scanned at each visit,
/// that cost one more application.
const STACK_PER_APPLICATION: usize = 64;
/// Bytes of a member name, hashed at each marking visit of its mapping, or compared with names of
/// `properties` or of merged `allOf` branches, that cost one more scanned byte.
const NAME_BYTES_PER_UNIT: usize = 32;
/// Memory of one copied value beyond its text.
const NODE_BYTES: usize = 64;
const REGEX_BACKTRACK_LIMIT: usize = 1_000_000;
/// What the scanned bytes of a file are, in the refusals.
const SCANNED: &str = "bytes scanned by pattern, format and other length-dependent checks";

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
    /// The schema does not compile, including a `$ref` that is refused and an `$id` that two
    /// different schemas are declared under, in one of its files or in two, and a schema that
    /// makes the validator panic.
    ///
    /// Of several `$ref`s that fail, the one whose URI sorts first is reported, and of several
    /// unknown meta-schemas, that of the file that sorts first.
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
/// with what the schemas that can apply at its path cost, and a mapping with one application more
/// for each of their `patternProperties` patterns, even an empty one.
/// A file whose values would together need more than 50 000 000 applications, or be read for more
/// than 512 MiB in all by patterns, formats, content and length checks, `const`, `enum`,
/// `uniqueItems` and, for integers too long for 64 bits, the numeric keywords, is validated only
/// for as long as what it reads keeps within the bounds it is over: every read is counted as the
/// most applications, or scanned bytes, that one value of the file can need, so that it is
/// accepted if it matches, and reported instead if the reads run out. Such a file is not validated
/// at all if one path of it could nest more than 256 schemas, or if reading each of its values
/// once is already past the 512 MiB. A file is also reported if it does not match its schema and
/// is over one of those two bounds, needs more than 2 000 000 applications, would be read for more
/// than 256 MiB, as listing the errors reads it again, or has a document whose errors are
/// estimated to hold more than 1 GiB. A file that does not match is also
/// reported if listing its errors once needs more than 25 000 000 applications, counting that a
/// failing `anyOf` or `oneOf` applies everything below it once more. The scanned bytes include
/// each member name of a mapping, once for each time a subschema with `properties` looks it up:
/// one unit and one more for every 8 names, and the bytes of long names that differ only in the
/// middle. `format: regex` is also charged for every pair of a group name and a group, and a
/// name or number of the schema longer than 64 bytes costs further applications. The values
/// that `unevaluatedProperties` and `unevaluatedItems` validate again are counted again in both
/// budgets, and the walks that mark what they cover are charged by the schemas they visit and
/// by every member name or item they read there. A schema whose patterns would need more than
/// 512 MiB to compile and match, or a pattern that no bounded state machine can search, is
/// refused at load, the files it references included. After a failed first build, what the
/// referenced files hold is resolved only while they total at most 4 MiB, not the 64 MiB of a
/// schema that is not confined.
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
/// the rest of the file system. A schema that declares different schemas under one `$id`, in
/// one file or in two, is refused.
///
/// An `$id` embedded in a referenced file resolves too, unless only a JSON pointer leads to it,
/// as one under a keyword that holds no subschema, which the refusal then says, or the
/// referenced files total more than 64 MiB, 4 MiB for a confined schema.
pub struct Schema {
    validator: Validator,
    /// Set for a confined schema only, whose work per file is budgeted.
    confined: Option<Box<Confined>>,
}

/// What budgeting the work of a confined schema takes.
struct Confined {
    cost: cost::CostModels,
    metered: MeteredSchema,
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
        let patterns = within.is_some().then_some(budget);
        let compiled = Compiled::new(path, &canonical, schema, patterns.as_ref())?;
        let checked = patterns
            .map(|patterns| {
                compiled
                    .check_cost(&canonical, &root, &patterns)
                    .map_err(|reason| SchemaError::Costly {
                        path: path.to_owned(),
                        reason,
                    })
            })
            .transpose()?;
        let Compiled {
            validator,
            schema,
            cache,
            ..
        } = compiled;
        let confined = checked.map(|(cost, registry)| {
            let metered = MeteredSchema::new(schema, file_uri(&canonical), registry, cache);
            Box::new(Confined { cost, metered })
        });
        Ok(Self {
            validator,
            confined,
        })
    }
}

/// [`cost::check`] of a confined schema in the directory `root`. The files it reads are compiled
/// by the metered validator, and can have changed since they were charged, so they are charged to
/// `patterns` again.
fn check_cost(
    schema: &Json,
    uri: &str,
    root: PathBuf,
    known: &[(String, Resource)],
    patterns: &PatternBudget,
) -> Result<(cost::CostModels, Registry<'static>), CostRefusal> {
    let refused = |reason| CostRefusal {
        reason,
        unresolved: false,
    };
    patterns.charge(schema).map_err(refused)?;
    let files = Sandbox {
        root,
        patterns: Some(patterns.clone()),
        ids: None,
        read: None,
    };
    let checked = cost::check(schema, uri, files, known);
    if let Some(reason) = patterns.refusal() {
        return Err(refused(reason));
    }
    checked.map_err(|refusal| CostRefusal {
        unresolved: matches!(refusal, cost::Refusal::Unresolved(_)),
        reason: echo_display(&refusal, 4 * MESSAGE_LIMIT),
    })
}

/// Why [`check_cost`] refused a schema.
#[derive(Debug, PartialEq)]
struct CostRefusal {
    reason: String,
    /// Whether a `$ref` found nothing.
    unresolved: bool,
}

/// A schema compiled from its files.
struct Compiled {
    validator: Validator,
    /// The root schema, its keys sorted if copies of one id differ in their order.
    schema: Json,
    /// The files registered ahead of the build, none if it read them as it went.
    known: Vec<(String, Resource)>,
    /// The compiled patterns of the validator.
    cache: PatternCache,
    /// The files retrieved for the builds.
    ids: ids::DeclaredIds,
}

impl Compiled {
    /// Compiles `schema`, the content of the file `canonical` that was named `path`. `patterns`
    /// is the budget of a confined schema.
    fn new(
        path: &Path,
        canonical: &Path,
        mut schema: Json,
        patterns: Option<&PatternBudget>,
    ) -> Result<Self, SchemaError> {
        let root = canonical.parent().map_or_default(Path::to_owned);
        let uri = file_uri(canonical);
        let confined = patterns.is_some();
        let recovery_bytes = if confined {
            MAX_CONFINED_RECOVERY_BYTES
        } else {
            MAX_RECOVERY_BYTES
        };
        let costly = |reason: String| SchemaError::Costly {
            path: path.to_owned(),
            reason,
        };
        if let Some(budget) = patterns {
            budget.charge(&schema).map_err(costly)?;
        }
        let ids = ids::DeclaredIds::new(&schema);
        if let Ok(served) = referencing::uri::from_str(&uri) {
            ids.declare(&served, canonical);
        }
        let files = Sandbox {
            root: root.clone(),
            patterns: patterns.cloned(),
            ids: Some(ids.clone()),
            read: None,
        };
        let cache = PatternCache::new();
        let built = compile(&schema, &uri, files, &cache, None);
        let mut read = if built.is_err() {
            read_after_failure(&ids, &uri, &schema, &root, patterns).map_err(costly)?
        } else {
            0
        };
        let all_read = read <= recovery_bytes;
        // An id embedded in a referenced file resolves only once that file is registered, and
        // whichever of two reordered copies is kept, it prints alike once the keys are sorted
        let mut known = Vec::new();
        let mut rebuilt = false;
        let mut seek_first = read <= MAX_REREAD_BYTES;
        let mut built = built;
        // The second turn is for the files that the crawl of `referencing` passes over
        for completed in [false, true] {
            if completed {
                let declared = rebuilt
                    && is_unretrievable(&built)
                    && missing::declare(&ids, &uri, &schema, &root, &mut read, recovery_bytes);
                if !declared {
                    break;
                }
                seek_first = read <= MAX_REREAD_BYTES;
            }
            // Before the compile error, which can depend on the file that was kept
            let reordered = match all_read.then(|| ids.compare(canonical, &schema)) {
                Some(ids::Declarations::Clash(clash)) => {
                    return Err(SchemaError::Compile {
                        path: path.to_owned(),
                        message: clash.to_string(),
                    });
                }
                Some(ids::Declarations::Reordered) => true,
                Some(ids::Declarations::Alike) | None => false,
            };
            if !(all_read && (reordered || missed(&built, &ids, canonical, &schema))) {
                break;
            }
            rebuilt = true;
            let patterns = patterns.map(PatternBudget::fresh);
            let files = Sandbox {
                root: root.clone(),
                patterns: patterns.clone(),
                ids: None,
                read: None,
            };
            if reordered {
                schema.sort_all_objects();
            }
            known = read_known(&ids, &uri, &schema, &files, reordered);
            built = build_known(&schema, &uri, files, &cache, &known);
            if let Some(reason) = patterns.as_ref().and_then(PatternBudget::refusal) {
                return Err(costly(reason));
            }
        }
        let validator = built.map_err(|error| {
            let builds = Builds {
                schema: &schema,
                uri: &uri,
                known: &known,
                seek_first,
                rebuilt,
            };
            SchemaError::Compile {
                path: path.to_owned(),
                message: builds.message(&error, &root, &ids, canonical, confined),
            }
        })?;
        Ok(Self {
            validator,
            schema,
            known,
            cache,
            ids,
        })
    }

    /// [`check_cost`] of the confined schema, the file `canonical` in the directory `root`,
    /// against a fresh budget of `patterns`.
    fn check_cost(
        &self,
        canonical: &Path,
        root: &Path,
        patterns: &PatternBudget,
    ) -> Result<(cost::CostModels, Registry<'static>), String> {
        let uri = file_uri(canonical);
        let check = |known| {
            check_cost(
                &self.schema,
                &uri,
                root.to_owned(),
                known,
                &patterns.fresh(),
            )
        };
        let mut checked = check(&self.known);
        // The build resolved every `$ref` with the files it read, of which the check, following
        // another pointer into a file, can have missed some
        if self.known.is_empty() && checked.as_ref().is_err_and(|refusal| refusal.unresolved) {
            let budget = patterns.fresh();
            let files = Sandbox {
                root: root.to_owned(),
                patterns: Some(budget.clone()),
                ids: None,
                read: None,
            };
            let known = read_known(&self.ids, &uri, &self.schema, &files, false);
            if let Some(reason) = budget.refusal() {
                return Err(reason);
            }
            checked = check(&known);
        }
        checked.map_err(|refusal| refusal.reason)
    }
}

/// Reads what a failed build left unread of the files of `schema`, the document at `uri`, as
/// which it had read depends on the order of retrieval, and returns the bytes read. `Err` is what
/// `patterns`, the budget of a confined schema, refuses.
fn read_after_failure(
    ids: &ids::DeclaredIds,
    uri: &str,
    schema: &Json,
    root: &Path,
    patterns: Option<&PatternBudget>,
) -> Result<u64, String> {
    let read = read_rest(ids, uri, schema, root, patterns.is_some());
    // Which refusal for cost the build met first depends on the order of retrieval too
    if let Some(budget) = patterns
        && let Some(reason) =
            first_refusal(ids, uri, schema, root, &budget.fresh()).or_else(|| budget.refusal())
    {
        return Err(reason);
    }
    Ok(read)
}

/// Compiles `schema`, the document at `uri`, reading what is not in `registry` through `files`.
/// A confined schema is one whose files are charged for their patterns.
///
/// A panic of the build is returned as an error.
fn compile(
    schema: &Json,
    uri: &str,
    files: Sandbox,
    cache: &PatternCache,
    registry: Option<&Registry<'_>>,
) -> Result<Validator, ValidationError<'static>> {
    let confined = files.patterns.is_some();
    let mut options = jsonschema::options()
        .with_base_uri(uri.to_owned())
        .with_retriever(files)
        .with_pattern_cache(cache.clone());
    if let Some(registry) = registry {
        options = options.with_registry(registry);
    }
    // Backtracking is bounded per match only, which strings times patterns multiplies
    let options = if confined {
        options.with_pattern_options(confined_patterns())
    } else {
        options.with_pattern_options(
            PatternOptions::fancy_regex().backtrack_limit(REGEX_BACKTRACK_LIMIT),
        )
    };
    // `referencing` merges the anchors of two declarations of one URI, which `jsonschema` panics
    // on (#980). What the build shares with later ones recovers from poisoning.
    panic::catch_unwind(AssertUnwindSafe(|| options.build(schema))).unwrap_or_else(|_| {
        Err(ValidationError::custom(
            "the validator failed on this schema; look for an $id or $anchor declared twice",
        ))
    })
}

/// How the patterns of a confined schema are matched.
fn confined_patterns() -> PatternOptions<jsonschema::Regex> {
    PatternOptions::regex()
        .size_limit(patterns::ENGINE_BYTES)
        .dfa_size_limit(patterns::CACHE_BYTES)
}

/// Each file that `ids` was told of, but for the root schema at `uri`, read through `files`,
/// with the keys of its objects sorted if `sorted`. The root and every file read are charged to
/// the pattern budget of `files`, which keeps a refusal; a file that cannot be read is left out,
/// and the build reports it.
fn read_known(
    ids: &ids::DeclaredIds,
    uri: &str,
    schema: &Json,
    files: &Sandbox,
    sorted: bool,
) -> Vec<(String, Resource)> {
    if let Some(budget) = &files.patterns
        && budget.charge(schema).is_err()
    {
        return Vec::new();
    }
    let draft = Draft::default().detect(schema);
    let root = referencing::uri::from_str(uri).ok();
    ids.served()
        .into_iter()
        .filter(|(served, _)| Some(served) != root.as_ref())
        .filter_map(|(served, _)| {
            let mut file = files.retrieve(&served).ok()?;
            if sorted {
                file.sort_all_objects();
            }
            let resource = draft.detect(&file).create_resource(file);
            Some((served.as_str().to_owned(), resource))
        })
        .collect()
}

/// What `patterns` refuses first of the schema and then of each file of `ids` in the order of
/// their URIs.
///
/// Holds one file at a time, and parses each once however many URIs serve it.
fn first_refusal(
    ids: &ids::DeclaredIds,
    uri: &str,
    schema: &Json,
    root: &Path,
    patterns: &PatternBudget,
) -> Option<String> {
    let files = Sandbox {
        root: root.to_owned(),
        patterns: None,
        ids: None,
        read: None,
    };
    let root = referencing::uri::from_str(uri).ok();
    let mut costs = HashMap::new();
    let mut charge = |(served, file): (Uri<String>, PathBuf)| {
        if Some(&served) == root.as_ref() {
            return Ok(());
        }
        if let Some(&bytes) = costs.get(&file) {
            return patterns.spend(bytes);
        }
        let Ok(schema) = files.retrieve(&served) else {
            return Ok(());
        };
        costs.insert(file, patterns.charge(&schema)?);
        Ok(())
    };
    patterns
        .charge(schema)
        .and_then(|_| ids.served().into_iter().try_for_each(&mut charge))
        .err()
}

/// [`compile`] with the files of `known` and the schema registered ahead of the build.
fn build_known(
    schema: &Json,
    uri: &str,
    files: Sandbox,
    cache: &PatternCache,
    known: &[(String, Resource)],
) -> Result<Validator, ValidationError<'static>> {
    let registry = registry_of(schema, uri, files.clone(), known)?.prepare()?;
    compile(schema, uri, files, cache, Some(&registry))
}

/// A registry of the files of `known` and of `schema`, the document at `uri`, still to be given
/// what they refer to by `files`.
fn registry_of(
    schema: &Json,
    uri: &str,
    files: impl Retrieve + 'static,
    known: &[(String, Resource)],
) -> Result<RegistryBuilder<'static>, referencing::Error> {
    let draft = Draft::default().detect(schema);
    let mut registry = Registry::new()
        .draft(draft)
        .retriever(Arc::new(files) as Arc<dyn Retrieve>)
        .add(uri, draft.create_resource(schema.clone()))?
        // As the build of `jsonschema` does
        .skip_ignored_conditionals();
    for (served, resource) in known {
        registry = registry.add(served, resource.clone())?;
    }
    Ok(registry)
}

/// What the last build of a schema was made of.
struct Builds<'a> {
    schema: &'a Json,
    uri: &'a str,
    known: &'a [(String, Resource)],
    /// Whether the files read total at most [`MAX_REREAD_BYTES`].
    seek_first: bool,
    /// Whether it was [`build_known`], and not [`compile`] with nothing registered.
    rebuilt: bool,
}

impl Builds<'_> {
    /// What the build that `error` stopped is reported as. The schema is the file `canonical`,
    /// in the directory `root`.
    fn message(
        &self,
        error: &ValidationError<'_>,
        root: &Path,
        ids: &ids::DeclaredIds,
        canonical: &Path,
        confined: bool,
    ) -> String {
        let stopped = referencing_error(error);
        // Which of several failing references stopped it depends on the order of retrieval.
        // Telling the first reads every file, which is done only up to the cap on reading again
        let first = stopped
            .filter(|_| self.seek_first)
            .and_then(|stopped| match stopped {
                referencing::Error::Unretrievable { .. } => self.first_unretrievable(root),
                referencing::Error::InvalidUri(_) => ids.unreadable(canonical, self.schema),
                referencing::Error::UnknownSpecification { .. } => {
                    ids.unknown_dialect(canonical, self.schema)
                }
                _ => None,
            });
        // With the files registered, a declared id that is still missing is one they do not index
        let pointed = first
            .as_ref()
            .or(stopped)
            .filter(|_| self.rebuilt)
            .and_then(unretrievable_uri)
            .and_then(|missing| ids.pointed(canonical, self.schema, missing));
        let cause: &dyn fmt::Display = match (&pointed, &first) {
            (Some(pointed), _) => pointed,
            (None, Some(first)) => first,
            (None, None) => error,
        };
        let mut message = compile_message(self.schema, cause);
        if confined && pointed.is_none() && message.contains("regex") {
            message.push_str(
                " (a discovered config's schema may not use look-around or backreferences; \
                 pass --config or --schema)",
            );
        }
        message
    }

    /// [`failures::first_unretrievable`] of [`build_known`], in the directory `root`.
    fn first_unretrievable(&self, root: &Path) -> Option<referencing::Error> {
        let files = Sandbox {
            root: root.to_owned(),
            patterns: None,
            ids: None,
            read: None,
        };
        failures::first_unretrievable(&files, |files| {
            registry_of(self.schema, self.uri, files, self.known)?
                .prepare()
                .map(drop)
        })
    }
}

fn referencing_error<'a>(error: &'a ValidationError<'_>) -> Option<&'a referencing::Error> {
    match error.kind() {
        ValidationErrorKind::Referencing(error) => Some(error),
        _ => None,
    }
}

/// The URI that `error` found no resource for.
fn unretrievable_uri(error: &referencing::Error) -> Option<&str> {
    match error {
        referencing::Error::Unretrievable { uri, .. } => Some(uri),
        _ => None,
    }
}

/// Reads the files that a failed build did not get to, so that which ids are declared does not
/// depend on the order of retrieval, and returns the bytes read. Reading stops past
/// [`MAX_RECOVERY_BYTES`] unless `every` file is needed, as for the pattern budget of a confined
/// schema.
fn read_rest(ids: &ids::DeclaredIds, uri: &str, schema: &Json, root: &Path, every: bool) -> u64 {
    let read = Arc::new(AtomicU64::new(0));
    let files = Sandbox {
        root: root.to_owned(),
        patterns: None,
        ids: Some(ids.clone()),
        read: Some(Reads {
            bytes: Arc::clone(&read),
            last: if every { u64::MAX } else { MAX_RECOVERY_BYTES },
        }),
    };
    ids.declare_rest(uri, schema, files);
    read.load(Ordering::Relaxed)
}

/// Whether a file that `built` did not read can hold what a `$ref` or a custom `$schema` of the
/// schema, the file `canonical`, names.
fn missed<T>(
    built: &Result<T, ValidationError<'static>>,
    ids: &ids::DeclaredIds,
    canonical: &Path,
    schema: &Json,
) -> bool {
    match built.as_ref().err().and_then(referencing_error) {
        Some(referencing::Error::Unretrievable { .. }) => true,
        // Registering the files does not help a dialect that none of them declares
        Some(referencing::Error::UnknownSpecification { .. }) => {
            ids.unknown_dialect(canonical, schema).is_none()
        }
        _ => false,
    }
}

fn is_unretrievable<T>(built: &Result<T, ValidationError<'static>>) -> bool {
    built
        .as_ref()
        .err()
        .and_then(referencing_error)
        .and_then(unretrievable_uri)
        .is_some()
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
#[derive(Clone)]
struct Sandbox {
    root: PathBuf,
    /// Charged with the patterns of each file served, for a confined schema.
    patterns: Option<PatternBudget>,
    /// Told the URIs of each file served, where a duplicate is to be refused.
    ids: Option<ids::DeclaredIds>,
    /// Counts the bytes of the files, and refuses those past [`Reads::last`].
    read: Option<Reads>,
}

#[derive(Clone)]
struct Reads {
    bytes: Arc<AtomicU64>,
    /// The most bytes the files are read up to.
    last: u64,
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
            decoded.trim_prefix('/')
        } else {
            &decoded
        };
        let target = Path::new(decoded).canonicalize()?;
        if !target.starts_with(&self.root) {
            return Err(refused().into());
        }
        let too_much = || "too many bytes of referenced files";
        let spent = |read: &Reads| read.bytes.load(Ordering::Relaxed) > read.last;
        if self.read.as_ref().is_some_and(spent) {
            return Err(too_much().into());
        }
        let text = read_bounded(&target)?;
        if let Some(read) = &self.read {
            read.bytes.fetch_add(text.len() as u64, Ordering::Relaxed);
            if spent(read) {
                return Err(too_much().into());
            }
        }
        let schema: Json = serde_json::from_slice(&text)?;
        if let Some(budget) = &self.patterns {
            budget.charge(&schema)?;
        }
        if let Some(ids) = &self.ids {
            ids.declare(uri, &target);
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
    if let Some(confined) = &schema.confined {
        let metered = Some(&confined.metered);
        match over_budget(&schema.validator, &confined.cost, metered, &documents) {
            Verdict::Validate => {}
            Verdict::Valid => return,
            Verdict::Refused(reason) => {
                let source = context.source_context();
                let span = source.span_at(source.line_start(OneBased::FIRST), 1);
                sink.push(Finding::new(
                    format!(
                        "schema validation refused: {reason} (discovered config); \
                         pass --config or --schema"
                    ),
                    span,
                ));
                return;
            }
        }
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

/// What the budgets of a confined schema allow for a file.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    /// Within the budgets, so the file is validated.
    Validate,
    /// Past a static bound, but `metered` found every document valid.
    Valid,
    /// Why the schema does not report on the file.
    Refused(String),
}

/// A static bound of a file, which a meter can go past.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    Applications,
    Scans,
}

impl Bound {
    /// What a file over it needs more than.
    fn of_file(self) -> String {
        let limit = match self {
            Self::Applications => schema_applications(MAX_FILE_APPLICATIONS),
            Self::Scans => format!("{MAX_FILE_SCAN_BYTES} {SCANNED}"),
        };
        format!("the file needs more than {limit}")
    }

    /// What listing the errors of a file over it needs more than.
    fn of_listing(self) -> String {
        match self {
            Self::Applications => schema_applications(MAX_REPORTED_APPLICATIONS),
            Self::Scans => format!("{MAX_LISTING_SCAN_BYTES} {SCANNED}"),
        }
    }
}

/// A file over a static bound, as a meter is to take it on.
struct Excess {
    /// The bound a refusal names unless the units ran out: applications before scans.
    first: Bound,
    /// The bound that leaves the meter the fewer units.
    tighter: Bound,
    units: usize,
}

impl Excess {
    /// `None` if the file is within both bounds. `merged` and `merged_bytes` are what the schema
    /// adds to them whatever the file.
    fn of(usage: &Usage, merged: usize, merged_bytes: usize) -> Option<Self> {
        // A bound that the static charge is within needs no units: the charge already proves it
        let applications = (usage.file_applications.saturating_add(merged) > MAX_FILE_APPLICATIONS)
            .then(|| {
                MAX_FILE_APPLICATIONS.saturating_sub(merged) / usage.value_applications.max(1)
            });
        let scans = (usage.scanned_bytes.saturating_add(merged_bytes) > MAX_FILE_SCAN_BYTES)
            .then(|| MAX_FILE_SCAN_BYTES.saturating_sub(merged_bytes) / usage.value_scans.max(1));
        let first = if applications.is_some() {
            Bound::Applications
        } else {
            Bound::Scans
        };
        let (tighter, units) = match (applications, scans) {
            (None, None) => return None,
            (Some(applications), Some(scans)) if scans < applications => (Bound::Scans, scans),
            (Some(applications), _) => (Bound::Applications, applications),
            // Caps the length of the run only
            (None, Some(scans)) => (Bound::Scans, scans.min(MAX_FILE_APPLICATIONS)),
        };
        Some(Self {
            first,
            tighter,
            units,
        })
    }
}

/// Whether the cost of `documents` is within the budgets. A file past a static bound, of
/// applications or of scanned bytes, is validated by `metered`, which counts what is read, unless
/// validating it could nest more than [`MAX_METERED_NESTING`] schemas, or its values scanned once
/// each are past [`MAX_FILE_SCAN_BYTES`].
fn over_budget(
    validator: &Validator,
    cost: &cost::CostModels,
    metered: Option<&MeteredSchema>,
    documents: &[Value],
) -> Verdict {
    let usage = usage(&cost.validity, documents);
    let merged = cost.merges.comparisons / cost::NAMES_PER_UNIT;
    let merged_bytes = cost.merges.bytes / NAME_BYTES_PER_UNIT;
    // Each bound examined is an application, and the walk was cut short, so nothing else of it
    // says what a meter may take on
    if usage.too_many_bounds {
        return Verdict::Refused(Bound::Applications.of_file());
    }
    if let Some(excess) = Excess::of(&usage, merged, merged_bytes) {
        let mut refused = excess.first;
        // A walk that stopped at the scans left values out of the charges of one value
        if let Some(metered) = metered
            && usage.once_scanned.saturating_add(merged_bytes) <= MAX_FILE_SCAN_BYTES
            && usage.nesting <= MAX_METERED_NESTING
        {
            match metered.run(documents, excess.units) {
                Run::Valid => return Verdict::Valid,
                Run::Invalid => return not_listed(&excess.first.of_listing()),
                Run::Exhausted => refused = excess.tighter,
                Run::Unknown => {}
            }
        }
        // The file is named only when it is over the bound without what the schema adds
        let alone = match refused {
            Bound::Applications => usage.file_applications > MAX_FILE_APPLICATIONS,
            Bound::Scans => usage.scanned_bytes > MAX_FILE_SCAN_BYTES,
        };
        return Verdict::Refused(if alone {
            refused.of_file()
        } else {
            "the `allOf` branches of the schema list too many member names".to_owned()
        });
    }
    let listing = if usage.listed_applications > MAX_REPORTED_APPLICATIONS {
        Bound::Applications.of_listing()
    } else if let Some(listing) = over_listing_budget(&cost.listing, documents) {
        listing
    } else if usage.document_bytes > MAX_LISTED_BYTES {
        format!("{MAX_LISTED_BYTES} bytes of errors")
    } else {
        return Verdict::Validate;
    };
    // A document without a JSON form is one diagnostic, whatever the schema
    let invalid = documents
        .iter()
        .any(|value| value_to_json(value).is_ok_and(|json| !validator.is_valid(&json)));
    if invalid {
        not_listed(&listing)
    } else {
        Verdict::Validate
    }
}

fn schema_applications(count: usize) -> String {
    format!("{count} schema applications")
}

/// The refusal of a file that does not match, whose errors would take more than `bound` to list.
fn not_listed(bound: &str) -> Verdict {
    Verdict::Refused(format!(
        "the file does not match the schema, and listing why needs more than {bound}"
    ))
}

/// The bound that listing the errors of `documents` once could pass, if they do not match.
fn over_listing_budget(listing: &cost::CostModel, documents: &[Value]) -> Option<String> {
    let usage = usage(listing, documents);
    if usage.too_many_bounds || usage.file_applications > MAX_LISTING_APPLICATIONS {
        Some(format!("{MAX_LISTING_APPLICATIONS} schema applications"))
    } else if usage.scanned_bytes > MAX_LISTING_SCAN_BYTES {
        Some(Bound::Scans.of_listing())
    } else {
        None
    }
}

/// What validating a file can cost. Applications and scanned bytes, which are time, sum over the
/// file and count every rescan and marking visit; listed errors hold what the schemas apply once,
/// and are dropped once a document is reported, so their bytes are the largest of any one
/// document.
#[derive(Debug, Default, PartialEq, Eq)]
struct Usage {
    file_applications: usize,
    /// Applications without the rescans of `unevaluated*`, which keep no errors.
    listed_applications: usize,
    /// The most applications one value needs with no walk from outside it, a key being a value
    /// of its own.
    value_applications: usize,
    /// The most schemas on one path of a document, from its root to a value or its key, which
    /// validating it holds on the stack at once.
    nesting: usize,
    document_bytes: usize,
    /// Bytes of strings and keys the schemas scan, which is time of its own: a scan costs by
    /// length, not by application.
    scanned_bytes: usize,
    /// The most bytes one value and its key are scanned for with no walk from outside it.
    value_scans: usize,
    /// The sum of those over the values. Past [`MAX_FILE_SCAN_BYTES`] the walk stops, and the
    /// other counts cover only what it reached.
    once_scanned: usize,
    /// The walk stopped, having examined more length bounds than [`MAX_FILE_APPLICATIONS`]; the
    /// other counts cover only what it reached.
    too_many_bounds: bool,
}

/// One value still to be charged.
struct Pending<'v, 'm> {
    value: &'v Value,
    state: &'m cost::State,
    /// How often `unevaluated*` walks rescan the value.
    walks: usize,
    /// The state of the key the value is under, if keys are validated, and its walks.
    key_state: Option<(&'m cost::State, usize)>,
    /// Units read of the key the value is under, by `patternProperties`, `propertyNames` and the
    /// marking visits of its mapping; of an item, by those of its array.
    key_scans: Charge,
    /// Schemas on the stack of the marking visits of the enclosing values.
    stack: usize,
    /// The schemas of its ancestors, which are on the stack while it is validated.
    nesting: usize,
    /// Summed cost of the ancestors.
    above: usize,
    /// Length of its path, and of the key it is under as an error copies it.
    path: usize,
    key: usize,
}

const fn kind_of(value: &Value) -> cost::Kind {
    match value {
        Value::Sequence(_) => cost::Kind::Sequence,
        Value::Mapping(_) | Value::Set(_) => cost::Kind::Mapping,
        _ => cost::Kind::Scalar,
    }
}

/// Bytes `text` takes inside a JSON string, the form an `unevaluatedItems` error keeps the items
/// it names in.
fn json_len(text: &str) -> usize {
    text.bytes()
        .map(|byte| match byte {
            b'"' | b'\\' | 0x08 | b'\t' | b'\n' | 0x0C | b'\r' => 2,
            0..0x20 => 6,
            _ => 1,
        })
        .sum()
}

/// The strings and keys of `value` in bytes, and its nodes, which comparing or hashing it reads.
fn subtree(value: &Value) -> (usize, usize) {
    let mut pending = vec![value];
    let (mut bytes, mut nodes) = (0_usize, 0_usize);
    let key_bytes = |key: &Value| key.key_text().map_or(0, |key| key.len());
    while let Some(value) = pending.pop() {
        nodes = nodes.saturating_add(1);
        match value {
            Value::String(text) => bytes = bytes.saturating_add(text.len()),
            Value::BigInt(int) => bytes = bytes.saturating_add(int.canonical().len()),
            Value::Sequence(items) => pending.extend(items),
            Value::Mapping(entries) => {
                for (key, value) in entries {
                    bytes = bytes.saturating_add(key_bytes(key));
                    pending.push(value);
                }
            }
            Value::Set(members) => {
                for key in members {
                    bytes = bytes.saturating_add(key_bytes(key));
                    nodes = nodes.saturating_add(1);
                }
            }
            _ => {}
        }
    }
    (bytes, nodes)
}

/// Bytes the schemas scan to validate one value: a string by its keywords, an array or object by
/// those that compare or hash it whole, and its key by the `patternProperties` of the mapping it
/// is in and by the `propertyNames`. A container is charged its nodes as well as its bytes: it is
/// walked here to size it, once for each of its ancestors that is sized too.
fn scan_bytes(pending: &Pending<'_, '_>) -> Charge {
    let state = pending.state;
    let walks = pending.walks;
    let value = match pending.value {
        Value::String(text) => state.string_scans(text, walks),
        Value::BigInt(int) => {
            let digits = int.canonical().len();
            Charge::of(walks, |walks| state.number_reads(digits, walks))
        }
        Value::Sequence(_) if state.sequence_reads(walks) != (0, 0) => {
            let (bytes, nodes) = subtree(pending.value);
            let units = bytes.saturating_add(nodes.saturating_mul(scans::NODE_UNITS));
            Charge::of(walks, |walks| {
                let (unique, compared) = state.sequence_reads(walks);
                units
                    .saturating_mul(unique)
                    .saturating_add(bytes.saturating_add(nodes).saturating_mul(compared))
            })
        }
        Value::Mapping(_) | Value::Set(_) if state.mapping_reads(walks) != 0 => {
            let (bytes, nodes) = subtree(pending.value);
            Charge::of(walks, |walks| {
                bytes
                    .saturating_add(nodes)
                    .saturating_mul(state.mapping_reads(walks))
            })
        }
        _ => Charge::default(),
    };
    value.plus(pending.key_scans)
}

/// The length bounds examined to charge the text of one value, and the keys of what it holds.
fn bounds_examined(model: &cost::CostModel, pending: &Pending<'_, '_>) -> usize {
    let keys = match pending.value {
        Value::Mapping(entries) => entries.len(),
        Value::Set(members) => members.len(),
        Value::String(_) => return pending.state.length_bounds(),
        _ => return 0,
    };
    pending.state.keys().map_or(0, |names| {
        keys.saturating_mul(model.state(names.state).length_bounds())
    })
}

/// Queues what `parent` holds, each value with the state and the walks that apply to it.
fn queue_children<'v, 'm>(
    pending: &mut Vec<Pending<'v, 'm>>,
    model: &'m cost::CostModel,
    parent: &Pending<'v, 'm>,
    through: usize,
) {
    let (state, walks, path) = (parent.state, parent.walks, parent.path);
    let nesting = parent.nesting.saturating_add(state.depth());
    let keys = state
        .keys()
        .map(|keys| (model.state(keys.state), keys.walks(walks)));
    let kind = kind_of(parent.value);
    let stack = if state.visits(kind, walks) == 0 {
        parent.stack
    } else {
        parent.stack.saturating_add(state.depth())
    };
    // `/` and, at worst, every byte of the key escaped
    let member = |value, name: &Value| {
        let name = name.key_text();
        let name = name.as_deref().unwrap_or_default();
        let next = state.member(name);
        let scanned = Charge::of(walks, |walks| {
            let (lookups, compared) = state.member_lookups(walks);
            let compared = if name.len() > cost::INLINE_NAME_BYTES {
                compared / NAME_BYTES_PER_UNIT
            } else {
                0
            };
            let visits = state.visits(kind, walks);
            name.len()
                .saturating_mul(state.key_patterns(walks))
                .saturating_add(lookups)
                .saturating_add(compared)
                .saturating_add(visits.saturating_mul(1 + name.len() / NAME_BYTES_PER_UNIT))
        });
        let names = keys.map_or_else(Charge::default, |(names, walks)| {
            names.string_scans(name, walks)
        });
        Pending {
            value,
            state: model.state(next.state),
            walks: next.walks(walks),
            key_state: keys,
            key_scans: scanned.plus(names),
            stack,
            nesting,
            above: through,
            path: path + 2 * name.len() + 1,
            key: json_len(name),
        }
    };
    match parent.value {
        Value::Sequence(items) => {
            let visits = Charge::of(walks, |walks| state.visits(kind, walks));
            pending.extend(items.iter().enumerate().map(|(index, value)| {
                let next = state.item(index);
                Pending {
                    value,
                    state: model.state(next.state),
                    walks: next.walks(walks),
                    key_state: None,
                    key_scans: visits,
                    stack,
                    nesting,
                    above: through,
                    path: path + 21,
                    key: 0,
                }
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

/// The usage of `documents`, each value charged with the cost of its state: its applications, and
/// the bytes its errors and those of its ancestors, which copy it, could hold. Stops once the
/// values scanned once each are over [`MAX_FILE_SCAN_BYTES`]. Past [`MAX_FILE_APPLICATIONS`], or
/// that many scanned bytes with rescans, it goes on, as such a file can still be validated through
/// a meter, until the length bounds examined pass that too: a bound that does not count a string
/// takes time and charges nothing.
fn usage(model: &cost::CostModel, documents: &[Value]) -> Usage {
    let mut usage = Usage::default();
    let mut pending = Vec::new();
    let mut bounds = 0_usize;
    for document in documents {
        let (mut applications, mut listed) = (0_usize, 0_usize);
        let (mut bytes, mut scanned) = (0_usize, 0_usize);
        pending.push(Pending {
            value: document,
            state: model.state(model.root()),
            walks: 0,
            key_state: None,
            key_scans: Charge::default(),
            stack: 0,
            nesting: 0,
            above: 0,
            path: 0,
            key: 0,
        });
        while let Some(next) = pending.pop() {
            let kind = kind_of(next.value);
            let stack = next.stack.saturating_add(next.state.depth());
            let visits = next.state.visits(kind, next.walks);
            let own = next
                .state
                .visits(kind, 0)
                .saturating_mul(1 + stack / STACK_PER_APPLICATION)
                .saturating_add(next.state.applications(kind, 0));
            let name = next
                .key_state
                .map_or(0, |(names, _)| names.applications(cost::Kind::Scalar, 0));
            usage.value_applications = usage.value_applications.max(own).max(name);
            let key_depth = next.key_state.map_or(0, |(names, _)| names.depth());
            usage.nesting = usage.nesting.max(
                next.nesting
                    .saturating_add(next.state.depth().max(key_depth)),
            );
            applications = applications
                .saturating_add(next.state.applications(kind, next.walks))
                .saturating_add(visits.saturating_mul(1 + stack / STACK_PER_APPLICATION));
            listed = listed.saturating_add(next.state.cost());
            if let Some((names, walks)) = next.key_state {
                applications =
                    applications.saturating_add(names.applications(cost::Kind::Scalar, walks));
                listed = listed.saturating_add(names.cost());
            }
            let scans = scan_bytes(&next);
            scanned = scanned.saturating_add(scans.walked);
            usage.value_scans = usage.value_scans.max(scans.once);
            usage.once_scanned = usage.once_scanned.saturating_add(scans.once);
            if usage.once_scanned > MAX_FILE_SCAN_BYTES {
                usage.file_applications = usage.file_applications.saturating_add(applications);
                usage.scanned_bytes = usage.scanned_bytes.saturating_add(scanned);
                return usage;
            }
            let text = match next.value {
                Value::String(text) => json_len(text),
                Value::BigInt(int) => int.canonical().len(),
                Value::Float(float) => float.to_string().len(),
                _ => 0,
            };
            // A value is part of the subtree of each of its ancestors and itself
            let through = next.above.saturating_add(next.state.cost());
            let copied = (NODE_BYTES + next.key).saturating_add(text);
            bytes = bytes
                .saturating_add(copied.saturating_mul(through))
                .saturating_add(
                    (ERROR_BYTES + next.path + next.state.longest())
                        .saturating_mul(next.state.cost()),
                );
            if let Some((names, _)) = next.key_state {
                // Errors of `propertyNames` copy the key
                bytes = bytes.saturating_add(
                    (ERROR_BYTES + NODE_BYTES + next.key + next.path + names.longest())
                        .saturating_mul(names.cost()),
                );
            }
            bounds = bounds.saturating_add(bounds_examined(model, &next));
            if bounds > MAX_FILE_APPLICATIONS {
                usage.too_many_bounds = true;
                return usage;
            }
            queue_children(&mut pending, model, &next, through);
        }
        usage.file_applications = usage.file_applications.saturating_add(applications);
        usage.listed_applications = usage.listed_applications.saturating_add(listed);
        usage.scanned_bytes = usage.scanned_bytes.saturating_add(scanned);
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
mod version_tests;

#[cfg(test)]
mod tests {
    use std::assert_matches;
    use std::fmt::Write as _;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tempfile::TempDir;

    use super::*;
    use crate::Linter;

    fn load(dir: &Path, schema: &str) -> Result<Schema, SchemaError> {
        let path = dir.join("s.json");
        fs::write(&path, schema).unwrap();
        Schema::load(&path)
    }

    /// The model of a validity check.
    fn cost_model(schema: &Json) -> cost::CostModel {
        cost_models(schema).validity
    }

    fn cost_models(schema: &Json) -> cost::CostModels {
        let sandbox = Sandbox {
            root: PathBuf::new(),
            patterns: None,
            ids: None,
            read: None,
        };
        cost::check(schema, "file:///s.json", sandbox, &[])
            .unwrap()
            .0
    }

    /// The refusal of the static bounds alone, without the meter.
    fn static_refusal(
        validator: &Validator,
        cost: &cost::CostModels,
        documents: &[Value],
    ) -> Option<String> {
        match over_budget(validator, cost, None, documents) {
            Verdict::Refused(reason) => Some(reason),
            Verdict::Validate | Verdict::Valid => None,
        }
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
        let model = cost_models(&schema);
        // Two sequences that hold `values` values besides themselves, and cost 1 each: one
        // document alone would reach the bytes bound first
        let over = |values: usize, item: Value| {
            let half = |len| Value::Sequence(vec![item.clone(); len]);
            let documents = [half(values / 2), half(values - values / 2)];
            static_refusal(&validator, &model, &documents)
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
        let model = cost_models(&schema);
        let invalid = Value::Mapping(fast_yaml_core::Mapping::new());
        let document = Value::Sequence(vec![invalid; MAX_REPORTED_APPLICATIONS / 1000 * 3 / 4]);
        let one = std::slice::from_ref(&document);
        assert_eq!(static_refusal(&validator, &model, one), None);
        let two = [document.clone(), document];
        let reason = static_refusal(&validator, &model, &two).unwrap();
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
        let reason = static_refusal(&validator, &cost_models(&schema), &documents).unwrap();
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
                state = model.state(next.state);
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
        assert_eq!(model.state(keys.state).cost(), 4);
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
        let model = &schema.confined.as_ref().unwrap().cost;
        assert_eq!(static_refusal(&schema.validator, model, &documents), None);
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

    /// Seeking the first reads every file without a total, so it keeps to the cap on reading.
    #[test]
    fn the_first_failing_ref_is_sought_only_under_the_cap_on_reading() {
        let dir = tempfile::tempdir().unwrap();
        let canonical = dir.path().join("s.json");
        let uri = file_uri(&canonical);
        let schema = serde_json::json!({"allOf": [{"$ref": "urn:aaa"}, {"$ref": "urn:zzz"}]});
        let ids = ids::DeclaredIds::new(&schema);
        let error = jsonschema::validator_for(&serde_json::json!({"$ref": "urn:zzz"})).unwrap_err();
        for (seek_first, named) in [(true, "urn:aaa"), (false, "urn:zzz")] {
            let builds = Builds {
                schema: &schema,
                uri: &uri,
                known: &[],
                seek_first,
                rebuilt: false,
            };
            let message = builds.message(&error, dir.path(), &ids, &canonical, false);
            assert!(message.contains(named), "{seek_first}: {message}");
        }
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
        assert_matches!(load(dir.path(), &huge), Err(SchemaError::Read { .. }));
        assert_matches!(
            load(dir.path(), "type: object"),
            Err(SchemaError::Json { .. })
        );
    }

    #[test]
    fn patterns_are_charged_by_the_length_of_what_they_scan() {
        let pattern_bytes = |schema: &Json, yaml: &str| {
            let documents = Parser::parse_all(yaml).unwrap();
            usage(&cost_model(schema), &documents).scanned_bytes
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
            pattern_bytes(&serde_json::json!({"items": {"minLength": 3}}), "[abcd]"),
            4
        );
        // The bytes alone show that `abcd` holds at least one code point
        assert_eq!(
            pattern_bytes(&serde_json::json!({"items": {"minLength": 1}}), "[abcd]"),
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
        let model = cost_models(&schema);
        let document = |len: usize| [Value::String("a".repeat(len))];
        // Nine patterns over 56 MiB, then over 57 MiB; the limit is 512 MiB
        assert_eq!(
            static_refusal(&validator, &model, &document(56 << 20)),
            None
        );
        let reason = static_refusal(&validator, &model, &document(57 << 20)).unwrap();
        assert_eq!(
            reason,
            format!(
                "the file needs more than {MAX_FILE_SCAN_BYTES} bytes scanned by pattern, format and \
                 other length-dependent checks"
            )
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
            refused.message.contains("bytes scanned by pattern"),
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
        assert_matches!(
            &error,
            SchemaError::Costly { reason, .. } if reason.contains("to compile"),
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

    /// A file is parsed once however many URIs serve it, and is still charged for each.
    #[test]
    fn a_file_is_charged_once_for_each_uri_that_serves_it() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = root.join("a.json");
        fs::write(&file, r#"{"pattern":"^[a-z]{100}$"}"#).unwrap();
        let schema = serde_json::json!({});
        let uri = file_uri(&root.join("s.json"));
        let ids = ids::DeclaredIds::new(&schema);
        for query in 1..=3 {
            let served = format!("{}?{query}", file_uri(&file));
            ids.declare(&referencing::uri::from_str(&served).unwrap(), &file);
        }
        let one = PatternBudget::default()
            .charge(&serde_json::json!({"pattern": "^[a-z]{100}$"}))
            .unwrap();
        for (limit, refused) in [(3 * one, false), (3 * one - 1, true)] {
            let budget = PatternBudget::with_limit(limit);
            let refusal = first_refusal(&ids, &uri, &schema, &root, &budget);
            assert_eq!(refusal.is_some(), refused, "{limit}: {refusal:?}");
        }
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
        assert_matches!(
            &error,
            SchemaError::Costly { reason, .. } if reason.contains("to compile"),
            "{error}"
        );
    }

    #[test]
    fn a_pattern_whose_searches_would_thrash_is_refused_at_load() {
        let dir = TempDir::new().unwrap();
        for source in ["[ab]*a[ab]{20}c|q", "[a-z]{3000}x"] {
            let schema = patterns_schema(1, |_| source.to_owned());
            let error = confined(dir.path(), &schema).unwrap_err();
            assert_matches!(
                &error,
                SchemaError::Costly { reason, .. } if reason.contains("bounded rate"),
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
        assert_matches!(
            confined(dir.path(), &schema),
            Err(SchemaError::Costly { .. }),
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
        let model = cost_models(&schema);
        let key = |len: usize| {
            let entries: fast_yaml_core::Mapping =
                std::iter::once((Value::String("k".repeat(len)), Value::Null)).collect();
            [Value::Mapping(entries)]
        };
        // Nine patterns over 56 MiB of key, then over 57 MiB
        assert_eq!(static_refusal(&validator, &model, &key(56 << 20)), None);
        let reason = static_refusal(&validator, &model, &key(57 << 20)).unwrap();
        assert!(reason.contains("bytes scanned by pattern"), "{reason}");
    }

    #[test]
    fn listing_the_errors_of_an_invalid_file_scans_it_twice() {
        let patterns: Vec<Json> = (0..9)
            .map(|_| serde_json::json!({"pattern": "^[a-z]*$"}))
            .collect();
        let schema = serde_json::json!({"allOf": patterns});
        let validator = jsonschema::validator_for(&schema).unwrap();
        let model = cost_models(&schema);
        // 40 MiB x 9 patterns is within the budget, but above half of it
        let valid = [Value::String("a".repeat(40 << 20))];
        assert_eq!(static_refusal(&validator, &model, &valid), None);
        let invalid = [Value::String("A".repeat(40 << 20))];
        let reason = static_refusal(&validator, &model, &invalid).unwrap();
        assert!(reason.contains("listing why needs more than"), "{reason}");
    }

    /// Applications of a value of `kind` without extra walks, at the root of `schema`.
    fn root_applications(schema: &Json, kind: cost::Kind) -> usize {
        let model = cost_model(schema);
        model.state(model.root()).applications(kind, 0)
    }

    fn all_of(branches: usize) -> Json {
        serde_json::json!({
            "unevaluatedProperties": false,
            "allOf": vec![serde_json::json!({"type": "object"}); branches]
        })
    }

    /// The charges follow the path jsonschema takes: contributions check each part once, a
    /// marking walk validates it again, and both are charged past 64 parts.
    #[test]
    fn the_walks_charged_follow_how_the_unevaluated_keyword_is_evaluated() {
        let mapping = cost::Kind::Mapping;
        // Each part once more for its condition
        assert_eq!(root_applications(&all_of(64), mapping), 1 + 64 * 2);
        // A marking walk and the conditions
        assert_eq!(root_applications(&all_of(65), mapping), 1 + 65 * 3);
        let marking = serde_json::json!({
            "unevaluatedProperties": false,
            "anyOf": [{"type": "object"}]
        });
        assert_eq!(root_applications(&marking, mapping), 1 + 2);
        let items = serde_json::json!({"unevaluatedItems": false, "allOf": [{}]});
        assert_eq!(root_applications(&items, cost::Kind::Sequence), 1 + 2);
        assert_eq!(root_applications(&items, mapping), 2);
        assert_eq!(root_applications(&all_of(1), cost::Kind::Sequence), 2);
        assert_eq!(root_applications(&all_of(1), cost::Kind::Scalar), 2);
    }

    #[test]
    fn the_walks_of_what_a_value_holds_are_affine_in_its_own() {
        let inner = serde_json::json!({
            "unevaluatedProperties": {},
            "allOf": [{"properties": {"a": {}}}]
        });
        let model = cost_model(&serde_json::json!({
            "unevaluatedProperties": {},
            "allOf": [inner]
        }));
        let member = model.state(model.root()).member("a");
        assert_eq!(
            [member.walks(0), member.walks(1), member.walks(2)],
            [3, 6, 9]
        );
    }

    /// `levels` of `unevaluatedProperties` and `allOf` around `inner`.
    fn nest(mut inner: Json, levels: usize) -> Json {
        for _ in 0..levels {
            inner = serde_json::json!({"unevaluatedProperties": {}, "allOf": [inner]});
        }
        inner["$schema"] = "https://json-schema.org/draft/2020-12/schema".into();
        inner
    }

    fn refusal_of(schema: &Json, document: &Value) -> Option<String> {
        let validator = jsonschema::validator_for(schema).unwrap();
        static_refusal(
            &validator,
            &cost_models(schema),
            std::slice::from_ref(document),
        )
    }

    fn yaml(text: &str) -> Value {
        Parser::parse_str(text).unwrap().unwrap()
    }

    #[test]
    fn nested_unevaluated_is_refused_before_it_takes_exponential_time() {
        let integers = yaml(&format!(
            "a: [{}]",
            (0..20_000)
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",")
        ));
        let leaf = serde_json::json!(
            {"properties": {"a": {"items": {"type": "integer", "minimum": 0}}}}
        );
        for (levels, refused) in [(8, false), (10, true), (12, true)] {
            let mut schema = nest(serde_json::json!({"$ref": "#/$defs/leaf"}), levels);
            schema["$defs"] = serde_json::json!({"leaf": leaf.clone()});
            assert_eq!(
                refusal_of(&schema, &integers).is_some(),
                refused,
                "{levels}"
            );
        }
        for (levels, refused) in [(6, false), (12, true)] {
            let schema = nest(leaf.clone(), levels);
            assert_eq!(
                refusal_of(&schema, &integers).is_some(),
                refused,
                "{levels}"
            );
        }
        let text = yaml(&format!("a: {}", "a".repeat(1 << 20)));
        for (levels, refused) in [(6, false), (8, true), (12, true)] {
            let mut schema = nest(serde_json::json!({"$ref": "#/$defs/leaf"}), levels);
            schema["$defs"] = serde_json::json!({"leaf": {"properties": {
                "a": {"pattern": "^[a-z]*$"},
                "child": {"$ref": "#/$defs/leaf"}
            }}});
            assert_eq!(refusal_of(&schema, &text).is_some(), refused, "{levels}");
        }
        // A `!!set` reaches the validator as an object, so it is charged as one
        let keys: Vec<String> = (0..4000).map(|i| format!("x{i:0>255}")).collect();
        let schema = nest(serde_json::json!({"type": "object"}), 12);
        let set = yaml(&format!("!!set\n? {}\n", keys.join("\n? ")));
        let mapping = yaml(&format!("{}: 1\n", keys.join(": 1\n")));
        let model = cost_model(&schema);
        let applications =
            |value: &Value| usage(&model, std::slice::from_ref(value)).file_applications;
        assert_eq!(applications(&set), applications(&mapping));
        assert!(refusal_of(&schema, &set).is_some());
    }

    #[test]
    fn a_shared_closure_is_refused_without_scanning_each_path() {
        let mut definitions = serde_json::Map::new();
        for i in 0..26 {
            let next = serde_json::json!({"$ref": format!("#/$defs/n{}", i + 1)});
            definitions.insert(format!("n{i}"), serde_json::json!({"allOf": [next, next]}));
        }
        definitions.insert("n26".into(), serde_json::json!({}));
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "unevaluatedProperties": false,
            "$ref": "#/$defs/n0",
            "$defs": definitions
        });
        let sandbox = Sandbox {
            root: PathBuf::new(),
            patterns: None,
            ids: None,
            read: None,
        };
        let started = std::time::Instant::now();
        assert_eq!(
            cost::check(&schema, "file:///s.json", sandbox, &[]).unwrap_err(),
            cost::Refusal::TooComplex
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    /// Types that extend a `$ref`ed base and close it, `composed` as `own` says.
    fn recursive_types(types: usize, own: impl Fn(usize, Json) -> Json) -> Json {
        let mut definitions = serde_json::Map::new();
        for i in 0..types {
            let mut properties = serde_json::Map::new();
            properties.insert(
                format!("b{i}_name"),
                serde_json::json!({"type": "string", "pattern": "^[a-z]+$"}),
            );
            for j in 0..types {
                properties.insert(
                    format!("c{j}"),
                    serde_json::json!({"$ref": format!("#/$defs/t{j}")}),
                );
            }
            let next = serde_json::json!({"$ref": format!("#/$defs/t{}", (i + 1) % types)});
            properties.insert(
                "list".into(),
                serde_json::json!({"type": "array", "items": next}),
            );
            definitions.insert(
                format!("b{i}"),
                serde_json::json!({"type": "object", "properties": properties}),
            );
            let mut node = own(i, serde_json::json!({"$ref": format!("#/$defs/b{i}")}));
            node["unevaluatedProperties"] = false.into();
            definitions.insert(format!("t{i}"), node);
        }
        serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$ref": "#/$defs/t0",
            "$defs": definitions
        })
    }

    /// The tree of those types; `stray` adds an unknown key to every node.
    fn tree(types: usize, depth: usize, fan: usize, stray: bool) -> Value {
        fn node(kind: usize, types: usize, depth: usize, fan: usize, stray: bool) -> Json {
            let mut members = serde_json::Map::new();
            members.insert(format!("b{kind}_name"), "abc".into());
            if stray {
                members.insert("stray".into(), 1.into());
            }
            if depth > 0 {
                for child in 0..fan.min(types) {
                    members.insert(
                        format!("c{child}"),
                        node(child, types, depth - 1, fan, stray),
                    );
                }
                let next = (kind + 1) % types;
                let list = (0..fan)
                    .map(|_| node(next, types, depth - 1, fan, stray))
                    .collect();
                members.insert("list".into(), Json::Array(list));
            }
            Json::Object(members)
        }
        value_of(node(0, types, depth, fan, stray))
    }

    /// Built, not parsed: a tree this large on one line is over the parser's scan-ahead limit.
    pub(super) fn value_of(json: Json) -> Value {
        match json {
            Json::Object(members) => Value::Mapping(
                members
                    .into_iter()
                    .map(|(name, value)| (Value::String(name), value_of(value)))
                    .collect(),
            ),
            Json::Array(items) => Value::Sequence(items.into_iter().map(value_of).collect()),
            Json::String(text) => Value::String(text),
            Json::Number(number) => Value::Int(number.as_i64().unwrap()),
            Json::Bool(flag) => Value::Bool(flag),
            Json::Null => Value::Null,
        }
    }

    #[test]
    fn recursive_types_closed_with_unevaluated_are_within_every_budget() {
        let all_of_and_sibling = |i: usize, base: Json| {
            if i.is_multiple_of(2) {
                serde_json::json!({"allOf": [base]})
            } else {
                base
            }
        };
        let if_then = |i: usize, base: Json| serde_json::json!({"if": {"required": [format!("b{i}_name")]}, "then": base});
        for (types, depth, fan) in [(1, 10, 2), (4, 6, 4), (8, 5, 5)] {
            for schema in [
                recursive_types(types, all_of_and_sibling),
                recursive_types(types, if_then),
            ] {
                assert_eq!(refusal_of(&schema, &tree(types, depth, fan, false)), None);
            }
        }
        let schema = recursive_types(1, all_of_and_sibling);
        for levels in [24, 200] {
            let chain = (0..levels).fold(
                serde_json::json!({"b0_name": "abc"}),
                |inner, _| serde_json::json!({"b0_name": "abc", "c0": inner}),
            );
            assert_eq!(refusal_of(&schema, &value_of(chain)), None, "{levels}");
        }
        // As before the rescans were charged: listed up to the bytes its errors would hold
        assert_eq!(refusal_of(&schema, &tree(1, 7, 2, true)), None);
        let reason = refusal_of(&schema, &tree(1, 10, 2, true)).unwrap();
        assert!(reason.contains("1073741824 bytes of errors"), "{reason}");
    }

    /// A tagged union that closes recursion with `anyOf`/`oneOf` is charged as a marking walk,
    /// which grows with each level, past the static bound. What the validator reads grows far
    /// more slowly, so the meter accepts a level more, up to the scan budget.
    #[test]
    fn recursion_composed_with_one_of_is_charged_as_a_marking_walk() {
        let schema = recursive_types(
            1,
            |_, base| serde_json::json!({"oneOf": [base, {"type": "null"}]}),
        );
        assert_eq!(refusal_of(&schema, &tree(1, 6, 2, false)), None);
        assert!(refusal_of(&schema, &tree(1, 9, 2, false)).is_some());

        let dir = TempDir::new().unwrap();
        let loaded = confined(dir.path(), &schema.to_string()).unwrap();
        let compiled = loaded.confined.as_ref().unwrap();
        let metered = Some(&compiled.metered);
        let verdict = |depth| {
            let documents = [tree(1, depth, 2, false)];
            over_budget(&loaded.validator, &compiled.cost, metered, &documents)
        };
        assert_eq!(verdict(9), Verdict::Valid);
        assert!(matches!(verdict(10), Verdict::Refused(reason) if reason.contains("applications")));

        // A value without a JSON form is refused, and is no mismatch
        let documents = [tree(1, 9, 2, false), yaml(".nan")];
        let without_form = over_budget(&loaded.validator, &compiled.cost, metered, &documents);
        assert!(
            matches!(&without_form, Verdict::Refused(reason)
                if reason.starts_with("the file needs more than 50000000")),
            "{without_form:?}"
        );

        // The metered validator reads no file, so it compiles what the cost check read
        fs::write(dir.path().join("t.json"), schema.to_string()).unwrap();
        let split = confined(dir.path(), r#"{"$ref": "t.json"}"#).unwrap();
        fs::remove_file(dir.path().join("t.json")).unwrap();
        let compiled = split.confined.as_ref().unwrap();
        let documents = [tree(1, 9, 2, false)];
        assert_eq!(compiled.metered.run(&documents, usize::MAX), Run::Valid);
    }

    #[test]
    fn a_meter_gets_its_units_from_the_bounds_the_file_is_over() {
        use Bound::{Applications, Scans};
        let excess = |file_applications, value_applications, scanned_bytes, value_scans, merged| {
            let usage = Usage {
                file_applications,
                value_applications,
                scanned_bytes,
                value_scans,
                ..Usage::default()
            };
            Excess::of(&usage, merged, 0).map(|e| (e.first, e.tighter, e.units))
        };
        let (apps, scans) = (MAX_FILE_APPLICATIONS, MAX_FILE_SCAN_BYTES);
        let over = |bound, units| Some((bound, bound, units));
        for (found, expected) in [
            (excess(apps, 10, scans, 10, 0), None),
            (
                excess(apps + 1, 10, scans, 1 << 20, 0),
                over(Applications, apps / 10),
            ),
            // What the schema adds takes the file over, and is not left to the meter
            (
                excess(apps, 10, 0, 0, 1000),
                over(Applications, (apps - 1000) / 10),
            ),
            (
                excess(apps, 10, scans + 1, 1 << 20, 0),
                over(Scans, scans >> 20),
            ),
            // Capped: a value scanned for one byte would give more units than there are
            (excess(0, 10, scans + 1, 1, 0), over(Scans, apps)),
            (
                excess(apps + 1, 10, scans + 1, 1 << 20, 0),
                Some((Applications, Scans, scans >> 20)),
            ),
            (
                excess(apps + 1, 1000, scans + 1, 10, 0),
                over(Applications, apps / 1000),
            ),
        ] {
            assert_eq!(found, expected);
        }
    }

    #[test]
    fn values_scanned_once_past_the_bound_are_not_metered() {
        let patterns: Vec<Json> = (0..150)
            .map(|_| serde_json::json!({"pattern": "^[a-z]*$"}))
            .collect();
        let schema = serde_json::json!({"items": {"allOf": patterns}});
        let dir = TempDir::new().unwrap();
        let loaded = confined(dir.path(), &schema.to_string()).unwrap();
        let compiled = loaded.confined.as_ref().unwrap();
        let documents = [Value::Sequence(vec![Value::String("a".repeat(1 << 20)); 8])];

        let found = usage(&compiled.cost.validity, &documents);
        assert_eq!(found.value_scans, 150 << 20);
        // The walk stopped at the fourth string of the eight
        assert_eq!(found.once_scanned, 4 * (150 << 20));

        let metered = Some(&compiled.metered);
        let verdict = over_budget(&loaded.validator, &compiled.cost, metered, &documents);
        assert_eq!(verdict, Verdict::Refused(Bound::Scans.of_file()));
        assert!(!compiled.metered.is_built());
    }

    /// Over both bounds, a long string leaves the scans the fewer units, which then run out.
    #[test]
    fn a_meter_out_of_units_names_the_bound_that_gave_fewer() {
        let schema = recursive_types(
            1,
            |_, base| serde_json::json!({"oneOf": [base, {"type": "null"}]}),
        );
        let dir = TempDir::new().unwrap();
        let loaded = confined(dir.path(), &schema.to_string()).unwrap();
        let compiled = loaded.confined.as_ref().unwrap();
        let metered = Some(&compiled.metered);
        let chain = |leaf: usize| {
            value_of((0..30).fold(
                serde_json::json!({"b0_name": "a".repeat(leaf)}),
                |inner, _| serde_json::json!({"b0_name": "abc", "c0": inner}),
            ))
        };
        let verdict = |documents: &[Value]| {
            let found = usage(&compiled.cost.validity, documents);
            assert!(found.file_applications > MAX_FILE_APPLICATIONS, "{found:?}");
            assert!(found.scanned_bytes > MAX_FILE_SCAN_BYTES, "{found:?}");
            over_budget(&loaded.validator, &compiled.cost, metered, documents)
        };
        assert_eq!(verdict(&[chain(1)]), Verdict::Valid);
        assert_eq!(
            verdict(&[chain(8 << 20)]),
            Verdict::Refused(Bound::Scans.of_file())
        );
        // No units ran out for a document without a JSON form, so applications come first
        assert_eq!(
            verdict(&[yaml(".nan"), chain(8 << 20)]),
            Verdict::Refused(Bound::Applications.of_file())
        );
    }

    #[test]
    fn a_file_past_the_static_bound_is_not_metered_past_the_nesting_limit() {
        let mut definitions = serde_json::Map::new();
        for i in 0..MAX_METERED_NESTING {
            let next = serde_json::json!({"$ref": format!("#/$defs/m{}", i + 1)});
            definitions.insert(format!("m{i}"), next);
        }
        definitions.insert(
            format!("m{MAX_METERED_NESTING}"),
            serde_json::json!({"allOf": vec![true; 9_000]}),
        );
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "items": {"$ref": "#/$defs/m0"},
            "$defs": definitions
        });
        let dir = TempDir::new().unwrap();
        let loaded = confined(dir.path(), &schema.to_string()).unwrap();
        let compiled = loaded.confined.as_ref().unwrap();
        let documents = [value_of(Json::Array(vec![Json::Null; 6_000]))];

        let found = usage(&compiled.cost.validity, &documents);
        assert!(found.file_applications > MAX_FILE_APPLICATIONS);
        assert!(found.nesting > MAX_METERED_NESTING);
        assert!(found.nesting < MAX_METERED_NESTING + 8, "{}", found.nesting);

        let metered = Some(&compiled.metered);
        let verdict = over_budget(&loaded.validator, &compiled.cost, metered, &documents);
        assert!(matches!(verdict, Verdict::Refused(reason) if reason.contains("applications")));
        assert!(!compiled.metered.is_built());
    }

    fn on_stack<T: Send>(bytes: usize, run: impl FnOnce() -> T + Send) -> T {
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(bytes)
                .spawn_scoped(scope, run)
                .unwrap()
                .join()
                .unwrap()
        })
    }

    /// The meter builds its validator when a file needs it, on whatever thread lints the file,
    /// and building recurses as deep as the schema nests, reached by the file or not.
    #[test]
    fn a_file_metered_on_a_worker_stack_builds_a_deeply_nested_schema() {
        let mut definitions = serde_json::Map::new();
        for i in 0..300 {
            let next = serde_json::json!({"$ref": format!("#/$defs/m{}", i + 1)});
            definitions.insert(
                format!("m{i}"),
                serde_json::json!({"unevaluatedProperties": {}, "if": next}),
            );
        }
        definitions.insert("m300".into(), serde_json::json!({}));
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "properties": {"deep": {"$ref": "#/$defs/m0"}},
            "$defs": definitions
        });
        let dir = TempDir::new().unwrap();
        // The thread of the CLI, which loads the schema
        let loaded = on_stack(8 << 20, || {
            confined(dir.path(), &schema.to_string()).unwrap()
        });
        let compiled = loaded.confined.as_ref().unwrap();
        let documents = [value_of(serde_json::json!({}))];
        let run = on_stack(2 << 20, || compiled.metered.run(&documents, usize::MAX));
        assert_eq!(run, Run::Valid);
    }

    /// A lone length bound that does not count a string scans nothing of it, so only the number of
    /// bounds examined says what walking the file costs past the static bound.
    #[test]
    fn a_walk_examining_too_many_length_bounds_stops_and_refuses() {
        let bounds: Vec<Json> = (0..9_000)
            .map(|i| serde_json::json!({"minLength": i + 2}))
            .collect();
        let strings = serde_json::json!({
            "items": {"items": {"$ref": "#/$defs/bounds"}},
            "$defs": {"bounds": {"allOf": bounds}}
        });
        let keys = serde_json::json!({
            "items": {"propertyNames": {"allOf": bounds}}
        });
        let aliased = |node: String| format!("- &a {node}\n{}", "- *a\n".repeat(199));
        let items = format!("[{}]", vec!["a"; 100].join(","));
        let names: Vec<String> = (0..100).map(|i| format!("k{i}: 1")).collect();
        let names = format!("{{{}}}", names.join(","));
        for (schema, node, refuse) in [(strings, items, true), (keys, names, false)] {
            let dir = TempDir::new().unwrap();
            let loaded = confined(dir.path(), &schema.to_string()).unwrap();
            let compiled = loaded.confined.as_ref().unwrap();
            let documents = [yaml(&aliased(node))];
            let walked = usage(&compiled.cost.validity, &documents);
            assert!(walked.too_many_bounds);
            assert!(
                walked.file_applications <= 2 * MAX_FILE_APPLICATIONS,
                "the walk went on for {} applications",
                walked.file_applications
            );
            // Once is enough for the verdict: each walk takes seconds in a debug build
            if refuse {
                let metered = Some(&compiled.metered);
                let verdict = over_budget(&loaded.validator, &compiled.cost, metered, &documents);
                assert!(
                    matches!(&verdict, Verdict::Refused(reason) if reason.contains("applications")),
                    "{verdict:?}"
                );
            }
        }
    }

    #[test]
    fn listing_counts_the_bytes_of_every_rescan() {
        let mut schema = nest(serde_json::json!({"$ref": "#/$defs/leaf"}), 1);
        schema["$defs"] =
            serde_json::json!({"leaf": {"properties": {"a": {"pattern": "^[a-z]*$"}}}});
        let model = cost_model(&schema);
        // Built, not parsed: a plain scalar this long is over the parser's scan-ahead limit
        let document = |text: String| {
            let entry = (Value::String("a".into()), Value::String(text));
            Value::Mapping(std::iter::once(entry).collect())
        };
        let scanned = |len: usize| usage(&model, &[document("a".repeat(len))]).scanned_bytes;
        let factor = scanned(1000) / 1000;
        assert!(factor > 1, "{factor}");
        // Within the budget as walked once, above half of it with the rescans
        let len = MAX_FILE_SCAN_BYTES / 2 / factor + 1;
        let invalid = document("A".repeat(len));
        let reason = refusal_of(&schema, &invalid).unwrap();
        assert!(
            reason.contains("listing why needs more than 268435456"),
            "{reason}"
        );
    }

    /// The bytes charged for the rescans of nested `unevaluatedProperties` take no longer each
    /// than a byte a `pattern` scans once: the charge is not below the work.
    #[test]
    fn a_rescanned_byte_takes_no_longer_than_it_is_charged() {
        let dir = TempDir::new().unwrap();
        let leaf = serde_json::json!({"properties": {"a": {"pattern": "^[a-z]*$"}}});
        let entry = (
            Value::String("a".into()),
            Value::String("a".repeat(1 << 20)),
        );
        let documents = [Value::Mapping(std::iter::once(entry).collect())];
        let json = value_to_json(&documents[0]).unwrap();
        // Best of three, per charged byte
        let per_byte = |schema: &Json| {
            let schema = confined(dir.path(), &schema.to_string()).unwrap();
            let charged =
                usage(&schema.confined.as_ref().unwrap().cost.validity, &documents).scanned_bytes;
            let taken = (0..3)
                .map(|_| {
                    let started = std::time::Instant::now();
                    assert!(schema.validator.is_valid(&json));
                    started.elapsed()
                })
                .min()
                .unwrap();
            taken.as_secs_f64() * 1e9 / f64::from(u32::try_from(charged).unwrap())
        };
        let once = per_byte(&leaf);
        let inline = per_byte(&nest(leaf.clone(), 6));
        let mut over_ref = nest(serde_json::json!({"$ref": "#/$defs/leaf"}), 6);
        over_ref["$defs"] = serde_json::json!({"leaf": leaf});
        let over_ref = per_byte(&over_ref);
        let allowed = once.mul_add(5.0, 1.0);
        assert!(
            inline <= allowed && over_ref <= allowed,
            "once {once}, inline {inline}, over a ref {over_ref} ns/byte"
        );
    }

    #[test]
    fn a_copied_string_is_measured_as_json_writes_it() {
        let text: String = (0_u8..0x80)
            .map(char::from)
            .chain("\u{e9}".chars())
            .collect();
        let written = serde_json::to_string(&text).unwrap();
        assert_eq!(json_len(&text), written.len() - 2);

        let model = cost_model(&serde_json::json!({}));
        let bytes = |document| usage(&model, &[document]).document_bytes;
        let keyed = |name: String| {
            let entry = (Value::String(name), Value::Null);
            Value::Mapping(std::iter::once(entry).collect())
        };
        let listed = |item: String| Value::Sequence(vec![Value::String(item)]);
        let (controls, plain) = ("\u{1}".repeat(100), "a".repeat(100));
        // Five bytes more for each, copied by the errors of the value and of what holds it
        let more = 5 * 100 * 2;
        assert_eq!(
            bytes(keyed(controls.clone())) - bytes(keyed(plain.clone())),
            more
        );
        assert_eq!(bytes(listed(controls)) - bytes(listed(plain)), more);
    }

    /// An `unevaluatedItems` error keeps the items as JSON, where a control character takes six
    /// bytes.
    #[test]
    fn errors_over_escaped_items_are_refused_by_the_bytes_they_hold() {
        let schema =
            serde_json::json!({"allOf": vec![serde_json::json!({"unevaluatedItems": false}); 200]});
        let document = Value::Sequence(vec![Value::String("\u{1}".repeat(1 << 20))]);
        let reason = refusal_of(&schema, &document).unwrap();
        assert!(reason.contains("bytes of errors"), "{reason}");
    }

    /// jsonschema loops over the `patternProperties` patterns of a mapping even when it is empty.
    #[test]
    fn a_pattern_property_costs_each_application_to_a_mapping() {
        let patterns: serde_json::Map<String, Json> = (0..100)
            .map(|i| (format!("^p{i}$"), serde_json::json!({})))
            .collect();
        let model = cost_model(&serde_json::json!({"patternProperties": patterns}));
        let applications = |document| usage(&model, &[yaml(document)]).file_applications;
        assert_eq!(applications("{}"), 101);
        assert_eq!(applications("a"), 1);
        assert_eq!(usage(&model, &[yaml("{}")]).listed_applications, 1);
    }

    /// `const` and `uniqueItems` read the members of a `!!set`, the digits of a long integer and
    /// the node of a float.
    #[test]
    fn sets_and_numbers_inside_a_compared_container_are_charged() {
        let document = yaml("[!!set {ab, c}, 123456789012345678901234567890, 1.5]");
        // The keys and the digits, then the array, the set, its two members and the numbers
        let (bytes, nodes) = (3 + 30, 6);
        for (schema, units) in [
            (serde_json::json!({"const": [1]}), bytes + nodes),
            (
                serde_json::json!({"uniqueItems": true}),
                2 * (bytes + scans::NODE_UNITS * nodes),
            ),
        ] {
            let scanned = usage(&cost_model(&schema), std::slice::from_ref(&document));
            assert_eq!(scanned.scanned_bytes, units, "{schema}");
        }
        let set = usage(
            &cost_model(&serde_json::json!({"const": {}})),
            &[yaml("!!set {ab, c}")],
        );
        assert_eq!(set.scanned_bytes, 3 + 3);
    }

    /// jsonschema walks every entry of `dependencies` and `dependentRequired` at each
    /// application, so one with an empty list is charged too.
    #[test]
    fn an_entry_with_an_empty_list_costs_each_application() {
        for keyword in ["dependencies", "dependentRequired"] {
            let entries: serde_json::Map<String, Json> = (0..100)
                .map(|i| (format!("p{i}"), serde_json::json!([])))
                .collect();
            let schema = serde_json::json!({keyword: entries});
            let charged = usage(&cost_model(&schema), &[yaml("{}")]).file_applications;
            assert!(charged > 100, "{keyword}: {charged}");
        }
    }

    /// Sizing a container walks it, so its nodes are charged even where it holds no string.
    #[test]
    fn a_compared_container_is_charged_for_its_nodes() {
        for (schema, document) in [
            (serde_json::json!({"const": [1]}), "[1, 2, 3]"),
            (
                serde_json::json!({"enum": [{"": 0}, 1]}),
                "{? 1 : 2, ? 3 : 4}",
            ),
        ] {
            let scanned = usage(&cost_model(&schema), &[yaml(document)]).scanned_bytes;
            assert!(scanned >= 3, "{document}: {scanned}");
        }
    }

    /// Without `unevaluated*`, `const`, `enum` and `uniqueItems` a container is not walked: only
    /// strings are charged, and no value more than once.
    #[test]
    fn a_schema_without_those_keywords_charges_no_container() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {"a": {"type": "array", "items": {"type": "string", "pattern": "^x"}}}
        });
        let usage = usage(&cost_model(&schema), &[yaml("{a: [xy, xyz]}")]);
        // The lookup of `a`, and the bytes of the two strings
        assert_eq!(usage.scanned_bytes, 1 + 5);
        assert_eq!(usage.file_applications, 4);
        assert_eq!(usage.listed_applications, 4);
    }

    fn big_integer(digits: usize) -> Value {
        Value::BigInt(fast_yaml_core::BigInt::parse(&"7".repeat(digits)).unwrap())
    }

    /// jsonschema compares each group name of a `format: regex` string with the earlier ones.
    #[test]
    fn the_names_of_a_regex_are_charged_quadratically() {
        let mut groups = String::new();
        for i in 0..20_000 {
            write!(groups, "(?<a{i}>x)").unwrap();
        }
        for schema in [
            serde_json::json!({"items": {"format": "regex"}}),
            serde_json::json!({"items": {"propertyNames": {"format": "regex"}}}),
        ] {
            let text = Value::String(groups.clone());
            let item = if schema["items"].get("format").is_some() {
                text
            } else {
                Value::Mapping(std::iter::once((text, Value::Null)).collect())
            };
            let reason = refusal_of(&schema, &Value::Sequence(vec![item])).unwrap();
            assert!(reason.contains("bytes scanned by pattern"), "{reason}");
        }
    }

    /// The numeric keywords parse the digits of a long integer each time they apply.
    #[test]
    fn a_long_integer_is_charged_by_its_digits() {
        for (keyword, checks) in [
            (serde_json::json!({"multipleOf": 3}), 1000),
            (serde_json::json!({"type": "integer"}), 1000),
            (serde_json::json!({"type": ["string", "integer"]}), 1000),
            (serde_json::json!({"minimum": 1}), 6000),
            (serde_json::json!({"const": 1}), 6000),
        ] {
            let schema = serde_json::json!({"items": {"allOf": vec![keyword.clone(); checks]}});
            let document = Value::Sequence(vec![big_integer(100_000)]);
            let reason = refusal_of(&schema, &document).unwrap();
            assert!(
                reason.contains("bytes scanned by pattern"),
                "{keyword}: {reason}"
            );
        }
    }

    /// A long name of the schema is hashed, and a long number parsed, at each application.
    #[test]
    fn a_long_literal_of_the_schema_costs_each_application() {
        let name = "a".repeat(1 << 20);
        let number: Json = serde_json::from_str(&format!("0.{}", "7".repeat(1 << 20))).unwrap();
        let document = Value::Sequence(vec![Value::Int(1); 5000]);
        for items in [
            serde_json::json!({"required": [name]}),
            serde_json::json!({"properties": {name.as_str(): {}}}),
            serde_json::json!({"dependentRequired": {name.as_str(): []}}),
            serde_json::json!({"const": number}),
            serde_json::json!({"enum": [number, 1]}),
            serde_json::json!({"minimum": number}),
        ] {
            let schema = serde_json::json!({"items": items});
            let reason = refusal_of(&schema, &document).unwrap();
            assert!(reason.contains("schema applications"), "{reason}");
        }
    }

    /// Errors of the numeric keywords copy the number of the schema, so listing them is bounded
    /// through the applications that number costs.
    #[test]
    fn listing_counts_the_long_numbers_its_errors_copy() {
        let number: Json = serde_json::from_str(&format!("0.{}", "7".repeat(1 << 20))).unwrap();
        let schema = serde_json::json!({"items": {"minimum": number}});
        let invalid = |count| Value::Sequence(vec![Value::Int(0); count]);
        assert_eq!(refusal_of(&schema, &invalid(10)), None);
        let reason = refusal_of(&schema, &invalid(200)).unwrap();
        assert!(
            reason.contains("listing why needs more than 2000000"),
            "{reason}"
        );
        let valid = Value::Sequence(vec![Value::Int(1); 200]);
        assert_eq!(refusal_of(&schema, &valid), None);
    }

    /// A xorshift generator, so that the cases are the same on every run.
    pub(super) struct Rng(u64);

    impl Rng {
        pub(super) fn new(seed: u64) -> Self {
            Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
        }

        pub(super) fn below(&mut self, bound: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) % bound
        }

        pub(super) fn one_in(&mut self, odds: u64) -> bool {
            self.below(odds) == 0
        }
    }

    /// A schema of the applicators the cost model follows, every object counted. A `$ref` only
    /// targets `$defs` from `from` on, so that no cycle applies in place; `properties` lift the
    /// limit, which makes the recursions.
    pub(super) fn random_schema(rng: &mut Rng, depth: u64, defs: u64, from: u64) -> Json {
        let mut schema = serde_json::json!({"x-count": true});
        if rng.one_in(3) {
            schema["type"] = "object".into();
        }
        if rng.one_in(5) {
            schema["required"] = serde_json::json!(["a"]);
        }
        if from < defs && rng.one_in(3) {
            schema["$ref"] = format!("#/$defs/d{}", from + rng.below(defs - from)).into();
        }
        for keyword in ["unevaluatedProperties", "unevaluatedItems"] {
            if rng.one_in(3) {
                schema[keyword] = if rng.one_in(3) {
                    false.into()
                } else {
                    serde_json::json!({"x-count": true})
                };
            }
        }
        let Some(depth) = depth.checked_sub(1) else {
            return schema;
        };
        let sub = |rng: &mut Rng| random_schema(rng, depth, defs, from);
        for keyword in ["allOf", "anyOf", "oneOf"] {
            if rng.one_in(4) {
                let listed = 1 + rng.below(2);
                schema[keyword] = (0..listed).map(|_| sub(rng)).collect();
            }
        }
        for keyword in ["not", "if"] {
            if rng.one_in(5) {
                schema[keyword] = sub(rng);
            }
        }
        if schema.get("if").is_some() {
            for keyword in ["then", "else"] {
                if rng.one_in(2) {
                    schema[keyword] = sub(rng);
                }
            }
        }
        if rng.one_in(5) {
            schema["dependentSchemas"]["a"] = sub(rng);
        }
        for keyword in ["contains", "items", "additionalProperties"] {
            if rng.one_in(5) {
                schema[keyword] = sub(rng);
            }
        }
        if rng.one_in(5) {
            schema["prefixItems"] = Json::Array(vec![sub(rng)]);
        }
        if rng.one_in(5) {
            schema["patternProperties"]["^a"] = sub(rng);
        }
        for name in ["a", "b", "c"] {
            if rng.one_in(4) {
                // A rare one, as more than a few make the schema branch too much to be accepted
                let from = if rng.one_in(8) { 0 } else { from };
                schema["properties"][name] = random_schema(rng, depth, defs, from);
            }
        }
        schema
    }

    pub(super) fn random_instance(rng: &mut Rng, depth: u64) -> Json {
        if depth == 0 || rng.one_in(5) {
            return 1.into();
        }
        if rng.one_in(3) {
            let items = rng.below(4);
            return (0..items)
                .map(|_| random_instance(rng, depth - 1))
                .collect();
        }
        let mut members = serde_json::Map::new();
        for name in ["a", "b", "c"] {
            if !rng.one_in(3) {
                members.insert(name.into(), random_instance(rng, depth - 1));
            }
        }
        Json::Object(members)
    }

    /// Counts the applications of the schema objects that hold it.
    pub(super) struct Count(pub(super) Arc<AtomicUsize>);

    impl<'i> jsonschema::Keyword<'i> for Count {
        fn validate(&self, instance: &'i Json) -> Result<(), ValidationError<'i>> {
            <Self as jsonschema::Keyword>::is_valid(self, instance);
            Ok(())
        }

        fn is_valid(&self, _: &'i Json) -> bool {
            self.0.fetch_add(1, Ordering::Relaxed);
            true
        }
    }

    fn counting_validator(schema: &Json) -> (Validator, Arc<AtomicUsize>) {
        let applications = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&applications);
        let validator = jsonschema::options()
            .with_keyword("x-count", move |_, _, _| {
                Ok(Box::new(Count(Arc::clone(&counter))))
            })
            .build(schema)
            .unwrap();
        (validator, applications)
    }

    /// The models bound a validity check, the listing of the errors of a valid document, and, for
    /// an invalid one, the listing of its errors: the applications jsonschema makes never exceed
    /// what is charged for them, visits left out.
    /// Marking visits cannot be counted from outside, so only the pinned schemas below guard them.
    ///
    /// Measured on jsonschema 0.66.1: measure again when it is bumped.
    #[test]
    fn counted_applications_stay_within_the_charge() {
        let (mut checked, mut valid, mut marked, mut repeated) = (0, 0, 0, 0);
        for seed in 0..3000 {
            let mut rng = Rng::new(seed);
            let defs = rng.below(4);
            let mut schema = random_schema(&mut rng, 2, defs, 0);
            for def in 0..defs {
                schema["$defs"][format!("d{def}")] = random_schema(&mut rng, 1, defs, def + 1);
            }
            schema["$schema"] = "https://json-schema.org/draft/2020-12/schema".into();
            let sandbox = Sandbox {
                root: PathBuf::new(),
                patterns: None,
                ids: None,
                read: None,
            };
            let Ok((models, _)) = cost::check(&schema, "file:///s.json", sandbox, &[]) else {
                continue;
            };
            let (validator, applications) = counting_validator(&schema);
            let model = models.validity;
            let listing = models.listing.without_visits();
            let root = model.state(model.root());
            let marks = [cost::Kind::Mapping, cost::Kind::Sequence]
                .into_iter()
                .any(|kind| root.visits(kind, 0) > 0);
            let model = model.without_visits();
            for _ in 0..4 {
                let instance = random_instance(&mut rng, 4);
                let document = value_of(instance.clone());
                let charged = usage(&model, std::slice::from_ref(&document)).file_applications;
                let relisted = usage(&listing, std::slice::from_ref(&document)).file_applications;
                if charged > 100_000 || relisted > 100_000 {
                    continue;
                }
                let assert_within = |check: &str, charged: usize| {
                    let made = applications.swap(0, Ordering::Relaxed);
                    assert!(
                        made <= charged,
                        "seed {seed}, {check}: {made} applications, {charged} charged\n\
                         {schema}\n{instance}"
                    );
                };
                let is_valid = validator.is_valid(&instance);
                assert_within("is_valid", charged);
                if is_valid {
                    assert_eq!(validator.iter_errors(&instance).count(), 0);
                    assert_within("iter_errors", charged);
                    valid += 1;
                } else {
                    assert!(validator.iter_errors(&instance).next().is_some());
                    assert_within("iter_errors of an invalid instance", relisted);
                    repeated += usize::from(relisted > charged);
                }
                checked += 1;
                marked += usize::from(marks);
            }
        }
        assert!(
            checked > 5000 && valid > 1000 && marked > 1000 && repeated > 500,
            "too few cases: {checked} checked, {valid} valid, {marked} with marking walks, \
             {repeated} charged for repeated listing"
        );
    }

    /// An `anyOf` beside an `if` leaves jsonschema on the contributions path, which checks the
    /// condition once for each `dependentSchemas` part.
    ///
    /// Measured on jsonschema 0.66.1: measure again when it is bumped.
    #[test]
    fn a_condition_checked_once_per_part_is_charged() {
        let counted = serde_json::json!({"x-count": true});
        // Each part evaluates a name of its own, so that none is folded into the others
        let parts: serde_json::Map<String, Json> = (0..60)
            .map(|i| {
                let mut part = counted.clone();
                part["properties"][format!("p{i}")] = counted.clone();
                (format!("d{i}"), part)
            })
            .collect();
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "x-count": true,
            "if": {"x-count": true, "allOf": vec![counted; 100]},
            "then": {"x-count": true, "dependentSchemas": parts},
            "anyOf": [true],
            "unevaluatedProperties": false
        });
        let (validator, applications) = counting_validator(&schema);
        // Not valid: nothing covers the member, which jsonschema must have to look for one
        assert!(!validator.is_valid(&serde_json::json!({"a": 1})));
        let made = applications.load(Ordering::Relaxed);
        let charged = usage(&cost_model(&schema), &[yaml("{a: 1}")]).file_applications;
        assert!(made > 6000, "the condition is no longer repeated: {made}");
        assert!(charged >= made, "{charged} charged, {made} made");
    }

    /// A marking walk follows `$ref`, `then`, `else` and `dependentSchemas` without validating
    /// them again, but listing the errors checks each once more below the keyword.
    ///
    /// Measured on jsonschema 0.66.1: measure again when it is bumped.
    #[test]
    fn a_followed_part_is_charged_its_check_below_a_marking_keyword() {
        let counted = serde_json::json!({"x-count": true});
        let part = serde_json::json!({"x-count": true, "allOf": vec![counted; 100]});
        for (applicator, instance) in [
            (
                serde_json::json!({"$ref": "#/$defs/part"}),
                serde_json::json!({}),
            ),
            (
                serde_json::json!({"if": true, "then": part}),
                serde_json::json!({}),
            ),
            (
                serde_json::json!({"if": false, "else": part}),
                serde_json::json!({}),
            ),
            (
                serde_json::json!({"dependentSchemas": {"a": part}}),
                serde_json::json!({"a": 1}),
            ),
        ] {
            let mut schema = applicator.clone();
            schema["x-count"] = true.into();
            schema["unevaluatedProperties"] = false.into();
            schema["allOf"] = serde_json::json!([{"unevaluatedProperties": true}]);
            schema["$defs"] = serde_json::json!({"part": part});
            let (validator, applications) = counting_validator(&schema);
            assert_eq!(validator.iter_errors(&instance).count(), 0);
            let made = applications.load(Ordering::Relaxed);
            let model = cost_model(&schema).without_visits();
            let charged = usage(&model, &[value_of(instance)]).file_applications;
            assert!(
                made <= charged,
                "{applicator}: {made} made, {charged} charged"
            );
        }
    }

    #[test]
    fn a_marking_visit_costs_an_application_on_a_shallow_stack() {
        let schema = serde_json::json!({"unevaluatedProperties": {}, "anyOf": [{}]});
        let applications = |model| usage(&model, &[yaml("{}")]).file_applications;
        // The schema and its branch each visit the mapping
        assert_eq!(
            applications(cost_model(&schema)),
            applications(cost_model(&schema).without_visits()) + 2
        );
    }

    /// jsonschema scans its stack of active visits at each visit, those of the enclosing values
    /// included.
    #[test]
    fn a_nested_marking_walk_is_charged_the_stack_of_the_enclosing_one() {
        let mut definitions: serde_json::Map<String, Json> = (0..40)
            .map(|i| {
                let next = format!("#/$defs/p{}", i + 1);
                (format!("p{i}"), serde_json::json!({"$ref": next}))
            })
            .collect();
        definitions.insert("p40".into(), serde_json::json!({}));
        let inner = serde_json::json!({
            "unevaluatedProperties": {}, "anyOf": [{}], "$ref": "#/$defs/p0"
        });
        let mapping = serde_json::json!({
            "unevaluatedProperties": {}, "anyOf": [{}], "$ref": "#/$defs/p0",
            "properties": {"a": inner}, "$defs": definitions
        });
        let sequence = serde_json::json!({
            "unevaluatedItems": {}, "$ref": "#/$defs/p0", "items": inner, "$defs": definitions
        });
        for (schema, empty, nested) in [(mapping, "{}", "{a: {}}"), (sequence, "[]", "[{}]")] {
            let model = cost_model(&schema);
            let root = model.state(model.root());
            let held = match empty {
                "{}" => root.member("a"),
                _ => root.item(0),
            };
            let inside = model.state(held.state);
            let visits = inside.visits(cost::Kind::Mapping, held.walks(0));
            // Only together do the two stacks reach the next step of the charge
            assert!(root.depth() < STACK_PER_APPLICATION && inside.depth() < STACK_PER_APPLICATION);
            assert!(root.depth() + inside.depth() >= STACK_PER_APPLICATION);
            assert!(visits > 0);

            let extra = |document: &str| {
                let charge = |model| usage(&model, &[yaml(document)]).file_applications;
                charge(cost_model(&schema)) - charge(cost_model(&schema).without_visits())
            };
            assert_eq!(extra(nested), extra(empty) + 2 * visits, "{nested}");
        }
    }

    /// Items under `outer` closing `allOf` levels around `closed` closed `$ref` levels and
    /// `plain` plain ones.
    fn marking_chain(outer: usize, closed: usize, plain: usize) -> Json {
        let mut definitions = serde_json::Map::new();
        for i in 0..plain {
            let next = format!("#/$defs/m{}", i + 1);
            definitions.insert(format!("m{i}"), serde_json::json!({"$ref": next}));
        }
        definitions.insert(format!("m{plain}"), serde_json::json!({}));
        for i in 0..closed {
            let next = if i + 1 == closed {
                "#/$defs/m0".to_owned()
            } else {
                format!("#/$defs/d{}", i + 1)
            };
            let level = serde_json::json!({"unevaluatedProperties": {}, "$ref": next});
            definitions.insert(format!("d{i}"), level);
        }
        let items = nest(serde_json::json!({"$ref": "#/$defs/d0"}), outer);
        serde_json::json!({"items": items, "$defs": definitions})
    }

    /// One empty object makes jsonschema 0.66.1 apply 31 468 subschemas and visit 876 649 to mark
    /// what they cover (measured with an instrumented build: measure again when it is bumped).
    #[test]
    fn the_marking_visits_of_followed_refs_are_charged() {
        let model = cost_model(&marking_chain(4, 40, 400));
        let charged = usage(&model, &[yaml("[{}]")]).file_applications;
        assert!(charged >= 908_000, "{charged}");
    }

    #[test]
    fn listing_charges_a_value_once_more_for_each_any_of_above_it() {
        let schema = serde_json::json!({
            "items": {"anyOf": [{"oneOf": [{"type": "integer"}]}]}
        });
        let models = cost_models(&schema);
        let document = [yaml("[x]")];
        // The sequence, then the three schemas of its item
        assert_eq!(usage(&models.validity, &document).file_applications, 4);
        // The item again for each of the two combinators: 1 + 2 + 3
        assert_eq!(usage(&models.listing, &document).file_applications, 7);
    }

    #[test]
    fn a_member_name_is_charged_the_properties_it_may_be_compared_with() {
        let properties = |names: &[String]| {
            let properties: serde_json::Map<String, Json> = names
                .iter()
                .map(|name| (name.clone(), serde_json::json!({})))
                .collect();
            serde_json::json!({"properties": properties})
        };
        let scanned = |schema: &Json, document: &str| {
            usage(&cost_model(schema), &[yaml(document)]).scanned_bytes
        };
        let short: Vec<String> = (0..20).map(|i| format!("p{i}")).collect();
        // Three members, each 1 + 20 / 8 units
        assert_eq!(scanned(&properties(&short), "{a: 1, b: 1, c: 1}"), 9);
        assert_eq!(scanned(&serde_json::json!({}), "{a: 1, b: 1, c: 1}"), 0);

        // Two names of 48 bytes alike in length and both ends, so 2 * 32 bytes to compare
        let long = |middle: char| format!("{0}{middle}{0}{1}", "n".repeat(23), 'n');
        let schema = properties(&[long('a'), long('b'), "p".to_owned()]);
        assert_eq!(scanned(&schema, &format!("{}: 1", long('c'))), 1 + 2);
        assert_eq!(scanned(&schema, "p: 1"), 1);
    }

    #[test]
    fn composed_names_are_charged_for_each_use() {
        const LONG: &str = "bbbbbbbbbbbbbbbbbbbb";
        // The `allOf` used `users` times
        let merges = |users: usize| {
            let mut defs = serde_json::Map::new();
            let mut properties = serde_json::Map::new();
            let base = serde_json::json!({"properties": {"a": true}});
            let own = serde_json::json!({"properties": {LONG: true}, "required": ["a"]});
            defs.insert("base".to_owned(), base);
            defs.insert(
                "h".to_owned(),
                serde_json::json!({"$id": "h", "$defs": {"own": own}, "allOf": [
                    {"properties": {"c": true}},
                    {"$ref": "#/$defs/own"}
                ]}),
            );
            for user in 0..users {
                let id = format!("r{user}");
                let held = serde_json::json!({"$id": id, "properties": {"v": {"$ref": "h"}}});
                defs.insert(id.clone(), held);
                properties.insert(id.clone(), serde_json::json!({"$ref": id}));
            }
            let schema = serde_json::json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "$id": "https://example.test/root",
                "$defs": defs,
                "properties": properties
            });
            cost_models(&schema).merges
        };
        let one = merges(1);
        // `c` with 1 name met, then `LONG` and the required `a` with 3, twice over for the margin
        assert_eq!(one.comparisons, 2 * (1 + 2 * 3));
        assert_eq!(one.bytes, 2 * LONG.len() * 3);
        assert_eq!(merges(5).comparisons, 5 * one.comparisons);
    }

    #[test]
    fn composed_names_are_charged_below_a_subschema_of_an_older_draft() {
        let composed = serde_json::json!([{"required": ["a"]}, {"required": ["b"]}]);
        // `x0` names `s/x0` here, as draft-04 reads `id`
        let nested = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": "https://example.test/root",
            "$defs": {"x0": {"$id": "x0"}, "h": {"$id": "s/x0", "allOf": composed}},
            "properties": {"q": {
                "$schema": "http://json-schema.org/draft-04/schema#",
                "id": "s/entry",
                "properties": {"x": {"$ref": "x0"}}
            }}
        });
        let plain = serde_json::json!({"allOf": composed});

        assert_eq!(cost_models(&nested).merges, cost_models(&plain).merges);
    }

    #[test]
    fn a_schema_with_too_much_to_read_is_refused_as_too_large() {
        let names: Vec<String> = (0..6000).map(|i| format!("n{i}")).collect();
        let users: Vec<Json> = (0..200)
            .map(|_| serde_json::json!({"allOf": [{"$ref": "#/$defs/names"}, {}]}))
            .collect();
        let schema = serde_json::json!({
            "$defs": {"names": {"required": names}},
            "prefixItems": users
        });

        let sandbox = Sandbox {
            root: PathBuf::new(),
            patterns: None,
            ids: None,
            read: None,
        };
        assert_eq!(
            cost::check(&schema, "file:///s.json", sandbox, &[]).unwrap_err(),
            cost::Refusal::TooLarge
        );
    }

    /// Each visit of a marking walk hashes the names of the mapping.
    #[test]
    fn a_long_member_name_is_charged_at_each_marking_visit() {
        let model = cost_model(&serde_json::json!({"unevaluatedProperties": {}, "anyOf": [{}]}));
        let entry = (Value::String("k".repeat(1 << 20)), Value::Int(1));
        let document = Value::Mapping(std::iter::once(entry).collect());
        // The schema and its branch each visit the mapping
        let scanned = usage(&model, &[document]).scanned_bytes;
        assert_eq!(scanned, 2 * (1 + (1 << 20) / NAME_BYTES_PER_UNIT));
    }

    /// Writes `files`, then loads the first as the schema.
    fn load_files(dir: &Path, files: &[(&str, Json)]) -> Result<Schema, SchemaError> {
        for (name, content) in files {
            fs::write(dir.join(name), content.to_string()).unwrap();
        }
        Schema::load(&dir.join(files[0].0))
    }

    fn all_of_refs(refs: &[&str]) -> Json {
        let refs: Vec<Json> = refs
            .iter()
            .map(|r| serde_json::json!({"$ref": r}))
            .collect();
        serde_json::json!({"allOf": refs})
    }

    /// Which of the two files `referencing` keeps changes from run to run (#923).
    #[test]
    fn an_id_that_two_referenced_files_declare_is_refused() {
        let declaring = |name: &str, kind: &str| {
            serde_json::json!({
                "$id": format!("https://example.test/{name}"),
                "$defs": {"d": {"$id": "dup", "type": kind}},
                "properties": {"v": {"$ref": "dup"}}
            })
        };
        let dir = TempDir::new().unwrap();
        let files = [
            ("s.json", all_of_refs(&["a.json", "b.json"])),
            ("a.json", declaring("a", "string")),
            ("b.json", declaring("b", "integer")),
        ];
        let messages: std::collections::BTreeSet<String> = (0..30)
            .map(|_| load_files(dir.path(), &files).unwrap_err().to_string())
            .collect();
        assert_eq!(messages.len(), 1, "{messages:?}");
        let message = messages.first().unwrap();
        assert!(
            message.contains("id 'https://example.test/dup' is declared by both"),
            "{message}"
        );
        let (a, b) = (
            message.find("a.json").unwrap(),
            message.find("b.json").unwrap(),
        );
        assert!(a < b, "{message}");
    }

    /// `id` is the keyword of draft 4, and a confined schema is refused alike.
    #[test]
    fn a_draft_4_id_declared_twice_is_refused_for_a_confined_schema() {
        let declaring = |kind: &str| serde_json::json!({"definitions": {"d": {"id": "urn:example:dup", "type": kind}}});
        let dir = TempDir::new().unwrap();
        let mut root = all_of_refs(&["a.json", "b.json"]);
        root["$schema"] = "http://json-schema.org/draft-04/schema#".into();
        for (name, content) in [
            ("s.json", root),
            ("a.json", declaring("string")),
            ("b.json", declaring("integer")),
        ] {
            fs::write(dir.path().join(name), content.to_string()).unwrap();
        }
        let message = SchemaFile::new(dir.path().join("s.json"))
            .confined_to(dir.path())
            .load()
            .unwrap_err()
            .to_string();
        assert!(message.contains("id 'urn:example:dup'"), "{message}");
    }

    /// `referencing` reads ids where a JSON pointer leads too, outside the subschema keywords.
    #[test]
    fn an_id_declared_twice_where_only_a_pointer_leads_is_refused() {
        let holding = |d: Json| serde_json::json!({"components": {"d": d}});
        let dir = TempDir::new().unwrap();
        let files = [
            (
                "s.json",
                all_of_refs(&["a.json#/components/d", "b.json#/components/d"]),
            ),
            (
                "a.json",
                holding(serde_json::json!({
                    "$id": "dup",
                    "$defs": {"x": {"type": "string"}},
                    "properties": {"v": {"$ref": "dup#/$defs/x"}}
                })),
            ),
            (
                "b.json",
                holding(serde_json::json!({"$id": "dup", "$defs": {"x": {"type": "integer"}}})),
            ),
        ];
        for _ in 0..30 {
            let message = load_files(dir.path(), &files).unwrap_err().to_string();
            assert!(message.contains("/dup' is declared by both"), "{message}");
        }
    }

    /// The build stops at the URI it cannot retrieve, which can be before it read both files.
    #[test]
    fn a_duplicate_is_reported_whatever_else_the_build_fails_on() {
        let declaring = |kind: &str| {
            let dup = serde_json::json!({"$id": "https://example.test/dup", "type": kind});
            serde_json::json!({"$defs": {"d": dup}})
        };
        let dir = TempDir::new().unwrap();
        let files = [
            (
                "s.json",
                all_of_refs(&["a.json", "b.json", "https://example.test/dup"]),
            ),
            ("a.json", declaring("string")),
            ("b.json", declaring("integer")),
        ];
        for _ in 0..30 {
            let message = load_files(dir.path(), &files).unwrap_err().to_string();
            assert!(message.contains("/dup' is declared by both"), "{message}");
        }
    }

    #[test]
    fn an_id_equal_to_the_uri_of_another_file_is_refused() {
        let dir = TempDir::new().unwrap();
        let message = load_files(
            dir.path(),
            &[
                ("s.json", all_of_refs(&["a.json", "b.json"])),
                (
                    "a.json",
                    serde_json::json!({"$defs": {"d": {"$id": "b.json"}}}),
                ),
                ("b.json", serde_json::json!({})),
            ],
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("/b.json' is declared by both"),
            "{message}"
        );
    }

    #[test]
    fn an_id_of_the_root_file_declared_again_is_refused() {
        let root = serde_json::json!({
            "$defs": {"d": {"$id": "urn:example:dup"}},
            "$ref": "a.json"
        });
        let other = serde_json::json!({"$defs": {"d": {"$id": "urn:example:dup", "type": "null"}}});
        let dir = TempDir::new().unwrap();
        let message = load_files(dir.path(), &[("s.json", root), ("a.json", other)])
            .unwrap_err()
            .to_string();
        assert!(message.contains("id 'urn:example:dup'"), "{message}");
    }

    /// The pointer of `a.json`, read first, waits for the id that the pointer of `b.json` finds,
    /// and only it leads to the second declaration.
    #[test]
    fn a_pointer_into_an_id_found_through_another_pointer_is_followed() {
        let dir = TempDir::new().unwrap();
        let message = load_files(
            dir.path(),
            &[
                ("s.json", all_of_refs(&["a.json", "b.json", "c.json"])),
                (
                    "a.json",
                    serde_json::json!({"$ref": "urn:example:late#/components/inner"}),
                ),
                (
                    "b.json",
                    serde_json::json!({
                        "$ref": "#/components/holder",
                        "components": {"holder": {
                            "$id": "urn:example:late",
                            "components": {"inner": {"$id": "urn:example:dup"}}
                        }}
                    }),
                ),
                (
                    "c.json",
                    serde_json::json!({"$id": "urn:example:dup", "type": "null"}),
                ),
            ],
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("id 'urn:example:dup'"), "{message}");
    }

    /// Separately bundled files that share a dependency: whichever copy is kept, it is the same.
    #[test]
    fn identical_copies_under_one_id_are_accepted() {
        let bundling = |name: &str| {
            let common =
                serde_json::json!({"$id": "https://example.test/common", "type": "string"});
            serde_json::json!({
                "$defs": {"common": common},
                "properties": {name: {"$ref": "https://example.test/common"}}
            })
        };
        let dir = TempDir::new().unwrap();
        let files = [
            ("s.json", all_of_refs(&["a.json", "b.json"])),
            ("a.json", bundling("a")),
            ("b.json", bundling("b")),
        ];
        for _ in 0..30 {
            let schema = Arc::new(load_files(dir.path(), &files).unwrap());
            let linter = Linter::with_config(LintConfig::new().with_schema(schema));
            assert_eq!(linter.lint("a: x\nb: y\n").unwrap(), []);
            assert_eq!(linter.lint("a: 1\nb: 2\n").unwrap().len(), 2);
        }
    }

    /// The same text means another schema under another draft.
    #[test]
    fn identical_copies_under_two_drafts_are_refused() {
        let bundling = |meta: &str| {
            serde_json::json!({
                "$schema": meta,
                "definitions": {"d": {"$id": "urn:example:dup", "type": "string"}}
            })
        };
        let dir = TempDir::new().unwrap();
        let files = [
            ("s.json", all_of_refs(&["a.json", "b.json"])),
            (
                "a.json",
                bundling("http://json-schema.org/draft-07/schema#"),
            ),
            (
                "b.json",
                bundling("https://json-schema.org/draft/2020-12/schema"),
            ),
        ];
        for _ in 0..30 {
            let message = load_files(dir.path(), &files).unwrap_err().to_string();
            assert!(message.contains("id 'urn:example:dup'"), "{message}");
        }
    }

    /// Two files that declare one id differently, then a file with `third`.
    fn clashing_beside(third: Json) -> [(&'static str, Json); 3] {
        let declaring = |kind: &str| serde_json::json!({"$defs": {"d": {"$id": "urn:example:dup", "type": kind}}});
        [
            ("a.json", declaring("string")),
            ("b.json", declaring("integer")),
            ("c.json", third),
        ]
    }

    /// A refusal for cost is the end of the reading.
    #[test]
    fn a_schema_refused_for_its_patterns_is_not_read_further() {
        let dir = TempDir::new().unwrap();
        let files = clashing_beside(serde_json::json!({"pattern": "[a-z]{2000}"}));
        let root = all_of_refs(&["a.json", "b.json", "c.json"]);
        for (name, content) in files.into_iter().chain([("s.json", root)]) {
            fs::write(dir.path().join(name), content.to_string()).unwrap();
        }
        for _ in 0..30 {
            let refused = Schema::load_with(
                &dir.path().join("s.json"),
                Some(dir.path()),
                PatternBudget::with_limit(1 << 10),
            );
            assert_matches!(refused, Err(SchemaError::Costly { .. }));
        }
    }

    /// An empty schema file of `len` bytes, which counts as read but parses into nothing.
    fn padded(len: usize) -> String {
        format!("{{}}{}", " ".repeat(len - 2))
    }

    /// Writes `s.json`, whose build fails and which refers to two files that declare one id
    /// differently, beside `copies` references to a file of `len` bytes.
    fn write_clash_beside(dir: &Path, len: usize, copies: u64) {
        let mut refs: Vec<String> = (0..copies).map(|i| format!("c.json?{i}")).collect();
        refs.extend(["a.json", "b.json", "https://example.test/absent"].map(str::to_owned));
        let root = all_of_refs(&refs.iter().map(String::as_str).collect::<Vec<_>>());
        for (name, content) in clashing_beside(Json::Null)
            .into_iter()
            .chain([("s.json", root)])
        {
            fs::write(dir.join(name), content.to_string()).unwrap();
        }
        fs::write(dir.join("c.json"), padded(len)).unwrap();
    }

    /// Past the bound on what is read again, the failure of the build is the one reported.
    #[test]
    fn what_is_read_after_a_failed_build_is_bounded() {
        let dir = TempDir::new().unwrap();
        write_clash_beside(dir.path(), 3 << 20, 3);
        let file = SchemaFile::new(dir.path().join("s.json")).confined_to(dir.path());
        for _ in 0..10 {
            let message = file.load().unwrap_err().to_string();
            assert!(!message.contains("declared by both"), "{message}");
        }
    }

    #[test]
    fn what_is_read_after_a_failed_build_of_an_explicit_schema_is_bounded() {
        let dir = TempDir::new().unwrap();
        let len = usize::try_from(MAX_SCHEMA_BYTES).unwrap();
        write_clash_beside(dir.path(), len, MAX_RECOVERY_BYTES / MAX_SCHEMA_BYTES + 1);
        for _ in 0..10 {
            let message = Schema::load(&dir.path().join("s.json"))
                .unwrap_err()
                .to_string();
            assert!(!message.contains("declared by both"), "{message}");
        }
    }

    /// The id resolves only once the files are read again and registered (#975).
    #[test]
    fn only_an_explicit_schema_is_recovered_above_4_mib() {
        let dir = TempDir::new().unwrap();
        let files = [
            (
                "s.json",
                all_of_refs(&["urn:emb", "a.json?0", "a.json?1", "b.json"]),
            ),
            (
                "b.json",
                serde_json::json!({"$defs": {"e": {"$id": "urn:emb"}}}),
            ),
        ];
        fs::write(dir.path().join("a.json"), padded(3 << 20)).unwrap();
        load_files(dir.path(), &files).unwrap();
        let confined = SchemaFile::new(dir.path().join("s.json")).confined_to(dir.path());
        assert_matches!(confined.load(), Err(SchemaError::Compile { .. }));
    }

    /// The files read after the failed build total under 4 MiB, those only the resolver finds
    /// missing take them over it.
    #[test]
    fn files_found_missing_of_a_discovered_schema_count_against_4_mib() {
        let dir = TempDir::new().unwrap();
        let root = all_of_refs(&[
            "api.json#/components/A",
            "api.json#/components/B",
            "api.json#/components/C",
            "big.json",
        ]);
        let api = serde_json::json!({"components": {
            "A": {"$ref": "a.json"}, "B": {"$ref": "b.json"}, "C": {"$ref": "c.json"}
        }});
        fs::write(dir.path().join("s.json"), root.to_string()).unwrap();
        fs::write(dir.path().join("api.json"), api.to_string()).unwrap();
        fs::write(dir.path().join("big.json"), padded(2 << 20)).unwrap();
        for name in ["a.json", "b.json", "c.json"] {
            fs::write(dir.path().join(name), padded(1_258_291)).unwrap();
        }
        let file = SchemaFile::new(dir.path().join("s.json")).confined_to(dir.path());
        for _ in 0..3 {
            assert_matches!(file.load(), Err(SchemaError::Compile { .. }));
            Schema::load(&dir.path().join("s.json")).unwrap();
        }
    }

    #[test]
    fn a_file_served_under_several_uris_is_not_a_duplicate_of_itself() {
        let declaring = serde_json::json!({"$defs": {"d": {"$id": "urn:example:one"}}});
        let dir = TempDir::new().unwrap();
        let loaded = load_files(
            dir.path(),
            &[
                ("s.json", all_of_refs(&["a.json", "a.json?2", "b.json"])),
                ("a.json", declaring),
                ("b.json", serde_json::json!({})),
            ],
        );
        loaded.unwrap();
    }

    #[test]
    fn an_id_that_one_file_alone_declares_twice_is_refused() {
        let declaring = serde_json::json!({"$defs": {
            "s": {"$id": "urn:example:twice", "type": "string"},
            "i": {"$id": "urn:example:twice", "type": "integer"},
        }});
        let dir = TempDir::new().unwrap();
        let message = load_files(
            dir.path(),
            &[
                ("s.json", all_of_refs(&["a.json", "b.json"])),
                ("a.json", declaring),
                ("b.json", serde_json::json!({})),
            ],
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("id 'urn:example:twice' is declared twice in"),
            "{message}"
        );
    }

    /// A `$ref` to a file with a pointer makes `referencing` index the target under the URI of
    /// the file, whatever ids the pointer passes, and `#` there resolves against that.
    #[test]
    fn ids_of_targets_named_by_a_file_and_a_pointer_resolve_against_the_file() {
        let holding = |base: &str, kind: &str| {
            serde_json::json!({
                "properties": {"v": {"$ref": "#/components/holder/b"}},
                "components": {"holder": {"$id": base, "b": {
                    "$id": "b",
                    "$defs": {"x": {"type": kind}},
                    "$ref": "#/$defs/x"
                }}}
            })
        };
        let dir = TempDir::new().unwrap();
        let files = [
            (
                "s.json",
                all_of_refs(&["a.json#/components/holder/b", "c.json#/components/holder/b"]),
            ),
            ("a.json", holding("https://a.test/", "string")),
            ("c.json", holding("https://c.test/", "integer")),
        ];
        for _ in 0..30 {
            let message = load_files(dir.path(), &files).unwrap_err().to_string();
            assert!(message.contains("/b' is declared by both"), "{message}");
        }
    }

    #[test]
    fn the_root_and_a_file_resolve_ids_embedded_in_each_other() {
        let dir = TempDir::new().unwrap();
        let root = serde_json::json!({
            "$defs": {"r": {"$id": "urn:example:root", "type": "integer"}},
            "allOf": [{"$ref": "a.json"}],
            "properties": {"v": {"$ref": "urn:example:file"}}
        });
        let file = serde_json::json!({
            "$defs": {"f": {"$id": "urn:example:file", "type": "string"}},
            "properties": {"w": {"$ref": "urn:example:root"}}
        });
        let schema = load_files(dir.path(), &[("s.json", root), ("a.json", file)]).unwrap();
        let linter = Linter::with_config(LintConfig::new().with_schema(Arc::new(schema)));
        assert_eq!(linter.lint("v: x\nw: 1\n").unwrap(), []);
        assert_eq!(linter.lint("v: 1\nw: x\n").unwrap().len(), 2);
    }

    #[test]
    fn one_declaration_of_each_id_is_accepted() {
        let dir = TempDir::new().unwrap();
        // One file read again under its id, one relative id under two bases, an anchor in two
        // files, and ids that are only data
        let common = |base: &str| {
            serde_json::json!({
                "$id": format!("https://{base}.test/root"),
                "$defs": {"d": {"$id": "leaf", "$anchor": "here"}},
                "enum": [{"$id": "https://example.test/data"}],
                "examples": [{"$id": "https://example.test/data"}]
            })
        };
        load_files(
            dir.path(),
            &[
                (
                    "s.json",
                    all_of_refs(&["a.json", "a.json#/$defs/d", "b.json"]),
                ),
                ("a.json", common("a")),
                ("b.json", common("b")),
            ],
        )
        .unwrap();
    }

    /// `referencing` keeps one of two resources of a URI but the anchors of both, so that
    /// compiling a `$ref` to such an anchor panics.
    pub(super) fn anchor_of_an_id_declared_twice() -> Json {
        serde_json::json!({
            "allOf": [{"$ref": "urn:x#anc"}],
            "$defs": {
                "a": {"$id": "urn:x", "$defs": {"z": {"$anchor": "anc"}}},
                "b": {"$id": "urn:x", "type": "integer"},
            }
        })
    }

    #[test]
    fn a_panic_of_the_validator_build_is_a_compile_error() {
        let files = Sandbox {
            root: PathBuf::new(),
            patterns: None,
            ids: None,
            read: None,
        };
        let error = compile(
            &anchor_of_an_id_declared_twice(),
            "file:///s.json",
            files,
            &PatternCache::new(),
            None,
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("the validator failed"),
            "{error}"
        );
    }

    #[test]
    fn a_schema_that_panics_the_build_is_refused_for_its_clash() {
        let dir = TempDir::new().unwrap();
        let files = [
            ("s.json", all_of_refs(&["d.json#/components/Y"])),
            (
                "d.json",
                serde_json::json!({
                    "$defs": {"m": {"$ref": "a.json#/components/X"}},
                    "components": {"Y": {"$ref": "b.json#anc"}}
                }),
            ),
            ("a.json", serde_json::json!({"else": {"$anchor": "anc"}})),
            ("b.json", serde_json::json!({"$id": "a.json"})),
        ];
        for _ in 0..10 {
            let error = load_files(dir.path(), &files).unwrap_err();
            assert_matches!(error, SchemaError::Compile { .. });
            let message = error.to_string();
            assert!(
                message.contains("/a.json' is declared by both"),
                "{message}"
            );
        }
        let files = [("s.json", anchor_of_an_id_declared_twice())];
        let message = load_files(dir.path(), &files).unwrap_err().to_string();
        assert!(
            message.contains("id 'urn:x' is declared twice"),
            "{message}"
        );
    }

    /// The files total more than [`MAX_REREAD_BYTES`], and `t.json` is reached only by a pointer
    /// that the crawl of `referencing` can pass over (#975).
    #[test]
    fn a_schema_over_the_message_bound_loads_on_every_run() {
        let embedded_id = (
            serde_json::json!({"allOf": [{"$ref": "t.json"}, {"$ref": "urn:emb"}]}),
            serde_json::json!({"$defs": {"e": {"$id": "urn:emb"}}}),
        );
        let no_id = (serde_json::json!({"$ref": "t.json"}), serde_json::json!({}));
        for (a, b) in [embedded_id, no_id] {
            let dir = TempDir::new().unwrap();
            let root = all_of_refs(&[
                "api.json#/components/A",
                "api.json#/components/B",
                "b.json",
                "big1.json",
                "big2.json",
            ]);
            let files = [
                ("s.json", root),
                (
                    "api.json",
                    serde_json::json!({"components": {"A": a, "B": {}}}),
                ),
                ("b.json", b),
                ("t.json", serde_json::json!({})),
            ];
            for name in ["big1.json", "big2.json"] {
                fs::write(dir.path().join(name), padded(2_600_000)).unwrap();
            }
            load_files(dir.path(), &files).unwrap();
            for _ in 0..30 {
                Schema::load(&dir.path().join("s.json")).unwrap();
            }
        }
    }

    /// Nothing reads the files that only an unused anchor names.
    #[test]
    fn a_missing_ref_of_an_unused_anchor_behind_a_pointer_is_not_followed() {
        let anchored = serde_json::json!({
            "type": "object",
            "$defs": {"u": {"$anchor": "q", "$ref": "nope.json"}}
        });
        for refs in [
            &["api.json#/components/A"][..],
            &["api.json#/components/A", "api.json#/components/B"],
        ] {
            let dir = TempDir::new().unwrap();
            let files = [
                ("s.json", all_of_refs(refs)),
                (
                    "api.json",
                    serde_json::json!({"components": {"A": anchored, "B": {}}}),
                ),
            ];
            for _ in 0..30 {
                load_files(dir.path(), &files).unwrap();
            }
        }
    }
}
