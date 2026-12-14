//! The Python side of the shared dump walker: classifies objects and lists their children.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use fast_yaml_core::{
    BigInt, DumpBudget, DumpDocument, DumpError, Failure, Float, HostShape, HostTracker,
    HostWalker, LimitKind, MaxDocuments, Step, Value, walk_host,
};
use pyo3::exceptions::{PyOverflowError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::critical_section::with_critical_section;
use pyo3::types::{
    PyBool, PyByteArray, PyBytes, PyDict, PyFloat, PyFrozenSet, PyInt, PyIterator, PyList,
    PyMapping, PyMemoryView, PySet, PyString, PyTuple,
};

type Walk<T> = Result<T, Failure<PyErr>>;

/// Converts one Python object, charging `budget`.
pub fn convert_document(obj: &Bound<'_, PyAny>, budget: &mut DumpBudget) -> PyResult<DumpDocument> {
    walk_host(&mut PyHost::default(), obj.clone(), budget)
}

/// Converts a stream of documents, charging each one before it is converted, so an endless
/// iterable fails at the node budget, or at `max_documents` when the caller has that limit.
///
/// The first document is the free root, as in `safe_dump`, so one document of the largest
/// allowed size still dumps.
pub fn convert_documents(
    documents: &Bound<'_, PyAny>,
    max_documents: Option<MaxDocuments>,
) -> PyResult<Vec<DumpDocument>> {
    let mut budget = DumpBudget::default();
    let mut converted = Vec::new();
    // One host for the stream: an iterator shared by two documents is refused too.
    let mut host = PyHost::default();
    for item in documents.try_iter()? {
        if let Some(max) = max_documents.filter(|max| converted.len() >= max.get()) {
            return Err(dump_error(DumpError::Limit(LimitKind::Documents(max))));
        }
        budget
            .charge_nodes(usize::from(!converted.is_empty()))
            .map_err(|kind| dump_error(DumpError::Limit(kind)))?;
        converted.push(walk_host(&mut host, item?, &mut budget)?);
    }
    Ok(converted)
}

fn dump_error(error: DumpError) -> PyErr {
    PyValueError::new_err(error.to_string())
}

#[derive(Default)]
struct PyHost<'py> {
    /// The iterators read so far by address, held so an address cannot be reused.
    read: HashMap<usize, Bound<'py, PyIterator>>,
}

impl<'py> PyHost<'py> {
    /// [`claim`](Self::claim), skipped for the built-ins whose every iterator is a fresh one, so
    /// none of theirs is kept.
    fn claim_unless_re_iterable(
        &mut self,
        object: &Bound<'py, PyAny>,
        iterator: &Bound<'py, PyIterator>,
    ) -> Walk<()> {
        if object.is_exact_instance_of::<PyTuple>()
            || object.is_exact_instance_of::<PySet>()
            || object.is_exact_instance_of::<PyFrozenSet>()
        {
            return Ok(());
        }
        self.claim(iterator)
    }

    /// Marks `iterator` as read, refusing one that was read before: it would yield nothing.
    fn claim(&mut self, iterator: &Bound<'py, PyIterator>) -> Walk<()> {
        match self.read.entry(iterator.as_ptr().addr()) {
            Entry::Occupied(_) => Err(DumpError::ConsumedIterator.into()),
            Entry::Vacant(slot) => {
                slot.insert(iterator.clone());
                Ok(())
            }
        }
    }

    /// Flattens an `items()` iterable of `(key, value)` pairs into `[k, v, k, v, ...]`.
    fn pairs(
        &mut self,
        items: &Bound<'py, PyAny>,
        budget: &mut DumpBudget,
    ) -> Walk<Vec<Bound<'py, PyAny>>> {
        let iter = items.try_iter().map_err(Failure::Host)?;
        self.claim(&iter)?;
        let mut children = Vec::new();
        let mut held = *budget;
        for item in iter {
            // Each member costs a key node and a value node.
            budget.charge_nodes(2)?;
            let pair = item
                .map_err(Failure::Host)?
                .cast_into::<PyTuple>()
                .ok()
                .filter(|pair| pair.len() == 2)
                .ok_or_else(|| {
                    Failure::Host(PyTypeError::new_err(
                        "items() must yield (key, value) pairs",
                    ))
                })?;
            for part in [0, 1] {
                let part = pair.get_item(part).map_err(Failure::Host)?;
                hold(&part, &mut held)?;
                children.push(part);
            }
        }
        Ok(children)
    }
}

/// A container object and how its children are read.
struct PyContainer<'py> {
    object: Bound<'py, PyAny>,
    source: Source<'py>,
}

enum Source<'py> {
    List(Bound<'py, PyList>),
    Dict(Bound<'py, PyDict>),
    Mapping(Bound<'py, PyMapping>),
    Set,
    Iterable(Bound<'py, PyIterator>),
    Items(Bound<'py, PyAny>),
}

/// The objects open on the walk's stack, held so their addresses cannot be reused.
struct PyTracker<'py> {
    open: Vec<Bound<'py, PyAny>>,
    depths: HashMap<usize, usize>,
}

impl<'py> HostTracker<Bound<'py, PyAny>> for PyTracker<'py> {
    type Error = PyErr;

    fn enter(&mut self, object: &Bound<'py, PyAny>) -> PyResult<Option<usize>> {
        match self.depths.entry(object.as_ptr().addr()) {
            Entry::Occupied(open) => Ok(Some(*open.get())),
            Entry::Vacant(slot) => {
                slot.insert(self.open.len());
                self.open.push(object.clone());
                Ok(None)
            }
        }
    }

    fn leave(&mut self) -> PyResult<()> {
        if let Some(closed) = self.open.pop() {
            self.depths.remove(&closed.as_ptr().addr());
        }
        Ok(())
    }
}

impl<'py> HostWalker for PyHost<'py> {
    type Item = Bound<'py, PyAny>;
    type Container = PyContainer<'py>;
    type Key = Bound<'py, PyAny>;
    type Error = PyErr;
    type Tracker = PyTracker<'py>;

    fn classify(
        &mut self,
        obj: Bound<'py, PyAny>,
        budget: &mut DumpBudget,
    ) -> Walk<Step<PyContainer<'py>>> {
        if let Some(scalar) = scalar(&obj).map_err(Failure::Host)? {
            match &scalar {
                Value::String(text) => budget.charge(text.len())?,
                Value::BigInt(big) => budget.charge(big.canonical().len())?,
                _ => {}
            }
            return Ok(Step::Scalar(scalar));
        }
        let (shape, source) = source(&obj).map_err(Failure::Host)?;
        Ok(Step::Container(
            shape,
            PyContainer {
                object: obj,
                source,
            },
        ))
    }

    fn children(
        &mut self,
        container: PyContainer<'py>,
        budget: &mut DumpBudget,
    ) -> Walk<Vec<Bound<'py, PyAny>>> {
        let PyContainer { object, source } = container;
        match source {
            // The critical sections keep other threads of a free-threaded interpreter from
            // resizing a container between charging for it and copying it.
            Source::List(list) => with_critical_section(list.as_any(), || {
                budget.charge_nodes(list.len())?;
                Ok(list.iter().collect())
            }),
            Source::Dict(dict) => with_critical_section(dict.as_any(), || {
                // Each member costs a key node and a value node.
                budget.charge_nodes(dict.len().saturating_mul(2))?;
                let mut children = Vec::with_capacity(dict.len() * 2);
                for (key, value) in dict.iter() {
                    children.push(key);
                    children.push(value);
                }
                Ok(children)
            }),
            Source::Mapping(mapping) => {
                let items = mapping.items().map_err(Failure::Host)?;
                self.pairs(items.as_any(), budget)
            }
            Source::Set => {
                let iter = object.try_iter().map_err(Failure::Host)?;
                self.claim_unless_re_iterable(&object, &iter)?;
                collect_charged(iter, budget)
            }
            Source::Iterable(iter) => {
                self.claim_unless_re_iterable(&object, &iter)?;
                collect_charged(iter, budget)
            }
            Source::Items(items) => self.pairs(&items, budget),
        }
    }

    fn tracker(&mut self) -> PyResult<PyTracker<'py>> {
        Ok(PyTracker {
            open: Vec::new(),
            depths: HashMap::new(),
        })
    }

    fn key(&self, container: &PyContainer<'py>) -> Bound<'py, PyAny> {
        container.object.clone()
    }

    fn dump_error(error: DumpError) -> PyErr {
        dump_error(error)
    }
}

/// Names the shape of a list, dict, `collections.abc.Mapping`, set, other iterable, or
/// `items()` provider.
///
/// Bytes-like objects are refused: iterating them would silently turn binary data into a
/// list of integers.
fn source<'py>(obj: &Bound<'py, PyAny>) -> PyResult<(HostShape, Source<'py>)> {
    if obj.is_instance_of::<PyBytes>()
        || obj.is_instance_of::<PyByteArray>()
        || obj.is_instance_of::<PyMemoryView>()
    {
        return Err(unserializable(obj)?);
    }
    if let Ok(list) = obj.cast::<PyList>() {
        return Ok((HostShape::Sequence, Source::List(list.clone())));
    }
    if let Ok(dict) = obj.cast::<PyDict>() {
        return Ok((HostShape::Mapping, Source::Dict(dict.clone())));
    }
    if let Ok(mapping) = obj.cast::<PyMapping>() {
        return Ok((HostShape::Mapping, Source::Mapping(mapping.clone())));
    }
    if obj.is_instance_of::<PySet>() || obj.is_instance_of::<PyFrozenSet>() {
        return Ok((HostShape::Set, Source::Set));
    }
    if let Ok(iter) = obj.try_iter() {
        return Ok((HostShape::Sequence, Source::Iterable(iter)));
    }
    if let Ok(items) = obj.call_method0("items") {
        return Ok((HostShape::Mapping, Source::Items(items)));
    }
    Err(unserializable(obj)?)
}

/// Converts `None`, bool, int, float and str; `None` result means "not a scalar".
fn scalar(obj: &Bound<'_, PyAny>) -> PyResult<Option<Value>> {
    let scalar = if obj.is_none() {
        Value::Null
    } else if obj.is_instance_of::<PyBool>() {
        // bool is checked before int: it is a subclass of int in Python
        Value::Bool(obj.extract()?)
    } else if obj.is_instance_of::<PyInt>() {
        return match obj.extract::<i64>() {
            Ok(i) => Ok(Some(Value::Int(i))),
            Err(e) if e.is_instance_of::<PyOverflowError>(obj.py()) => {
                let digits: String = obj
                    .py()
                    .get_type::<PyInt>()
                    .call_method1("__format__", (obj, "d"))?
                    .extract()?;
                let big = BigInt::parse(&digits).ok_or_else(|| {
                    PyTypeError::new_err("int did not format as a decimal integer")
                })?;
                Ok(Some(Value::BigInt(big)))
            }
            Err(e) => Err(e),
        };
    } else if obj.is_instance_of::<PyFloat>() {
        Value::Float(Float::new(obj.extract()?))
    } else if obj.is_instance_of::<PyString>() {
        Value::String(obj.extract()?)
    } else {
        return Ok(None);
    };
    Ok(Some(scalar))
}

/// Charges the text of a string about to be held to `held`, a copy of the budget: strings are
/// charged when visited, which for an endless iterator of large ones is never.
fn hold(item: &Bound<'_, PyAny>, held: &mut DumpBudget) -> Walk<()> {
    if let Ok(text) = item.cast::<PyString>() {
        // A string has at least one byte of UTF-8 per code point.
        held.charge(text.len().map_err(Failure::Host)?)?;
    }
    Ok(())
}

/// Collects `items`, charging one node before each element is stored, so an unbounded iterable
/// fails at the node budget instead of exhausting memory.
fn collect_charged<'py>(
    items: Bound<'py, PyIterator>,
    budget: &mut DumpBudget,
) -> Walk<Vec<Bound<'py, PyAny>>> {
    let mut collected = Vec::new();
    let mut held = *budget;
    for item in items {
        budget.charge_nodes(1)?;
        let item = item.map_err(Failure::Host)?;
        hold(&item, &mut held)?;
        collected.push(item);
    }
    Ok(collected)
}

fn unserializable(obj: &Bound<'_, PyAny>) -> PyResult<PyErr> {
    Ok(PyTypeError::new_err(format!(
        "Cannot serialize object of type '{}' to YAML",
        obj.get_type().name()?
    )))
}
