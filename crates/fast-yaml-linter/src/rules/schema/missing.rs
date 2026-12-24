//! The files that a `$ref` leads to and that the crawl of `referencing` passes over.
//!
//! `referencing` follows the pointer of only one of the references that name a file, and
//! without percent-decoding it, so what the others lead to is not retrieved. Which files are
//! missing is asked of its own resolver, over the files registered so far.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use jsonschema::{Registry, Retrieve};
use referencing::Error;
use serde_json::Value as Json;

use super::failures::EveryUri;
use super::ids::{Conditionals, DeclaredIds, subschemas_of};
use super::{MAX_REREAD_BYTES, Reads, Sandbox, read_known, registry_of};

/// How many times the files found missing are registered to look behind them.
const MAX_ROUNDS: usize = 16;

/// Declares the files that the `$ref`s of `schema`, the document at `uri`, need beyond those
/// `ids` was told of. `false`, and `ids` is told of none, if there are none or they take more
/// than [`MAX_REREAD_BYTES`] with the `read` bytes already read.
pub(super) fn declare(
    ids: &DeclaredIds,
    uri: &str,
    schema: &Json,
    root: &Path,
    read: &mut u64,
) -> bool {
    let bytes = Arc::new(AtomicU64::new(*read));
    let files = |ids, read| Sandbox {
        root: root.to_owned(),
        patterns: None,
        ids,
        read,
    };
    let reads = Reads {
        bytes: Arc::clone(&bytes),
        last: MAX_REREAD_BYTES,
    };
    // A file that is not registered in the end must not count as one that `ids` was told of
    let found = ids.fork();
    let declaring = files(Some(found.clone()), Some(reads));
    let start = found.served().len();
    for _ in 0..MAX_ROUNDS {
        let before = found.served().len();
        let known = read_known(&found, uri, schema, &files(None, None), false);
        let Ok(registry) = registry_of(schema, uri, EveryUri::new(declaring.clone()), &known)
            .and_then(jsonschema::RegistryBuilder::prepare)
        else {
            break;
        };
        for missing in unresolved(&registry, uri) {
            if let Ok(missing) = referencing::uri::from_str(&missing) {
                let _ = declaring.retrieve(&missing);
            }
        }
        if found.served().len() == before {
            break;
        }
    }
    *read = bytes.load(Ordering::Relaxed);
    let served = found.served();
    let complete = *read <= MAX_REREAD_BYTES && served.len() > start;
    if complete {
        for (served, file) in served {
            ids.declare(&served, &file);
        }
    }
    complete
}

/// The URIs that `$ref`s reached from the document at `uri` find no resource for.
fn unresolved(registry: &Registry<'_>, uri: &str) -> BTreeSet<String> {
    let mut missing = BTreeSet::new();
    let Ok(base) = referencing::uri::from_str(uri) else {
        return missing;
    };
    let Ok(root) = registry.resolver(base).lookup("") else {
        return missing;
    };
    let mut pending = vec![root.into_inner()];
    let mut visited = HashSet::new();
    while let Some((schema, resolver, draft)) = pending.pop() {
        // Once per base: a reference resolves against it
        if !visited.insert((
            std::ptr::from_ref(schema).addr(),
            resolver.base_uri(),
            draft,
        )) {
            continue;
        }
        let Some(object) = schema.as_object() else {
            continue;
        };
        if let Some(reference) = object.get("$ref").and_then(Json::as_str) {
            match resolver.lookup(reference) {
                Ok(target) => pending.push(target.into_inner()),
                Err(Error::Unretrievable { uri, .. }) => {
                    missing.insert(uri);
                }
                Err(_) => {}
            }
        }
        for child in subschemas_of(draft, schema, Conditionals::Skip) {
            let draft = draft.detect(child);
            if let Ok(resolver) = resolver.in_subresource(draft.create_resource_ref(child)) {
                pending.push((child, resolver, draft));
            }
        }
    }
    missing
}
