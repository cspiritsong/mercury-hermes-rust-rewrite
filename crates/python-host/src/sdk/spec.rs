//! The tables that `sdk-generate` writes and that `construct` reads.

use pyo3::Python;
use pyo3::prelude::Bound;
use pyo3::types::PyString;
use std::borrow::Cow;

/// The one place that names the SDK package. Tables name its modules relative to it: `.services`.
pub const PACKAGE: &str = "hermes_sdk";

/// The full module name of a table name: `.` is the package, `.x` is inside it, others are as is.
pub fn full(module: &str) -> Cow<'_, str> {
    match module.strip_prefix('.') {
        Some("") => Cow::Borrowed(PACKAGE),
        Some(inner) => Cow::Owned(format!("{PACKAGE}.{inner}")),
        None => Cow::Borrowed(module),
    }
}

/// The `__module__` value of an object. Interned: the objects of one module share one `str`, as
/// in Python, so that `pickle` writes the name once.
pub fn module_string<'py>(py: Python<'py>, module: &str) -> Bound<'py, PyString> {
    PyString::intern(py, &full(module))
}

/// One Python expression from a Nous declaration, as data.
pub enum Expr {
    Ref(&'static str, &'static str),
    None,
    Ellipsis,
    Str(&'static str),
    Int(i64),
    Bool(bool),
    Sub(&'static Expr, &'static Expr),
    Or(&'static Expr, &'static Expr),
    List(&'static [Expr]),
    Tuple(&'static [Expr]),
    EmptyFrozenset,
}

pub enum Factory {
    /// A function that the module has.
    Named(&'static str, &'static str),
    /// `lambda: MappingProxyType({})`, with its module and qualified name.
    EmptyMappingProxy(&'static str, &'static str),
}

pub enum Initial {
    Required,
    Value(Expr),
    Factory(Factory),
}

/// The methods that are ported by hand. `native::run` gives each one its code.
#[derive(Clone, Copy)]
pub enum Port {
    EventPostInit,
    CliArgumentPostInit,
    CliArgumentValidateValues,
    CliResultPostInit,
    ForwardPostInit,
    ButtonPostInit,
    HttpRoutePostInit,
    PlatformPostInit,
    InvocationServices,
    InvocationSession,
    ToolCallInterrupted,
    ServicesDataDir,
}

pub enum Body {
    /// Not ported: a call raises.
    NotOffered {
        property: bool,
    },
    Ported(Port),
    PortedProperty(Port),
}

pub struct Method {
    pub name: &'static str,
    pub body: Body,
}

pub struct Field {
    pub name: &'static str,
    pub annotation: Expr,
    pub initial: Initial,
    pub repr: bool,
    pub compare: bool,
    pub kw_only: Option<bool>,
}

pub struct Pydantic {
    pub config: &'static [(&'static str, Expr)],
    pub rebuild: &'static [(&'static str, Expr)],
}

pub struct Record {
    pub module: &'static str,
    pub name: &'static str,
    pub doc: Option<&'static str>,
    pub bases: &'static [Expr],
    pub frozen: bool,
    pub slots: bool,
    pub kw_only: bool,
    pub pydantic: Option<Pydantic>,
    pub fields: &'static [Field],
    pub methods: &'static [Method],
}

pub enum Item {
    Record(Record),
    /// An undecorated subclass of a record.
    Subclass {
        module: &'static str,
        name: &'static str,
        doc: Option<&'static str>,
        base: Expr,
    },
    TypedDict {
        module: &'static str,
        name: &'static str,
        doc: Option<&'static str>,
        fields: &'static [(&'static str, Expr)],
    },
    StrEnum {
        module: &'static str,
        name: &'static str,
        doc: Option<&'static str>,
        members: &'static [(&'static str, &'static str)],
    },
    /// An annotation target with the member names of Nous. A member call is not offered.
    Protocol {
        module: &'static str,
        name: &'static str,
        doc: Option<&'static str>,
        bases: &'static [Expr],
        methods: &'static [&'static str],
    },
    NewType {
        module: &'static str,
        name: &'static str,
        supertype: Expr,
    },
    TypeVar {
        module: &'static str,
        name: &'static str,
        options: &'static [(&'static str, Expr)],
    },
    Alias {
        module: &'static str,
        name: &'static str,
        value: Expr,
    },
    Reexport {
        module: &'static str,
        name: &'static str,
        from_module: &'static str,
        from_name: &'static str,
    },
}
