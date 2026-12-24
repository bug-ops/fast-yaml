//! The ids that the files of a schema declare.
//!
//! JSON Schema makes an id that two different schemas declare an error. `referencing` keeps one
//! resource per URI instead and retrieves the referenced files in a random order, so that between
//! two files which of them a `$ref` reaches changes from run to run. Such an id is refused,
//! whether one file declares it or two. Copies of one schema under one draft, as separately
//! bundled files hold of what they both use, are accepted, and reported when they differ in the
//! order of their keys, which the text of a diagnostic would show.
//! An `$id` is read where `referencing` reads one: under the subschema keywords, and wherever the
//! JSON pointer of a `$ref` leads, so that one inside `enum` or `examples` is not taken for one.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use fast_yaml_core::fs::DisplayPath;
use jsonschema::{Draft, Registry, Retrieve, Uri};
use referencing::{SPECIFICATIONS, uri};
use serde_json::Value as Json;

use super::failures::EveryUri;
use super::{percent_decode, read_bounded};
use crate::echo::{MESSAGE_LIMIT, echo};

/// Each file served, by its URI, in the order they are to be read.
type Served = BTreeMap<String, (Uri<String>, PathBuf)>;

/// The files of a schema, by the URIs they are served under.
#[derive(Clone)]
pub(super) struct DeclaredIds {
    /// The draft of a file without `$schema`: that of the root schema.
    default_draft: Draft,
    files: Arc<Mutex<Served>>,
}

struct SchemaDocument<'a> {
    served: Uri<String>,
    file: &'a Path,
    schema: &'a Json,
}

/// How the declarations of the ids of a schema agree.
pub(super) enum Declarations {
    /// Each id stands for one text.
    Alike,
    /// Some copies of one schema differ in the order of their keys.
    Reordered,
    /// An id stands for two schemas.
    Clash(Clash),
}

/// A URI that different schemas are declared under.
pub(super) struct Clash {
    id: String,
    files: Declaring,
}

/// Where the schemas of a [`Clash`] are declared.
enum Declaring {
    OneFile(PathBuf),
    TwoFiles([PathBuf; 2]),
}

impl fmt::Display for Clash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "id '{}' is declared ", echo(&self.id, MESSAGE_LIMIT))?;
        match &self.files {
            Declaring::OneFile(file) => write!(f, "twice in '{}'", DisplayPath::new(file))?,
            Declaring::TwoFiles([first, second]) => write!(
                f,
                "by both '{}' and '{}'",
                DisplayPath::new(first),
                DisplayPath::new(second)
            )?,
        }
        f.write_str(" with different schemas")
    }
}

/// An id declared where only a JSON pointer leads, which `referencing` does not index, so that
/// a `$ref` to it does not resolve although the file declaring it is registered.
pub(super) struct Pointed {
    id: String,
    file: PathBuf,
}

impl fmt::Display for Pointed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "id '{}' is declared in '{}' under a keyword that holds no subschema, where only a \
             JSON pointer leads, so a $ref to the id does not resolve; refer to it by that \
             pointer, or move the schema under $defs (definitions before draft 2019-09)",
            echo(&self.id, MESSAGE_LIMIT),
            DisplayPath::new(&self.file)
        )
    }
}

impl DeclaredIds {
    pub(super) fn new(root: &Json) -> Self {
        Self {
            default_draft: Draft::default().detect(root),
            files: Arc::default(),
        }
    }

    /// A copy that further files can be declared to without this one being told of them.
    pub(super) fn fork(&self) -> Self {
        let files = self.files.lock().unwrap_or_else(PoisonError::into_inner);
        Self {
            default_draft: self.default_draft,
            files: Arc::new(Mutex::new(files.clone())),
        }
    }

    /// Records that `file` is served under `served`.
    pub(super) fn declare(&self, served: &Uri<String>, file: &Path) {
        self.files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                served.as_str().to_owned(),
                (served.clone(), file.to_owned()),
            );
    }

    /// Reads every file that `schema`, the document at `uri`, refers to, after a build that
    /// stopped at its first failure: which files it had read by then depends on the order of
    /// retrieval. `files` serves them and declares each one.
    pub(super) fn declare_rest(&self, uri: &str, schema: &Json, files: impl Retrieve + 'static) {
        let draft = self.default_draft;
        // A failure is the one the build reports, and leaves what was read
        let _ = Registry::new()
            .draft(draft)
            .retriever(Arc::new(EveryUri::new(files)) as Arc<dyn Retrieve>)
            .add(uri, draft.create_resource(schema.clone()))
            .and_then(jsonschema::RegistryBuilder::prepare);
    }

    /// Each URI served so far with the file it serves, in order.
    pub(super) fn served(&self) -> Vec<(Uri<String>, PathBuf)> {
        self.files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
    }

    /// Compares the declarations of the files served; a clash is that of the first URI in order.
    pub(super) fn compare(&self, root_file: &Path, root: &Json) -> Declarations {
        self.with_documents(root_file, root, |documents| {
            compare_documents(documents, self.default_draft)
        })
    }

    /// Where the files served declare `id`, for a `$ref` to it that found no resource.
    pub(super) fn pointed(&self, root_file: &Path, root: &Json, id: &str) -> Option<Pointed> {
        self.with_documents(root_file, root, |documents| {
            let mut walk = walk_documents(documents, self.default_draft, Conditionals::Read);
            let resource = *walk.ids.get(id)?;
            let file = walk.get_mut(resource).at?.file.to_path_buf();
            Some(Pointed {
                id: id.to_owned(),
                file,
            })
        })
    }

    /// Of the `$ref`s, `$id`s and `$schema`s of the files served that are no URI reference, the
    /// failure of the one that sorts first by its file and then its text.
    ///
    /// A build stops at whichever it gets to first, and reads what a pointer leads to in another
    /// file for the one pointer it happened to retrieve the file for, while this follows all.
    pub(super) fn unreadable(&self, root_file: &Path, root: &Json) -> Option<referencing::Error> {
        self.with_documents(root_file, root, |documents| {
            let first = |conditionals| {
                let walk = walk_documents(documents, self.default_draft, conditionals);
                walk.unreadable.map(|(_, _, error)| error)
            };
            // An anchor or an id can select an ignored branch, which the walk does not follow
            first(Conditionals::Skip).or_else(|| first(Conditionals::Read))
        })
    }

    /// The failure of the file served that sorts first, by file and then URI, among those whose
    /// `$schema` names a meta-schema that no file declares.
    ///
    /// A build reports whichever of them it retrieved first.
    pub(super) fn unknown_dialect(
        &self,
        root_file: &Path,
        root: &Json,
    ) -> Option<referencing::Error> {
        self.with_documents(root_file, root, |documents| {
            let walk = walk_documents(documents, self.default_draft, Conditionals::Read);
            let mut ordered: Vec<&SchemaDocument<'_>> = documents.iter().collect();
            ordered.sort_by_key(|document| (document.file, document.served.as_str()));
            ordered
                .into_iter()
                .filter(|document| Draft::default().detect(document.schema) == Draft::Unknown)
                .filter_map(|document| document.schema.get("$schema")?.as_str())
                .find(|dialect| !walk.knows(dialect))
                .map(referencing::Error::unknown_specification)
        })
    }

    /// Calls `read` with the files served. `root` is the parsed schema of `root_file`, which is
    /// not read again.
    ///
    /// The other files are read again here rather than kept when they are served, so that no
    /// second copy of them is held while the validator is built.
    fn with_documents<T>(
        &self,
        root_file: &Path,
        root: &Json,
        read: impl FnOnce(&[SchemaDocument<'_>]) -> T,
    ) -> T {
        let files = self.served();
        // Each file once, however many URIs serve it; one that can no longer be read is left out
        let parsed: BTreeMap<&Path, Cow<'_, Json>> = files
            .iter()
            .map(|(_, file)| file.as_path())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|file| {
                let schema = if file == root_file {
                    Cow::Borrowed(root)
                } else {
                    Cow::Owned(serde_json::from_slice(&read_bounded(file).ok()?).ok()?)
                };
                Some((file, schema))
            })
            .collect();
        let documents: Vec<SchemaDocument<'_>> = files
            .iter()
            .filter_map(|(served, file)| {
                Some(SchemaDocument {
                    served: served.clone(),
                    file,
                    schema: parsed.get(file.as_path())?,
                })
            })
            .collect();
        read(&documents)
    }
}

/// The ids of `documents`. The URI a file is served under counts as declared by it.
fn walk_documents<'a>(
    documents: &[SchemaDocument<'a>],
    default_draft: Draft,
    conditionals: Conditionals,
) -> Walk<'a> {
    let mut walk = Walk {
        conditionals,
        ..Walk::default()
    };
    let mut bases = HashMap::new();
    for document in documents {
        // Relative references resolve alike under URIs that differ in their query only
        let served = document.served.as_str();
        let base = served.split_once('?').map_or(served, |(base, _)| base);
        let next = bases.len();
        let origin = *bases.entry((document.file, base)).or_insert(next);
        let root = Position {
            schema: document.schema,
            file: document.file,
            draft: default_draft,
            origin,
        };
        let id = walk.declare(Arc::new(document.served.clone()), root);
        walk.subschemas(root, Base::of(id));
    }
    walk.follow_pointers();
    walk
}

fn compare_documents(documents: &[SchemaDocument<'_>], default_draft: Draft) -> Declarations {
    let mut walk = walk_documents(documents, default_draft, Conditionals::Read);
    let mut found = Declarations::Alike;
    for (id, resource) in std::mem::take(&mut walk.ids) {
        let resource = walk.get_mut(resource);
        if let Some(files) = resource.clash() {
            return Declarations::Clash(Clash { id, files });
        }
        if resource.reordered {
            found = Declarations::Reordered;
        }
    }
    found
}

/// A value of a file, the draft in force above it and the URI the file was reached by.
#[derive(Clone, Copy)]
struct Position<'a> {
    schema: &'a Json,
    file: &'a Path,
    draft: Draft,
    origin: usize,
}

impl Position<'_> {
    /// Whether both are one schema under one draft.
    fn is_copy_of(self, other: Self) -> bool {
        self.draft.detect(self.schema) == other.draft.detect(other.schema)
            && (std::ptr::eq(self.schema, other.schema) || self.schema == other.schema)
    }
}

/// Whether two equal values list their keys in one order, which equality ignores.
fn same_key_order(first: &Json, second: &Json) -> bool {
    match (first, second) {
        (Json::Object(first), Json::Object(second)) => first
            .iter()
            .zip(second)
            .all(|((a, x), (b, y))| a == b && same_key_order(x, y)),
        (Json::Array(first), Json::Array(second)) => {
            first.iter().zip(second).all(|(x, y)| same_key_order(x, y))
        }
        _ => true,
    }
}

/// Identifies a [`Resource`] of a [`Walk`], so that naming one costs nothing however long its URI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ResourceId(usize);

/// A URI that a file declares or a `$ref` names.
struct Resource<'a> {
    base: Arc<Uri<String>>,
    /// Where it leads: the first place found to declare it.
    at: Option<Position<'a>>,
    files: BTreeSet<&'a Path>,
    /// The file of the first declaration that is no copy of the one at `at`.
    differing: Option<&'a Path>,
    /// Whether a copy of the schema at `at` orders its keys otherwise.
    reordered: bool,
    /// The pointers into it that wait for it to be declared.
    waiting: Vec<Pointer>,
}

impl Resource<'_> {
    /// The files of two declarations of it that are not copies of one schema, in order.
    fn clash(&self) -> Option<Declaring> {
        let (first, differing) = (self.at?.file, self.differing?);
        let other = if differing == first {
            self.files.iter().copied().find(|&file| file != first)
        } else {
            Some(differing)
        };
        Some(other.map_or_else(
            || Declaring::OneFile(first.to_path_buf()),
            |other| {
                Declaring::TwoFiles([first.min(other), first.max(other)].map(Path::to_path_buf))
            },
        ))
    }
}

/// How the `$ref` of a pointer names the document it leads into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Reach {
    /// By a fragment alone. `referencing` indexes no id of such a target, and resolves relative
    /// ids there against the closest `$id` the pointer passes.
    Local,
    /// By a URI. `referencing` can index the target under the URI of the document, whatever ids
    /// the pointer passes.
    Named,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Pointer {
    path: String,
    reach: Reach,
}

/// The resources that the references of a value are relative to.
#[derive(Debug, Clone, Copy)]
struct Base {
    /// What a fragment points into.
    resource: ResourceId,
    /// What a relative id or URI resolves against: another one only below a local pointer that
    /// passed an `$id` outside the subschema keywords.
    ids: ResourceId,
}

impl Base {
    const fn of(id: ResourceId) -> Self {
        Self {
            resource: id,
            ids: id,
        }
    }
}

/// Whether a walk reads a `then` or `else` without an `if`, which only a reference selects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Conditionals {
    #[default]
    Read,
    /// As `referencing` and the validator do, but for what a pointer leads to.
    Skip,
}

/// The subschemas of `schema` that a walk with `conditionals` reads.
pub(super) fn subschemas_of(
    draft: Draft,
    schema: &Json,
    conditionals: Conditionals,
) -> impl Iterator<Item = &Json> {
    let ignored = match schema.as_object() {
        Some(object) if conditionals == Conditionals::Skip && !object.contains_key("if") => {
            [object.get("then"), object.get("else")]
        }
        _ => [None; 2],
    };
    draft
        .subresources_of(schema)
        .filter(move |&child| !ignored.iter().flatten().any(|&b| std::ptr::eq(b, child)))
}

/// The resource and the draft inside a value, by the value and the resource around it.
type Entered = HashMap<(*const Json, ResourceId), (ResourceId, Draft)>;

/// Reads each value of the files once and follows each pointer into a resource once, so that it
/// takes time linear in the schema.
#[derive(Default)]
struct Walk<'a> {
    /// In order, so that the clash reported is the same on every run.
    ids: BTreeMap<String, ResourceId>,
    resources: Vec<Resource<'a>>,
    /// The pointers into declared resources not followed yet, the local ones in front.
    ready: VecDeque<(ResourceId, Pointer)>,
    followed: HashSet<(ResourceId, Pointer)>,
    /// The values read, per URI their file was reached by.
    walked: HashSet<(*const Json, usize)>,
    /// The first reference that is no URI reference, by file and text, and why.
    unreadable: Option<(&'a Path, String, referencing::Error)>,
    conditionals: Conditionals,
}

impl<'a> Walk<'a> {
    #[expect(
        clippy::indexing_slicing,
        reason = "an id is made by `resource`, which adds its entry, and none is removed"
    )]
    fn get_mut(&mut self, id: ResourceId) -> &mut Resource<'a> {
        &mut self.resources[id.0]
    }

    fn resource(&mut self, base: Arc<Uri<String>>) -> ResourceId {
        if let Some(&id) = self.ids.get(base.as_str()) {
            return id;
        }
        let id = ResourceId(self.resources.len());
        self.ids.insert(base.as_str().to_owned(), id);
        self.resources.push(Resource {
            base,
            at: None,
            files: BTreeSet::new(),
            differing: None,
            reordered: false,
            waiting: Vec::new(),
        });
        id
    }

    fn declare(&mut self, uri: Arc<Uri<String>>, at: Position<'a>) -> ResourceId {
        let id = self.resource(uri);
        let resource = self.get_mut(id);
        resource.files.insert(at.file);
        let Some(first) = resource.at else {
            resource.at = Some(at);
            for pointer in std::mem::take(&mut resource.waiting) {
                self.queue(id, pointer);
            }
            return id;
        };
        // None is compared once two differ: a copy cannot hold another, so comparing the copies
        // takes time linear in the schema
        if resource.differing.is_none() {
            if !first.is_copy_of(at) {
                resource.differing = Some(at.file);
            } else if !resource.reordered && !std::ptr::eq(first.schema, at.schema) {
                resource.reordered = !same_key_order(first.schema, at.schema);
            }
        }
        id
    }

    /// Queues `pointer` into a declared resource. The named ones are followed first, so that a
    /// value both kinds reach is read as `referencing` indexes it.
    fn queue(&mut self, id: ResourceId, pointer: Pointer) {
        match pointer.reach {
            Reach::Local => self.ready.push_front((id, pointer)),
            Reach::Named => self.ready.push_back((id, pointer)),
        }
    }

    /// `reference` of `file` resolved inside `base`, noted if it is no URI reference.
    fn resolve(
        &mut self,
        base: ResourceId,
        reference: &str,
        file: &'a Path,
    ) -> Option<Uri<String>> {
        let base = Arc::clone(&self.get_mut(base).base);
        match uri::resolve_against(&base.borrow(), reference) {
            Ok(target) => Some(target),
            Err(error) => {
                let earlier = |(first, text, _): &(&Path, String, _)| {
                    (file, reference) < (*first, text.as_str())
                };
                if self.unreadable.as_ref().is_none_or(earlier) {
                    self.unreadable = Some((file, reference.to_owned(), error));
                }
                None
            }
        }
    }

    /// Takes note of a `$ref` in a value of `base` in `file`, if it ends in a JSON pointer.
    fn refer(&mut self, base: Base, reference: &str, file: &'a Path) {
        // A local one is not resolved, which would copy the URI of the base for each
        let (target, fragment) = if let Some(fragment) = reference.strip_prefix('#') {
            (None, fragment.to_owned())
        } else {
            let Some(mut target) = self.resolve(base.ids, reference, file) else {
                return;
            };
            let Some(fragment) = target.fragment().map(|f| f.as_str().to_owned()) else {
                return;
            };
            target.set_fragment(None);
            (Some(target), fragment)
        };
        let Some(path) = percent_decode(&fragment).filter(|p| p.starts_with('/')) else {
            return;
        };
        let (id, reach) = target.map_or((base.resource, Reach::Local), |target| {
            (self.resource(Arc::new(target)), Reach::Named)
        });
        let pointer = Pointer { path, reach };
        let resource = self.get_mut(id);
        if resource.at.is_some() {
            self.queue(id, pointer);
        } else {
            resource.waiting.push(pointer);
        }
    }

    /// Reads the ids and the pointer `$ref`s of `root`, a schema of `base`, and of its
    /// subschemas.
    fn subschemas(&mut self, root: Position<'a>, base: Base) {
        let mut pending = vec![(root, base)];
        while let Some((mut at, mut base)) = pending.pop() {
            if !self
                .walked
                .insert((std::ptr::from_ref(at.schema), at.origin))
            {
                continue;
            }
            at.draft = at.draft.detect(at.schema);
            if let Some(uri) = self.declared_id(at, base.ids) {
                base = Base::of(self.declare(Arc::new(uri), at));
            }
            if let Some(reference) = at.schema.get("$ref").and_then(Json::as_str) {
                self.refer(base, reference, at.file);
            }
            // `referencing` resolves a dialect too; a bundled one is a URI and notes nothing
            if let Some(dialect) = at.schema.get("$schema").and_then(Json::as_str) {
                self.resolve(base.ids, dialect, at.file);
            }
            pending.extend(
                subschemas_of(at.draft, at.schema, self.conditionals)
                    .map(|schema| (Position { schema, ..at }, base)),
            );
        }
    }

    /// Whether `uri`, without its fragment, names a document that a file declares or that is
    /// bundled.
    fn knows(&self, uri: &str) -> bool {
        uri::from_str(uri).is_ok_and(|mut uri| {
            uri.set_fragment(None);
            let declared = self
                .ids
                .get(uri.as_str())
                .and_then(|id| self.resources.get(id.0))
                .is_some_and(|resource| resource.at.is_some());
            declared || SPECIFICATIONS.contains_resource(uri.as_str())
        })
    }

    /// The URI that the `$id` of `at` declares inside `base`.
    fn declared_id(&mut self, at: Position<'a>, base: ResourceId) -> Option<Uri<String>> {
        // `#name` is an anchor, which leaves the base as it is
        let resource = at.draft.create_resource_ref(at.schema);
        let id = resource.id()?;
        if id.starts_with('#') {
            return None;
        }
        self.resolve(base, id, at.file)
    }

    /// Reads where the pointers lead: a schema found there can declare the URI others wait for.
    fn follow_pointers(&mut self) {
        let mut entered = Entered::new();
        while let Some((id, pointer)) = self.ready.pop_back() {
            let Some(at) = self.get_mut(id).at else {
                continue;
            };
            if !self.followed.insert((id, pointer.clone())) {
                continue;
            }
            match pointer.reach {
                Reach::Named => {
                    if let Some(schema) = referencing::pointer(at.schema, &pointer.path) {
                        self.subschemas(Position { schema, ..at }, Base::of(id));
                    }
                }
                Reach::Local => {
                    if let Some((target, ids)) = self.descend(at, id, &pointer.path, &mut entered) {
                        self.subschemas(target, Base { resource: id, ids });
                    }
                }
            }
        }
    }

    /// What `path` leads to from `at`, the schema of `resource`, and the resource of the closest
    /// `$id` passed on the way there.
    fn descend(
        &mut self,
        mut at: Position<'a>,
        resource: ResourceId,
        path: &str,
        entered: &mut Entered,
    ) -> Option<(Position<'a>, ResourceId)> {
        at.draft = at.draft.detect(at.schema);
        let mut base = resource;
        for (depth, token) in path.split('/').skip(1).enumerate() {
            // The id of the start is that of `resource`, and that of the target is for the caller
            if depth > 0 {
                base = self.enter(&mut at, base, entered);
            }
            let token = referencing::unescape_segment(token);
            at.schema = match at.schema {
                Json::Object(members) => members.get(token.as_ref()),
                Json::Array(items) => {
                    referencing::parse_index(&token).and_then(|index| items.get(index))
                }
                _ => None,
            }?;
        }
        Some((at, base))
    }

    /// The resource inside `at`, `base` around it. Each value resolves its `$id` once per base: a
    /// long one that many pointers cross would else be resolved for each.
    fn enter(
        &mut self,
        at: &mut Position<'a>,
        base: ResourceId,
        entered: &mut Entered,
    ) -> ResourceId {
        let key = (std::ptr::from_ref(at.schema), base);
        if let Some(&(inner, draft)) = entered.get(&key) {
            at.draft = draft;
            return inner;
        }
        at.draft = at.draft.detect(at.schema);
        let inner = self
            .declared_id(*at, base)
            .map_or(base, |uri| self.resource(Arc::new(uri)));
        entered.insert(key, (inner, at.draft));
        inner
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use serde_json::{Map, json};

    use super::*;

    const N: usize = 16_000;

    fn members(value: impl Fn(usize) -> Json) -> Json {
        Json::Object(
            (0..N)
                .map(|i| (format!("m{i}"), value(i)))
                .collect::<Map<_, _>>(),
        )
    }

    fn list(value: impl Fn(usize) -> Json) -> Json {
        Json::Array((0..N).map(value).collect())
    }

    /// The walk runs on discovered schemas before their cost is bounded, so it has to stay linear
    /// in them: quadratic, each of these takes minutes.
    #[test]
    fn following_pointers_takes_time_linear_in_the_schema() {
        let id_declared_often = json!({
            "$defs": members(|_| json!({"$id": "urn:x:often"})),
            "allOf": list(|i| json!({"$ref": format!("urn:x:often#/p{i}")})),
        });
        let chain_beside_refs_that_wait = json!({
            "$ref": "#/components/m0",
            "components": members(|i| json!({"$ref": format!("#/components/m{}", i + 1)})),
            "allOf": list(|i| json!({"$ref": format!("urn:x:unknown#/p{i}")})),
        });
        let local_refs_under_a_long_id = json!({
            "$id": format!("urn:x:{}", "a".repeat(1 << 20)),
            "allOf": list(|i| json!({"$ref": format!("#/p{i}")})),
        });
        let pointers_across_a_long_id = json!({
            "components": {"holder": {
                "$id": format!("urn:x:{}", "a".repeat(1 << 20)),
                "members": members(|_| json!({})),
            }},
            "allOf": list(|i| json!({"$ref": format!("#/components/holder/members/m{i}")})),
        });
        for (name, schema) in [
            ("pointers across a long id", pointers_across_a_long_id),
            ("an id declared often", id_declared_often),
            ("a chain beside refs that wait", chain_beside_refs_that_wait),
            ("local refs under a long id", local_refs_under_a_long_id),
        ] {
            let draft = DeclaredIds::new(&schema).default_draft;
            let document = SchemaDocument {
                served: uri::from_str("file:///s.json").unwrap(),
                file: Path::new("s.json"),
                schema: &schema,
            };
            let started = Instant::now();
            let found = compare_documents(&[document], draft);
            // `id_declared_often` holds copies of one schema
            assert!(matches!(found, Declarations::Alike), "{name}");
            let elapsed = started.elapsed();
            assert!(elapsed < Duration::from_secs(20), "{name}: {elapsed:?}");
        }
    }
}
