//! The ids that the files of a schema declare.
//!
//! `referencing` keeps one resource per URI and retrieves the referenced files in a random order,
//! so when two files declare different schemas under one `$id`, which of them a `$ref` reaches
//! changes from run to run. Copies of one schema under one draft, as separately bundled files
//! hold of what they both use, are not told apart and so are accepted.
//! An `$id` is read where `referencing` reads one: under the subschema keywords, and wherever the
//! JSON pointer of a `$ref` leads, so that one inside `enum` or `examples` is not taken for one.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use fast_yaml_core::fs::DisplayPath;
use jsonschema::{Draft, Registry, Retrieve, Uri};
use referencing::uri;
use serde_json::Value as Json;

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

/// A URI that two files declare different schemas under.
pub(super) struct Clash {
    id: String,
    files: [PathBuf; 2],
}

impl fmt::Display for Clash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [first, second] = &self.files;
        write!(
            f,
            "id '{}' is declared by both '{}' and '{}' with different schemas",
            echo(&self.id, MESSAGE_LIMIT),
            DisplayPath::new(first),
            DisplayPath::new(second)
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
            .retriever(Arc::new(EveryUri(files)) as Arc<dyn Retrieve>)
            .add(uri, draft.create_resource(schema.clone()))
            .and_then(jsonschema::RegistryBuilder::prepare);
    }

    /// The first URI, in order, that two files declare different schemas under.
    ///
    /// The files are read again here rather than kept when they are served, so that no second copy
    /// of them is held while the validator is built.
    pub(super) fn clash(&self) -> Option<Clash> {
        let files = self
            .files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut served = files.values().map(|(_, file)| file);
        let first = served.next()?;
        // One file cannot differ from another
        if served.all(|file| file == first) {
            return None;
        }
        // Each file once, however many URIs serve it; one that can no longer be read is left out
        let parsed: BTreeMap<&Path, Json> = files
            .values()
            .map(|(_, file)| file.as_path())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|file| {
                Some((
                    file,
                    serde_json::from_slice(&read_bounded(file).ok()?).ok()?,
                ))
            })
            .collect();
        let documents: Vec<SchemaDocument<'_>> = files
            .values()
            .filter_map(|(served, file)| {
                Some(SchemaDocument {
                    served: served.clone(),
                    file,
                    schema: parsed.get(file.as_path())?,
                })
            })
            .collect();
        clash_among(&documents, self.default_draft)
    }
}

/// The URI a file is served under counts as declared by it.
fn clash_among(documents: &[SchemaDocument<'_>], default_draft: Draft) -> Option<Clash> {
    let mut walk = Walk::default();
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
        walk.subschemas(root, id);
    }
    walk.follow_pointers();
    std::mem::take(&mut walk.ids)
        .into_iter()
        .find_map(|(id, resource)| {
            let files = walk
                .get_mut(resource)
                .differing_files()?
                .map(Path::to_path_buf);
            Some(Clash { id, files })
        })
}

/// Serves an empty schema for what the inner retriever refuses, so that no reference stops the
/// registry from reading the others.
struct EveryUri<R>(R);

impl<R: Retrieve> Retrieve for EveryUri<R> {
    fn retrieve(
        &self,
        uri: &Uri<String>,
    ) -> Result<Json, Box<dyn std::error::Error + Send + Sync>> {
        Ok(self
            .0
            .retrieve(uri)
            .unwrap_or_else(|_| Json::Object(serde_json::Map::new())))
    }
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
    /// The pointers into it that wait for it to be declared.
    waiting: Vec<String>,
}

impl<'a> Resource<'a> {
    /// Two files whose declarations of it are not copies of one schema, in order.
    fn differing_files(&self) -> Option<[&'a Path; 2]> {
        let (first, differing) = (self.at?.file, self.differing?);
        // One file that declares it twice over is read the same way each time
        let other = if differing == first {
            self.files.iter().copied().find(|&file| file != first)?
        } else {
            differing
        };
        Some([first.min(other), first.max(other)])
    }
}

/// Reads each value of the files once and follows each pointer into a resource once, so that it
/// takes time linear in the schema.
#[derive(Default)]
struct Walk<'a> {
    /// In order, so that the clash reported is the same on every run.
    ids: BTreeMap<String, ResourceId>,
    resources: Vec<Resource<'a>>,
    /// The pointers into declared resources not followed yet.
    ready: Vec<(ResourceId, String)>,
    followed: HashSet<(ResourceId, String)>,
    /// The values read, per URI their file was reached by.
    walked: HashSet<(*const Json, usize)>,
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
            let waiting = std::mem::take(&mut resource.waiting);
            self.ready
                .extend(waiting.into_iter().map(|pointer| (id, pointer)));
            return id;
        };
        // None is compared once two differ: a copy cannot hold another, so comparing the copies
        // takes time linear in the schema
        if resource.differing.is_none() && !first.is_copy_of(at) {
            resource.differing = Some(at.file);
        }
        id
    }

    /// Takes note of a `$ref` in the resource `base`, if it ends in a JSON pointer.
    fn refer(&mut self, base: ResourceId, reference: &str) {
        // A local one is not resolved, which would copy the URI of the base for each
        let (target, fragment) = if let Some(fragment) = reference.strip_prefix('#') {
            (None, fragment.to_owned())
        } else {
            let base = Arc::clone(&self.get_mut(base).base);
            let Ok(mut target) = uri::resolve_against(&base.borrow(), reference) else {
                return;
            };
            let Some(fragment) = target.fragment().map(|f| f.as_str().to_owned()) else {
                return;
            };
            target.set_fragment(None);
            (Some(target), fragment)
        };
        let Some(pointer) = percent_decode(&fragment).filter(|p| p.starts_with('/')) else {
            return;
        };
        let id = target.map_or(base, |target| self.resource(Arc::new(target)));
        let resource = self.get_mut(id);
        if resource.at.is_some() {
            self.ready.push((id, pointer));
        } else {
            resource.waiting.push(pointer);
        }
    }

    /// Reads the ids and the pointer `$ref`s of `root`, a schema in the resource `base`, and of
    /// its subschemas.
    fn subschemas(&mut self, root: Position<'a>, base: ResourceId) {
        let mut pending = vec![(root, base)];
        while let Some((mut at, mut base)) = pending.pop() {
            if !self
                .walked
                .insert((std::ptr::from_ref(at.schema), at.origin))
            {
                continue;
            }
            at.draft = at.draft.detect(at.schema);
            // `#name` is an anchor, which leaves the base as it is
            if let Some(id) = at.draft.create_resource_ref(at.schema).id()
                && !id.starts_with('#')
                && let Ok(resolved) = uri::resolve_against(&self.get_mut(base).base.borrow(), id)
            {
                base = self.declare(Arc::new(resolved), at);
            }
            if let Some(reference) = at.schema.get("$ref").and_then(Json::as_str) {
                self.refer(base, reference);
            }
            pending.extend(
                at.draft
                    .subresources_of(at.schema)
                    .map(|schema| (Position { schema, ..at }, base)),
            );
        }
    }

    /// Reads where the pointers lead: a schema found there can declare the URI others wait for.
    fn follow_pointers(&mut self) {
        while let Some((id, pointer)) = self.ready.pop() {
            if let Some(at) = self.get_mut(id).at
                && self.followed.insert((id, pointer.clone()))
                && let Some(schema) = referencing::pointer(at.schema, &pointer)
            {
                self.subschemas(Position { schema, ..at }, id);
            }
        }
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
        for (name, schema) in [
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
            assert!(clash_among(&[document], draft).is_none(), "{name}");
            let elapsed = started.elapsed();
            assert!(elapsed < Duration::from_secs(20), "{name}: {elapsed:?}");
        }
    }
}
