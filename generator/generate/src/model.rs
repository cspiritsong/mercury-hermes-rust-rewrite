//! The snapshot as an index of definitions, and what each definition is.

use serde_json::Value;
use std::collections::BTreeMap;

/// The SDK package that the snapshot holds.
pub const PACKAGE: &str = "hermes_sdk";

/// (full module name, name).
pub type Key = (String, String);

/// Hand-written in `host/sdk/helpers.rs`: a field default needs them.
pub const HELPERS: [(&str, &str); 3] = [
    ("hermes_sdk.commands", "_never_interrupted"),
    ("hermes_sdk.commands", "_print_line"),
    ("hermes_sdk.services", "_unavailable_state"),
];

/// Hand-written method bodies: (module, class, method) and the name of the code in `spec::Port`.
/// A `__post_init__` that is not here stops the generator: a new check code needs a port.
pub const PORTS: [(&str, &str, &str, &str); 12] = [
    (
        "hermes_sdk.projection",
        "Event",
        "__post_init__",
        "EventPostInit",
    ),
    (
        "hermes_sdk.commands",
        "CliArgument",
        "__post_init__",
        "CliArgumentPostInit",
    ),
    (
        "hermes_sdk.commands",
        "CliArgument",
        "_validate_values",
        "CliArgumentValidateValues",
    ),
    (
        "hermes_sdk.commands",
        "CliResult",
        "__post_init__",
        "CliResultPostInit",
    ),
    (
        "hermes_sdk.middleware",
        "Forward",
        "__post_init__",
        "ForwardPostInit",
    ),
    (
        "hermes_sdk.platform",
        "Button",
        "__post_init__",
        "ButtonPostInit",
    ),
    (
        "hermes_sdk.platform",
        "HttpRoute",
        "__post_init__",
        "HttpRoutePostInit",
    ),
    (
        "hermes_sdk.platform",
        "Platform",
        "__post_init__",
        "PlatformPostInit",
    ),
    (
        "hermes_sdk.invocation",
        "_Invocation",
        "services",
        "InvocationServices",
    ),
    (
        "hermes_sdk.invocation",
        "_Invocation",
        "session",
        "InvocationSession",
    ),
    (
        "hermes_sdk.invocation",
        "ToolCall",
        "interrupted",
        "ToolCallInterrupted",
    ),
    (
        "hermes_sdk.services",
        "Services",
        "data_dir",
        "ServicesDataDir",
    ),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    Record,
    Subclass,
    TypedDict,
    Enum,
    Protocol,
    Other,
}

pub struct Module<'a> {
    pub name: &'a str,
    pub names_only: bool,
    pub imports: &'a [Value],
    pub items: &'a [Value],
}

pub struct Model<'a> {
    pub modules: Vec<Module<'a>>,
    pub definitions: BTreeMap<Key, &'a Value>,
}

pub fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[][..], Vec::as_slice)
}

pub fn string(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .ok_or_else(|| format!("expected a string in the snapshot, found {value}"))
}

/// The `(module, name)` of a `ref` expression.
pub fn reference(value: &Value) -> Option<(&str, &str)> {
    let pair = value["ref"].as_array()?;
    Some((pair.first()?.as_str()?, pair.get(1)?.as_str()?))
}

/// The class that a base expression names: `Hook[A, B]` names `Hook`.
pub fn base_head(value: &Value) -> Option<(&str, &str)> {
    match value["sub"].as_array() {
        Some(parts) => reference(parts.first()?),
        None => reference(value),
    }
}

pub fn is_dataclass_decorator(decorator: &Value) -> bool {
    matches!(
        reference(&decorator["func"]),
        Some(("dataclasses" | "pydantic.dataclasses", "dataclass"))
    )
}

impl<'a> Model<'a> {
    pub fn load(snapshot: &'a Value) -> Result<Self, String> {
        let table = snapshot["modules"]
            .as_object()
            .ok_or("the snapshot has no modules")?;
        let mut modules = Vec::new();
        let mut definitions = BTreeMap::new();
        for module in table.values() {
            let name = string(&module["name"])?;
            let entry = Module {
                name,
                names_only: module["names_only"].as_bool().unwrap_or(false),
                imports: array(&module["imports"]),
                items: array(&module["items"]),
            };
            if !entry.names_only {
                for item in entry.items {
                    if let Some(local) = item["name"].as_str() {
                        definitions.insert((name.to_owned(), local.to_owned()), item);
                    }
                }
            }
            modules.push(entry);
        }
        modules.sort_by_key(|module| module.name);
        Ok(Self {
            modules,
            definitions,
        })
    }

    pub fn category(&self, class: &Value) -> Category {
        self.category_at(class, 0)
    }

    fn category_at(&self, class: &Value, depth: usize) -> Category {
        if array(&class["decorators"])
            .iter()
            .any(is_dataclass_decorator)
        {
            return Category::Record;
        }
        for base in array(&class["bases"]) {
            let Some((module, name)) = base_head(base) else {
                continue;
            };
            match (module, name) {
                ("typing", "TypedDict") => return Category::TypedDict,
                ("typing", "Protocol") => return Category::Protocol,
                ("enum", "StrEnum") => return Category::Enum,
                _ => {}
            }
            let parent = self.definitions.get(&(module.to_owned(), name.to_owned()));
            if let Some(parent) = parent
                && parent["kind"] == "class"
                && depth < 16
            {
                match self.category_at(parent, depth.saturating_add(1)) {
                    Category::Record | Category::Subclass => return Category::Subclass,
                    Category::Protocol => return Category::Protocol,
                    _ => {}
                }
            }
        }
        Category::Other
    }
}
