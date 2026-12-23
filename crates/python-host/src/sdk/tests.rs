//! Behaviour tests of the hand-written parts. The expected errors are the Nous errors; the lab
//! probes compare the same operations with a live Nous SDK.
//!
//! Each case is one Python expression over the installed SDK, with its expected result.

use super::spec::{PACKAGE, full, module_string};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyModule};
use std::ffi::CStr;

static INSTALLED: PyOnceLock<()> = PyOnceLock::new();

/// The names that a case can use.
pub fn names(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
    let tools = super::slice_tests::tools();
    INSTALLED.get_or_try_init(py, || super::lab::install_once(py, &tools))?;
    let names = PyDict::new(py);
    for module in ["actions", "commands", "hooks", "middleware", "models"]
        .iter()
        .chain(&["platform", "projection", "services", "snapshots"])
    {
        let name = full(&format!(".{module}")).into_owned();
        names.set_item(*module, PyModule::import(py, name.as_str())?)?;
    }
    for module in [
        "copy",
        "dataclasses",
        "datetime",
        "functools",
        "inspect",
        "json",
        "pickle",
        "re",
        "types",
        "typing",
    ] {
        names.set_item(module, PyModule::import(py, module)?)?;
    }
    names.set_item("abc", PyModule::import(py, "collections.abc")?)?;
    // A `Mapping` whose one `items()` entry is `pair`.
    let items = c"lambda pair: type('Items', (abc.Mapping,), {'__getitem__': len, '__iter__': len, '__len__': len, 'items': lambda self: [pair]})()";
    let items = py.eval(items, Some(&names), None)?;
    names.set_item("items_of", items)?;
    // `levels` lists around one number.
    let deep = c"lambda levels: functools.reduce(lambda inner, _: [inner], range(levels), 1)";
    let deep = py.eval(deep, Some(&names), None)?;
    names.set_item("deep", deep)?;
    // A value with the given truths, one for each read. The last one stays.
    let turns = c"lambda *truths: type('Turns', (), {'__bool__': lambda self, left=list(truths): left.pop(0) if len(left) > 1 else left[0]})()";
    let turns = py.eval(turns, Some(&names), None)?;
    names.set_item("turns", turns)?;
    Ok(names)
}

/// `ok <repr>` for a value, `<type>: <message>` for an error.
fn outcome(py: Python<'_>, names: &Bound<'_, PyDict>, case: &CStr) -> PyResult<String> {
    match py.eval(case, Some(names), None) {
        Ok(value) => Ok(format!("ok {}", value.repr()?)),
        Err(error) => Ok(format!(
            "{}: {}",
            error.get_type(py).name()?,
            error.value(py).str()?
        )),
    }
}

/// An expected text that starts with `ok` is the start of a result, another is part of an error.
fn check(cases: &[(&CStr, &str)]) -> PyResult<()> {
    Python::initialize();
    Python::attach(|py| check_in(&names(py)?, cases))
}

pub fn check_in(names: &Bound<'_, PyDict>, cases: &[(&CStr, &str)]) -> PyResult<()> {
    for (case, expected) in cases {
        let found = outcome(names.py(), names, case)?;
        let wanted = if expected.starts_with("ok") {
            found.starts_with(expected)
        } else {
            !found.starts_with("ok") && found.contains(expected)
        };
        assert!(wanted, "{case:?}: expected {expected:?}, found {found:?}");
    }
    Ok(())
}

#[test]
fn table_names_are_full_names_of_the_package() {
    assert_eq!(full("."), PACKAGE);
    assert_eq!(full(".services"), format!("{PACKAGE}.services"));
    assert_eq!(full("collections.abc"), "collections.abc");
}

#[test]
fn one_module_string_for_one_module() {
    Python::initialize();
    Python::attach(|py| {
        assert!(module_string(py, ".services").is(module_string(py, ".services")));
    });
}

#[test]
fn cli_argument_names_and_kinds() -> PyResult<()> {
    check(&[
        (c"commands.CliArgument('x')", "ok CliArgument(name='x'"),
        (c"commands.CliArgument('--x-y')", "ok "),
        (
            c"commands.CliArgument('')",
            "ValueError: Invalid CLI argument: ",
        ),
        (
            c"commands.CliArgument('1a')",
            "ValueError: Invalid CLI argument: 1a",
        ),
        (
            c"commands.CliArgument('_x')",
            "ValueError: Invalid CLI argument: _x",
        ),
        (
            c"commands.CliArgument('func')",
            "ValueError: Invalid CLI argument: func",
        ),
        (
            c"commands.CliArgument('--command')",
            "ValueError: Invalid CLI argument: --command",
        ),
        (
            c"commands.CliArgument('help')",
            "ValueError: Invalid CLI argument: help",
        ),
        (
            c"commands.CliArgument('x', flag=True)",
            "ValueError: Boolean flags must start with --",
        ),
        (c"commands.CliArgument('--x', flag=True)", "ok "),
        (
            c"commands.CliArgument('--x', negatable=True)",
            "ValueError: Only a flag can be negatable",
        ),
        (
            c"commands.CliArgument('--x', flag=True, negatable=True)",
            "ok ",
        ),
        (
            c"commands.CliArgument('--x', kind=bool)",
            "TypeError: CLI kind must be str, int or float",
        ),
        (c"commands.CliArgument('--x', kind=float)", "ok "),
    ])
}

#[test]
fn cli_argument_combinations() -> PyResult<()> {
    check(&[
        (
            c"commands.CliArgument('--x', flag=True, choices=('a',))",
            "ValueError: Flags cannot declare values",
        ),
        (
            c"commands.CliArgument('--x', flag=True, default='a')",
            "ValueError: Flags cannot declare values",
        ),
        (
            c"commands.CliArgument('--x', flag=True, kind=int)",
            "ValueError: Flags cannot declare values",
        ),
        (
            c"commands.CliArgument('--x', flag=True, repeat=True)",
            "ValueError: Flags cannot be repeated",
        ),
        (c"commands.CliArgument('--x', repeat=True)", "ok "),
        (
            c"commands.CliArgument('--x', optional=True)",
            "ValueError: Use optional only on a positional",
        ),
        (c"commands.CliArgument('x', optional=True)", "ok "),
        (
            c"commands.CliArgument('x', repeat=True)",
            "ValueError: Repeat an option, not a positional",
        ),
    ])
}

#[test]
fn cli_argument_values() -> PyResult<()> {
    check(&[
        (
            c"commands.CliArgument('--x', default=('a',))",
            "ValueError: Tuple defaults require repeat=True",
        ),
        (
            c"commands.CliArgument('--x', repeat=True, default='a')",
            "ValueError: repeat defaults must be a tuple",
        ),
        (
            c"commands.CliArgument('--x', repeat=True, default=('a',))",
            "ok ",
        ),
        (
            c"commands.CliArgument('--x', default=1)",
            "TypeError: CLI defaults must match kind",
        ),
        (
            c"commands.CliArgument('--x', choices=(1,))",
            "TypeError: CLI choices must match kind",
        ),
        (c"commands.CliArgument('--x', choices=('a',))", "ok "),
        (
            c"commands.CliArgument('--x', choices=('a',), default='a')",
            "ok ",
        ),
        (
            c"commands.CliArgument('--x', choices=('a',), default='b')",
            "ValueError: CLI default must be in choices",
        ),
        (
            c"commands.CliArgument('--x', repeat=True, choices=('a',), default=('a',))",
            "ok ",
        ),
        (
            c"commands.CliArgument('--x', repeat=True, choices=('a',), default=('a', 'b'))",
            "ValueError: CLI default values must be in choices",
        ),
        (
            c"type('S', (commands.CliArgument,), {'_validate_values': lambda self: 1 / 0})('--x')",
            "ZeroDivisionError",
        ),
    ])
}

/// `repeat` is read again for the membership check, so a value that changes its truth counts.
#[test]
fn cli_argument_reads_repeat_for_each_check() -> PyResult<()> {
    check(&[
        (
            c"commands.CliArgument('--x', repeat=turns(True, True, True, False), choices=('a',), default=('a',))",
            "ValueError: CLI default must be in choices",
        ),
        (
            c"commands.CliArgument('--x', repeat=turns(True, True, True, True), choices=('a',), default=('a',)).name",
            "ok '--x'",
        ),
    ])
}

#[test]
fn cli_result_status() -> PyResult<()> {
    check(&[
        (
            c"commands.CliResult(status=0)",
            "ok CliResult(text='', status=0)",
        ),
        (c"commands.CliResult(status=255)", "ok "),
        (
            c"commands.CliResult(status=256)",
            "ValueError: CLI status must be between 0 and 255",
        ),
        (
            c"commands.CliResult(status=-1)",
            "ValueError: CLI status must be between 0 and 255",
        ),
        (
            c"commands.CliResult(status=True)",
            "ValueError: CLI status must be between 0 and 255",
        ),
        (
            c"commands.CliResult(status=1.0)",
            "ValueError: CLI status must be between 0 and 255",
        ),
    ])
}

#[test]
fn forward_stores_a_detached_copy() -> PyResult<()> {
    check(&[
        (
            c"middleware.Forward({'a': [1]}).value == {'a': [1]}",
            "ok True",
        ),
        (
            c"(lambda s: middleware.Forward(s).value is not s)([1])",
            "ok True",
        ),
        (c"middleware.Forward((1,)).value == [1]", "ok True"),
        (
            c"(lambda u: middleware.Forward(u).value is u)(middleware.Unavailable())",
            "ok True",
        ),
        (
            c"middleware.Forward(float('nan'))",
            "TypeError: not finite JSON data",
        ),
    ])
}

/// The unpack message names the type as CPython's `tp_name` does, and a class that has the slot
/// keeps the `iter()` error.
#[test]
fn a_bad_pair_gets_the_cpython_unpack_message() -> PyResult<()> {
    check(&[
        (
            c"middleware.Forward(items_of(5))",
            "TypeError: cannot unpack non-iterable int object",
        ),
        (
            c"middleware.Forward(items_of(datetime.date(2000, 1, 1)))",
            "TypeError: cannot unpack non-iterable datetime.date object",
        ),
        (
            c"middleware.Forward(items_of(functools.partial(len)))",
            "TypeError: cannot unpack non-iterable functools.partial object",
        ),
        (
            c"middleware.Forward(items_of(re.match('a', 'a')))",
            "TypeError: cannot unpack non-iterable re.Match object",
        ),
        (
            c"middleware.Forward(items_of(type('P', (), {'__module__': 'm'})()))",
            "TypeError: cannot unpack non-iterable P object",
        ),
        (
            c"middleware.Forward(items_of(type('N', (), {'__iter__': None})()))",
            "TypeError: 'N' object is not iterable",
        ),
    ])
}

#[test]
fn a_pair_of_the_wrong_size_or_without_items() -> PyResult<()> {
    check(&[
        (
            c"middleware.Forward(items_of([1, 2, 3]))",
            "ValueError: too many values to unpack (expected 2, got 3)",
        ),
        (
            c"middleware.Forward(items_of((1, 2, 3)))",
            "ValueError: too many values to unpack (expected 2, got 3)",
        ),
        (
            c"middleware.Forward(items_of({1: 1, 2: 2, 3: 3}))",
            "ValueError: too many values to unpack (expected 2, got 3)",
        ),
        (
            c"middleware.Forward(items_of(range(3)))",
            "ValueError: too many values to unpack (expected 2)",
        ),
        (
            c"middleware.Forward(items_of(type('N', (), {'__getitem__': None})()))",
            "TypeError: 'NoneType' object is not callable",
        ),
        (
            c"middleware.Forward(items_of(type('N', (), {'__iter__': lambda self: {}['gone']})()))",
            "KeyError: 'gone'",
        ),
        (
            c"middleware.Forward(items_of(type('N', (), {'__iter__': lambda self: len(1)})()))",
            "TypeError: object of type 'int' has no len()",
        ),
    ])
}

#[test]
fn the_copy_stops_at_the_depth_and_size_limits() -> PyResult<()> {
    check(&[
        (c"middleware.Forward(deep(64)).lossy", "ok False"),
        (
            c"middleware.Forward(deep(65))",
            "UnrepresentableValue: hook payload exceeds nesting or size limit",
        ),
        (c"middleware.Forward([0] * 32767).lossy", "ok False"),
        (
            c"middleware.Forward([0] * 32768)",
            "UnrepresentableValue: hook payload exceeds nesting or size limit",
        ),
    ])
}

#[test]
fn events_check_nested_field_types() -> PyResult<()> {
    check(&[
        (
            c"hooks.HumanWaitStarted(request_id='r', kind='k', prompt='p', questions=[{'id': 'i', 'question': 'q', 'choices': ['c'], 'multi_select': False}]).kind",
            "ok 'k'",
        ),
        (
            c"hooks.HumanWaitStarted(request_id='r', kind='k', prompt='p', questions=[{'id': 'i', 'question': 'q', 'choices': []}])",
            "TypeError: HumanWaitStarted: invalid questions",
        ),
        (
            c"hooks.HumanWaitStarted(request_id='r', kind='k', prompt='p', questions=[{'id': 'i', 'question': 'q', 'choices': [], 'multi_select': False, 'more': 1}])",
            "TypeError: HumanWaitStarted: invalid questions",
        ),
        (
            c"hooks.HumanWaitStarted(request_id='r', kind='k', prompt='p', questions=['q'])",
            "TypeError: HumanWaitStarted: invalid questions",
        ),
        (
            c"hooks.VerifyStop(coding=True, attempt=1, final_response='f', changed_paths=['a']).changed_paths",
            "ok ['a']",
        ),
        (
            c"hooks.VerifyStop(coding=True, attempt=1, final_response='f', changed_paths=['a', 1])",
            "TypeError: VerifyStop: invalid changed_paths",
        ),
        (
            c"middleware.ModelRequest(request={}, original_request={}, route_locality='private').route_locality",
            "ok 'private'",
        ),
        (
            c"middleware.ModelRequest(request={}, original_request={}, route_locality='near')",
            "TypeError: ModelRequest: invalid route_locality",
        ),
    ])
}

#[test]
fn default_functions_take_one_argument() -> PyResult<()> {
    check(&[
        (c"commands._never_interrupted(0)", "ok False"),
        (
            c"commands._print_line()",
            "TypeError: _print_line() takes exactly 1 argument (0 given)",
        ),
        (
            c"commands._never_interrupted(0, 0)",
            "TypeError: _never_interrupted() takes exactly 1 argument (2 given)",
        ),
    ])
}

/// `field(repr=False, compare=False)` must reach the class.
#[test]
fn hidden_fields_do_not_count_in_repr_or_equality() -> PyResult<()> {
    check(&[
        (
            c"services.PostedMessage(True, 'i', None, len) == services.PostedMessage(True, 'i', None, print)",
            "ok True",
        ),
        (
            c"repr(services.PostedMessage(True, 'i', None, len))",
            "ok \"PostedMessage(ok=True, message_id='i', error=None)\"",
        ),
    ])
}

/// `type(value) in (bool, int)` uses equality, which a metaclass can define.
#[test]
fn a_metaclass_decides_type_equality_as_in_python() -> PyResult<()> {
    check(&[
        (
            c"(lambda v: middleware.Forward(v).value is v)(type('M', (type,), {'__eq__': lambda c, o: True, '__hash__': type.__hash__})('V', (), {})())",
            "ok True",
        ),
        (
            c"middleware.Forward(type('M', (type,), {'__eq__': lambda c, o: False, '__hash__': type.__hash__})('V', (), {})())",
            "TypeError: not finite JSON data",
        ),
    ])
}

#[test]
fn button_and_route_checks() -> PyResult<()> {
    check(&[
        (c"platform.Button('abcd', len)", "ok Button(prefix='abcd'"),
        (
            c"platform.Button('abc', len)",
            "ValueError: A button prefix is 4-16",
        ),
        (
            c"platform.Button(5, len)",
            "TypeError: expected string or bytes-like object",
        ),
        (c"platform.HttpRoute('GET', '/x/{id}', len)", "ok "),
        (
            c"platform.HttpRoute('get', '/x', len)",
            "ValueError: Unsupported HTTP method: get",
        ),
        (
            c"platform.HttpRoute('GET', 'x', len)",
            "ValueError: A route path starts with /",
        ),
        (
            c"platform.HttpRoute('GET', '/a/..', len)",
            "ValueError: A route path starts with /",
        ),
        (
            c"platform.HttpRoute('GET', 5, len)",
            "TypeError: expected string or bytes-like object",
        ),
    ])
}

#[test]
fn platform_check() -> PyResult<()> {
    check(&[
        (
            c"platform.Platform(name='tg', label='T', available=len, create=len)",
            "ok Platform(name='tg'",
        ),
        (
            c"platform.Platform(name='TG', label='T', available=len, create=len)",
            "Value error, Expected a lowercase platform name",
        ),
        (
            c"platform.Platform(name='', label='T', available=len, create=len)",
            "Value error, Expected a lowercase platform name",
        ),
        (
            c"platform.Platform(name='tg', label='  ', available=len, create=len)",
            "Value error, Expected a lowercase platform name",
        ),
    ])
}

#[test]
fn events_check_their_fields() -> PyResult<()> {
    check(&[
        (
            c"snapshots.ToolProposed(tool_name='t', args={'a': (1,)}).args",
            "ok {'a': [1]}",
        ),
        (
            c"snapshots.ToolProposed(tool_name=1, args={})",
            "TypeError: ToolProposed: invalid tool_name",
        ),
        (
            c"snapshots.ToolProposed(tool_name='t', args={}, present=[1])",
            "TypeError: expected field names",
        ),
    ])
}

#[test]
fn a_hand_written_method_looks_like_the_python_function() -> PyResult<()> {
    check(&[
        (
            c"str(inspect.signature(projection.Event.__post_init__))",
            "ok '(self) -> None'",
        ),
        (
            c"projection.Event.__post_init__.__name__",
            "ok '__post_init__'",
        ),
        (
            c"projection.Event.__post_init__.__qualname__",
            "ok 'Event.__post_init__'",
        ),
        (
            c"projection.Event.__post_init__.__module__ == projection.__name__",
            "ok True",
        ),
        (
            c"projection.Event.__post_init__.__annotations__",
            "ok {'return': None}",
        ),
        (c"projection.Event.__post_init__.__doc__ is None", "ok True"),
        (
            c"commands.CliResult.__post_init__",
            "ok <function CliResult.__post_init__ at 0x",
        ),
        (
            c"commands.CliResult.__post_init__ is commands.CliResult.__post_init__",
            "ok True",
        ),
        (
            c"commands.CliResult.__post_init__(commands.CliResult()) is None",
            "ok True",
        ),
        (
            c"commands.CliResult().__post_init__.__self__.__class__ is commands.CliResult",
            "ok True",
        ),
        (
            c"commands.CliResult.__post_init__()",
            "TypeError: CliResult.__post_init__() missing 1 required positional argument: 'self'",
        ),
        (
            c"commands.CliResult.__post_init__(1, 2)",
            "TypeError: CliResult.__post_init__() takes 1 positional argument but 2 were given",
        ),
    ])
}

#[test]
fn default_functions_copy_and_pickle_by_name() -> PyResult<()> {
    check(&[
        (
            c"all(copy.copy(f) is f and copy.deepcopy(f) is f and pickle.loads(pickle.dumps(f)) is f for f in (commands._print_line, commands._never_interrupted, services._unavailable_state))",
            "ok True",
        ),
        (
            c"(lambda c: copy.deepcopy(c)._echo is c._echo)(commands.CliContext('p', None))",
            "ok True",
        ),
    ])
}

#[test]
fn the_unavailable_state_is_a_plain_class() -> PyResult<()> {
    check(&[
        (
            c"type(pickle.loads(pickle.dumps(services._unavailable_state()))).__name__",
            "ok '_UnavailableState'",
        ),
        (
            c"copy.deepcopy(services._unavailable_state()).get('k')",
            "RuntimeError: state service is unavailable",
        ),
        (
            c"services._unavailable_state().set('k', 1)",
            "RuntimeError: state service is unavailable",
        ),
        (
            c"services._unavailable_state().delete('k')",
            "RuntimeError: state service is unavailable",
        ),
    ])
}

#[test]
fn protocol_placeholders_have_their_members() -> PyResult<()> {
    check(&[
        (
            c"sorted(typing.get_protocol_members(services.StateService))",
            "ok ['delete', 'get', 'set']",
        ),
        (
            c"sorted(typing.get_protocol_members(services.SecretsService))",
            "ok ['get', 'location', 'set']",
        ),
        (
            c"services.StateService.get(None, 'k')",
            "RuntimeError: SDK part StateService.get is not offered by Mercury",
        ),
    ])
}

#[test]
fn a_method_without_a_port_refuses() -> PyResult<()> {
    check(&[(
        c"commands.CliContext('p', None).echo('x')",
        "RuntimeError: SDK part CliContext.echo is not offered by Mercury",
    )])
}
