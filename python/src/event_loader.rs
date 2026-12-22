//! Event-based YAML-to-Python loader.
//!
//! The Python host of [`fast_yaml_core::host_load`], which owns the structural loading rules.
//! It consumes events directly instead of `saphyr`'s `YamlLoader`, which silently drops
//! core-schema collection tags (`!!set`, `!!omap`, …).

use fast_yaml_core::events::{EventStream, EventTape, ScalarStyle, Tag, TapeReader};
use fast_yaml_core::host_load::{HostBuilder, Merge, Pair, load_documents};
use fast_yaml_core::merge::{MergeError, MergeSource, MergeTarget, merge_into};
use fast_yaml_core::{
    DocumentIndex, KeyError, NormalizedInput, ParseError, ParseLimits, SourcePosition,
};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyFloat, PyList, PySet};

use crate::numeric_keys::{NumericKeys, fill_set};
use crate::repr_to_python;

const COMPLEX_KEY_MESSAGE: &str =
    "YAML complex keys (sequences or mappings as keys) are not supported as Python dict keys";

/// Parse all YAML documents from `input` into Python objects.
///
/// Every alias refers to the object of its anchor, so a recursive alias builds a cycle. A stream
/// without a document (empty, blank or only comments) loads as no document, like `PyYAML`.
///
/// # Errors
///
/// Returns `PyValueError` on invalid YAML syntax, when `limits` are exceeded, or when a
/// mapping or set holds keys that YAML keeps distinct but Python equality would merge
/// (`1`, `true` and `1.0`).
pub fn load_all(py: Python<'_>, input: &str, limits: ParseLimits) -> PyResult<Vec<Py<PyAny>>> {
    let normalized = NormalizedInput::new(input).map_err(|e| limit_err(&e))?;
    let mut stream = EventStream::new(&normalized, limits).linking_recursive_aliases();
    load_documents(&mut PyBuilder::new(py), &mut stream).map_err(|e| e.0)
}

/// Builds the documents of the tapes of one stream, like [`load_all`] on its text.
///
/// # Errors
///
/// Returns the first error in document order, as [`load_all`] would.
pub fn load_tapes(
    py: Python<'_>,
    mut tapes: TapeReader<impl Iterator<Item = EventTape>>,
) -> PyResult<Vec<Py<PyAny>>> {
    load_documents(&mut PyBuilder::new(py), &mut tapes).map_err(|e| e.0)
}

/// A Python exception as the builder's error.
struct LoadError(PyErr);

impl From<ParseError> for LoadError {
    fn from(error: ParseError) -> Self {
        Self(limit_err(&error))
    }
}

impl From<PyErr> for LoadError {
    fn from(error: PyErr) -> Self {
        Self(error)
    }
}

struct PyBuilder<'py> {
    py: Python<'py>,
    /// The one NaN object of this load: `nan != nan`, so dict lookups only collapse NaN keys by identity.
    nan: Option<Py<PyAny>>,
}

impl<'py> PyBuilder<'py> {
    const fn new(py: Python<'py>) -> Self {
        Self { py, nan: None }
    }

    /// Replaces every NaN with the load's single NaN object so NaN keys collapse like in core.
    fn share_nan(&mut self, value: Py<PyAny>) -> Py<PyAny> {
        let is_nan = value
            .bind(self.py)
            .cast_exact::<PyFloat>()
            .is_ok_and(|float| float.value().is_nan());
        if is_nan {
            self.nan.get_or_insert(value).clone_ref(self.py)
        } else {
            value
        }
    }
}

impl<'py> HostBuilder for PyBuilder<'py> {
    type Node = Py<PyAny>;
    type Error = LoadError;
    type OpenSequence = Bound<'py, PyList>;
    type OpenMapping = Bound<'py, PyDict>;
    type OpenSet = Bound<'py, PySet>;

    fn share(&mut self, node: &Py<PyAny>) -> Py<PyAny> {
        node.clone_ref(self.py)
    }

    fn null(&mut self) -> Result<Py<PyAny>, LoadError> {
        Ok(self.py.None())
    }

    fn scalar(
        &mut self,
        value: &str,
        style: ScalarStyle,
        tag: Option<&Tag<'_>>,
    ) -> Result<Py<PyAny>, LoadError> {
        let value = repr_to_python(self.py, value, style, tag)?;
        Ok(self.share_nan(value))
    }

    fn open_sequence(&mut self) -> Result<(Py<PyAny>, Bound<'py, PyList>), LoadError> {
        let list = PyList::empty(self.py);
        Ok((list.clone().into_any().unbind(), list))
    }

    fn open_mapping(&mut self) -> Result<(Py<PyAny>, Bound<'py, PyDict>), LoadError> {
        let dict = PyDict::new(self.py);
        Ok((dict.clone().into_any().unbind(), dict))
    }

    fn open_set(&mut self) -> Result<(Py<PyAny>, Bound<'py, PySet>), LoadError> {
        let set = PySet::empty(self.py)?;
        Ok((set.clone().into_any().unbind(), set))
    }

    fn check_key(&mut self, key: &Py<PyAny>) -> Result<(), LoadError> {
        Ok(reject_complex_key(key.bind(self.py))?)
    }

    fn close_sequence(
        &mut self,
        list: Bound<'py, PyList>,
        items: Vec<Py<PyAny>>,
    ) -> Result<(), LoadError> {
        for item in items {
            list.append(item)?;
        }
        Ok(())
    }

    fn close_mapping(
        &mut self,
        dict: Bound<'py, PyDict>,
        merge: Option<Merge<Py<PyAny>>>,
        pairs: Vec<Pair<Py<PyAny>>>,
        document: DocumentIndex,
    ) -> Result<(), LoadError> {
        Ok(fill_mapping(&dict, merge, &pairs, document)?)
    }

    fn close_set(
        &mut self,
        set: Bound<'py, PySet>,
        members: Vec<(Py<PyAny>, SourcePosition)>,
        document: DocumentIndex,
    ) -> Result<(), LoadError> {
        let keys: Vec<_> = members
            .iter()
            .map(|(key, _)| key.bind(self.py).clone())
            .collect();
        match fill_set(&set, &keys)? {
            Ok(()) => Ok(()),
            Err((index, error)) => Err(key_err(error, members[index].1, document).into()),
        }
    }
}

/// The position of a key that `merge_into` reported on; it only reports keys it was given.
fn known(at: Option<SourcePosition>) -> SourcePosition {
    at.unwrap_or_else(|| unreachable!("a merge failure names a key that has a position"))
}

/// Why a mapping could not be built.
enum PyMergeFailure {
    /// A `<<` value that is neither a mapping nor a sequence of mappings.
    Rejected(MergeError),
    /// Keys that YAML keeps distinct but a Python dict would merge.
    Clash(KeyError, KeyOrigin),
    Py(PyErr),
}

impl From<MergeError> for PyMergeFailure {
    fn from(error: MergeError) -> Self {
        Self::Rejected(error)
    }
}

impl From<PyErr> for PyMergeFailure {
    fn from(err: PyErr) -> Self {
        Self::Py(err)
    }
}

/// Where the incoming key of a clash came from.
#[derive(Clone, Copy)]
enum KeyOrigin {
    /// Absorbed from a `<<` source.
    Merged,
    /// The explicit pair with this index.
    Explicit(usize),
}

/// `PyDict` sink for [`merge_into`].
///
/// Relies on the [`MergeTarget::set`] contract (one call per explicit pair, in order) to map a
/// failure back to the pair's source position.
struct PyMergeTarget<'py> {
    dict: Bound<'py, PyDict>,
    numeric: NumericKeys<'py>,
    /// Whether the mapping has a `<<`; explicit keys were already checked against each other, so
    /// any clash left is with a merged key and is reported at the `<<`.
    has_merge: bool,
    /// Explicit pairs applied so far; `set` is only called for those.
    explicit_seen: usize,
}

impl<'py> PyMergeTarget<'py> {
    fn new(dict: Bound<'py, PyDict>, has_merge: bool) -> Self {
        Self {
            numeric: NumericKeys::new(dict.py()),
            dict,
            has_merge,
            explicit_seen: 0,
        }
    }

    fn check(&mut self, key: &Bound<'py, PyAny>, origin: KeyOrigin) -> Result<(), PyMergeFailure> {
        self.numeric
            .record(key)?
            .map_or(Ok(()), |clash| Err(PyMergeFailure::Clash(clash, origin)))
    }
}

impl<'py> MergeTarget for PyMergeTarget<'py> {
    type Node = Bound<'py, PyAny>;
    type Error = PyMergeFailure;
    type Entries = Vec<(Bound<'py, PyAny>, Bound<'py, PyAny>)>;
    type Items = Vec<Bound<'py, PyAny>>;

    fn classify(
        &self,
        node: Bound<'py, PyAny>,
    ) -> Result<MergeSource<Self::Entries, Self::Items>, PyMergeFailure> {
        if let Ok(dict) = node.cast::<PyDict>() {
            return Ok(MergeSource::Mapping(dict.iter().collect()));
        }
        if let Ok(list) = node.cast::<PyList>() {
            return Ok(MergeSource::Sequence(list.iter().collect()));
        }
        if node.cast::<PySet>().is_ok() {
            return Ok(MergeSource::Set);
        }
        Ok(MergeSource::Other)
    }

    fn set_if_absent(
        &mut self,
        key: Bound<'py, PyAny>,
        value: Bound<'py, PyAny>,
    ) -> Result<(), PyMergeFailure> {
        self.check(&key, KeyOrigin::Merged)?;
        if self.dict.contains(&key)? {
            return Ok(());
        }
        Ok(self.dict.set_item(key, value)?)
    }

    fn set(
        &mut self,
        key: Bound<'py, PyAny>,
        value: Bound<'py, PyAny>,
    ) -> Result<(), PyMergeFailure> {
        let index = self.explicit_seen;
        self.explicit_seen += 1;
        let origin = if self.has_merge {
            KeyOrigin::Merged
        } else {
            KeyOrigin::Explicit(index)
        };
        self.check(&key, origin)?;
        Ok(self.dict.set_item(key, value)?)
    }
}

/// Fills `dict` from explicit pairs and the YAML 1.1 merge key (`<<`).
///
/// Key order and precedence follow [`fast_yaml_core::merge`].
fn fill_mapping(
    dict: &Bound<'_, PyDict>,
    merge: Option<Merge<Py<PyAny>>>,
    explicit: &[Pair<Py<PyAny>>],
    document: DocumentIndex,
) -> PyResult<()> {
    let py = dict.py();
    let merge_at = merge.as_ref().map(|m| m.at);
    if merge.is_some() {
        let mut explicit_keys = NumericKeys::new(py);
        for pair in explicit {
            if let Some(clash) = explicit_keys.record(pair.key.bind(py))? {
                return Err(key_err(clash, known(Some(pair.at)), document));
            }
        }
    }
    let mut target = PyMergeTarget::new(dict.clone(), merge.is_some());
    merge_into(
        &mut target,
        merge.map(|m| m.value.into_bound(py)),
        explicit
            .iter()
            .map(|p| (p.key.bind(py).clone(), p.value.bind(py).clone())),
    )
    .map_err(|failure| match failure {
        PyMergeFailure::Rejected(error) => limit_err(&ParseError::Merge {
            error,
            at: known(merge_at),
            document,
        }),
        PyMergeFailure::Clash(clash, origin) => match origin {
            KeyOrigin::Merged => key_err(clash.through_merge(), known(merge_at), document),
            KeyOrigin::Explicit(index) => {
                key_err(clash, known(explicit.get(index).map(|p| p.at)), document)
            }
        },
        PyMergeFailure::Py(err) => err,
    })
}

/// Rejects unhashable complex keys (and set members) with the same error as the original pipeline.
fn reject_complex_key(key: &Bound<'_, PyAny>) -> PyResult<()> {
    if key.cast::<PyList>().is_ok() || key.cast::<PyDict>().is_ok() || key.cast::<PySet>().is_ok() {
        return Err(PyValueError::new_err(COMPLEX_KEY_MESSAGE));
    }
    Ok(())
}

fn key_err(error: KeyError, at: SourcePosition, document: DocumentIndex) -> PyErr {
    limit_err(&ParseError::Key {
        error,
        at,
        document,
    })
}

/// The exception of a parse error, the same for the sequential and parallel loaders.
pub fn limit_err(e: &ParseError) -> PyErr {
    PyValueError::new_err(format!("YAML parse error: {e}"))
}
