//! Which unretrievable `$ref` a schema that does not load is reported for.
//!
//! `referencing` retrieves the referenced files in a random order and stops at the first failure,
//! so with several failing `$ref`s it names another one from run to run. The one reported is that
//! of the URI that sorts first.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

use jsonschema::{Retrieve, Uri};
use referencing::Error;
use serde_json::{Map, Value as Json};

/// The URIs an [`EveryUri`] was refused, in order.
type Refused = Arc<Mutex<BTreeSet<String>>>;

/// The refusals an [`EveryUri`] passes on: those of the URIs of `refused` up to `last`. The
/// others of `refused` are served empty without asking again.
struct Strict {
    refused: Arc<BTreeSet<String>>,
    last: String,
}

/// Serves an empty schema for what the inner retriever refuses, so that no reference stops the
/// registry from reading the others.
pub(super) struct EveryUri<R> {
    files: R,
    strict: Option<Strict>,
    refused: Refused,
}

impl<R> EveryUri<R> {
    pub(super) fn new(files: R) -> Self {
        Self {
            files,
            strict: None,
            refused: Refused::default(),
        }
    }
}

impl<R: Retrieve> Retrieve for EveryUri<R> {
    fn retrieve(
        &self,
        uri: &Uri<String>,
    ) -> Result<Json, Box<dyn std::error::Error + Send + Sync>> {
        let passed_on = match &self.strict {
            Some(strict) if strict.refused.contains(uri.as_str()) => {
                if uri.as_str() > strict.last.as_str() {
                    return Ok(empty());
                }
                true
            }
            _ => false,
        };
        self.files.retrieve(uri).or_else(|error| {
            if passed_on {
                return Err(error);
            }
            self.refused
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(uri.as_str().to_owned());
            Ok(empty())
        })
    }
}

fn empty() -> Json {
    Json::Object(Map::new())
}

/// The failure of the URI that sorts first among those that stop `crawl` when retrieving them
/// fails. `crawl` retrieves what a schema refers to through the retriever it is given, which
/// reads one file through `files`.
///
/// `None` if `crawl` retrieves everything it needs.
///
/// Every file the schema refers to is read, as a load that succeeds reads them, so the caller
/// bounds their total, and `crawl` runs a number of times logarithmic in the references that
/// fail.
pub(super) fn first_unretrievable<R: Retrieve + Clone + 'static>(
    files: &R,
    crawl: impl Fn(EveryUri<R>) -> Result<(), Error>,
) -> Option<Error> {
    let refused = Refused::default();
    // What stops even this crawl stops the strict ones too, after the same URIs were refused
    let _ = crawl(EveryUri {
        files: files.clone(),
        strict: None,
        refused: Arc::clone(&refused),
    });
    let refused = Arc::new(std::mem::take(
        &mut *refused.lock().unwrap_or_else(PoisonError::into_inner),
    ));
    let unretrievable = |last: &String| {
        let strict = Strict {
            refused: Arc::clone(&refused),
            last: last.clone(),
        };
        crawl(EveryUri {
            files: files.clone(),
            strict: Some(strict),
            refused: Refused::default(),
        })
        .err()
        .filter(|error| matches!(error, Error::Unretrievable { .. }))
    };
    // A `$schema` that cannot be retrieved is ignored, so the first URI refused need not be the
    // one that stops the build, though it mostly is
    if let Some(error) = refused.first().and_then(&unretrievable) {
        return Some(error);
    }
    let candidates: Vec<&String> = refused.iter().collect();
    let first = candidates.partition_point(|last| unretrievable(last).is_none());
    candidates.get(first).and_then(|last| unretrievable(last))
}
