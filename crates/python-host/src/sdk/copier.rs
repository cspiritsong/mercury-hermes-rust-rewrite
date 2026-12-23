//! Bounded detached JSON copying, as `_Copy.detach` in the pinned Nous `projection.py`.

use super::spec::full;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyBool, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple, PyType};

const NODE_LIMIT: usize = 32_768;
const DEPTH_LIMIT: usize = 64;

static MAPPING: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static UNREPRESENTABLE: PyOnceLock<Py<PyType>> = PyOnceLock::new();

fn limit_error(py: Python<'_>) -> PyResult<PyErr> {
    let kind = UNREPRESENTABLE.import(py, &full(".projection"), "UnrepresentableValue")?;
    Ok(PyErr::from_type(
        kind.clone(),
        ("hook payload exceeds nesting or size limit",),
    ))
}

/// `isinstance`, which also reads `__class__`, unlike a check of the real type.
fn is_text(value: &Bound<'_, PyAny>) -> PyResult<bool> {
    value.is_instance(&value.py().get_type::<PyString>())
}

/// `str.__str__(value)`: a subclass cannot substitute its own text.
fn plain_string<'py>(py: Python<'py>, value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    py.get_type::<PyString>()
        .getattr("__str__")?
        .call1((value,))
}

/// `type(value) in (first, second)`: identity, and then equality, which a metaclass can define.
fn type_in<'py>(
    kind: &Bound<'py, PyType>,
    first: Bound<'py, PyType>,
    second: Bound<'py, PyType>,
) -> PyResult<bool> {
    if kind.is(&first) || kind.is(&second) {
        return Ok(true);
    }
    // `type` compares by identity, so only another metaclass needs the comparison.
    if kind.get_type().is(kind.py().get_type::<PyType>()) {
        return Ok(false);
    }
    PyTuple::new(kind.py(), [first, second])?.contains(kind)
}

fn exact_scalar(py: Python<'_>, value: &Bound<'_, PyAny>) -> PyResult<bool> {
    let kind = value.get_type();
    if value.is_none() || type_in(&kind, py.get_type::<PyBool>(), py.get_type::<PyInt>())? {
        return Ok(true);
    }
    if kind.is(py.get_type::<PyFloat>()) {
        return Ok(value.extract::<f64>()?.is_finite());
    }
    Ok(false)
}

/// True when the type fills CPython's iterator slot. `__iter__ = None` also fills it.
fn defines_iter(kind: &Bound<'_, PyType>) -> PyResult<bool> {
    for base in kind.getattr("__mro__")?.try_iter()? {
        if base?.getattr("__dict__")?.contains("__iter__")? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The error of an unpack when `iter()` failed. For a type without the iterator slot, CPython
/// words it as an unpack error. The `iter()` text already holds the C name of the type, which no
/// class attribute gives for every type (`functools.partial`, `re.Match`).
fn unpack_iter_error(kind: &Bound<'_, PyType>, error: PyErr) -> PyResult<PyErr> {
    let py = kind.py();
    if !error.is_instance_of::<PyTypeError>(py) || defines_iter(kind)? {
        return Ok(error);
    }
    let message = error.value(py).str()?;
    let name = message
        .to_cow()?
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix("' object is not iterable"))
        .map(str::to_owned);
    Ok(match name {
        Some(name) => PyTypeError::new_err(format!("cannot unpack non-iterable {name} object")),
        None => error,
    })
}

fn not_enough(found: usize) -> PyErr {
    PyValueError::new_err(format!(
        "not enough values to unpack (expected 2, got {found})"
    ))
}

/// `key, item = value`, with CPython's reads and messages. It reads at most three items, so an
/// endless iterator stops.
fn unpack_two<'py>(value: &Bound<'py, PyAny>) -> PyResult<(Bound<'py, PyAny>, Bound<'py, PyAny>)> {
    let py = value.py();
    let kind = value.get_type();
    let mut iterator = match value.try_iter() {
        Ok(iterator) => iterator,
        Err(error) => return Err(unpack_iter_error(&kind, error)?),
    };
    let first = iterator.next().ok_or_else(|| not_enough(0))??;
    let second = iterator.next().ok_or_else(|| not_enough(1))??;
    let Some(extra) = iterator.next() else {
        return Ok((first, second));
    };
    extra?;
    if kind.is(py.get_type::<PyList>())
        || kind.is(py.get_type::<PyTuple>())
        || kind.is(py.get_type::<PyDict>())
    {
        // A third item was read, so the size is 3 or more.
        let size = value.len()?;
        return Err(PyValueError::new_err(format!(
            "too many values to unpack (expected 2, got {size})"
        )));
    }
    Err(PyValueError::new_err(
        "too many values to unpack (expected 2)",
    ))
}

/// One node budget, shared by all fields of one event.
pub struct Copier {
    remaining: usize,
}

impl Copier {
    pub fn new() -> Self {
        Self {
            remaining: NODE_LIMIT,
        }
    }

    pub fn detach<'py>(
        &mut self,
        py: Python<'py>,
        value: &Bound<'py, PyAny>,
        depth: usize,
    ) -> PyResult<Bound<'py, PyAny>> {
        if self.remaining == 0 || depth > DEPTH_LIMIT {
            return Err(limit_error(py)?);
        }
        self.remaining = self.remaining.saturating_sub(1);
        if is_text(value)? {
            return plain_string(py, value);
        }
        if exact_scalar(py, value)? {
            return Ok(value.clone());
        }
        if value.is_instance(MAPPING.import(py, "collections.abc", "Mapping")?)? {
            return self.mapping(py, value, depth);
        }
        let kind = value.get_type();
        if type_in(&kind, py.get_type::<PyList>(), py.get_type::<PyTuple>())? {
            let result = PyList::empty(py);
            for element in value.try_iter()? {
                result.append(self.detach(py, &element?, depth.saturating_add(1))?)?;
            }
            return Ok(result.into_any());
        }
        Err(PyTypeError::new_err("not finite JSON data"))
    }

    fn mapping<'py>(
        &mut self,
        py: Python<'py>,
        value: &Bound<'py, PyAny>,
        depth: usize,
    ) -> PyResult<Bound<'py, PyAny>> {
        let result = PyDict::new(py);
        for pair in value.call_method0("items")?.try_iter()? {
            let (key, item) = unpack_two(&pair?)?;
            if !is_text(&key)? {
                return Err(PyTypeError::new_err("expected a JSON string key"));
            }
            let plain = plain_string(py, &key)?;
            if result.contains(&plain)? {
                return Err(PyValueError::new_err(format!(
                    "duplicate JSON string key: {}",
                    plain.repr()?
                )));
            }
            result.set_item(plain, self.detach(py, &item, depth.saturating_add(1))?)?;
        }
        Ok(result.into_any())
    }
}
