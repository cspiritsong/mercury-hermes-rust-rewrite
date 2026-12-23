//! Dependency order: a definition comes after every SDK name that it evaluates.

use crate::model::{Category, HELPERS, Key, Model, array, reference};
use serde_json::Value;
use std::collections::BTreeSet;

/// Every SDK name that an expression evaluates. Quoted forward references are strings, not names.
fn references(value: &Value, found: &mut Vec<Key>) {
    if let Some((module, name)) = reference(value) {
        if module == "hermes_sdk" || module.starts_with("hermes_sdk.") {
            found.push((module.to_owned(), name.to_owned()));
        }
        return;
    }
    match value {
        Value::Array(items) => items.iter().for_each(|item| references(item, found)),
        Value::Object(table) => table.values().for_each(|item| references(item, found)),
        _ => {}
    }
}

fn dependencies(definition: &Value) -> Vec<Key> {
    let mut found = Vec::new();
    if definition["kind"] == "class" {
        references(&definition["bases"], &mut found);
        for field in array(&definition["fields"]) {
            references(&field["annotation"], &mut found);
            references(&field["default"], &mut found);
        }
    } else {
        references(&definition["value"], &mut found);
    }
    found
}

struct Walk<'a, 'm> {
    model: &'m Model<'a>,
    done: BTreeSet<Key>,
    open: BTreeSet<Key>,
    order: Vec<Key>,
}

impl Walk<'_, '_> {
    fn need(&mut self, key: &Key, from: &str) -> Result<(), String> {
        if self.done.contains(key) || HELPERS.contains(&(key.0.as_str(), key.1.as_str())) {
            return Ok(());
        }
        let label = format!("{}.{}", key.0, key.1);
        let definition =
            *self.model.definitions.get(key).ok_or_else(|| {
                format!("{from} needs {label}, which has no generated definition")
            })?;
        if definition["kind"] == "function" {
            return Err(format!(
                "{from} needs the function {label}; add a hand-written helper for it"
            ));
        }
        if definition["kind"] == "class" && self.model.category(definition) == Category::Other {
            return Err(format!(
                "{from} needs {label}, a class that is not a record"
            ));
        }
        if !self.open.insert(key.clone()) {
            return Err(format!("dependency cycle at {label}"));
        }
        for dependency in dependencies(definition) {
            self.need(&dependency, &label)?;
        }
        self.open.remove(key);
        self.done.insert(key.clone());
        self.order.push(key.clone());
        Ok(())
    }
}

/// All records and typed dictionaries, and everything that they need, in creation order.
pub fn order(model: &Model<'_>) -> Result<Vec<Key>, String> {
    let mut walk = Walk {
        model,
        done: BTreeSet::new(),
        open: BTreeSet::new(),
        order: Vec::new(),
    };
    for module in model.modules.iter().filter(|module| !module.names_only) {
        for item in module.items {
            let wanted = item["kind"] == "class"
                && matches!(
                    model.category(item),
                    Category::Record | Category::Subclass | Category::TypedDict
                );
            if let Some(name) = item["name"].as_str()
                && wanted
            {
                walk.need(
                    &(module.name.to_owned(), name.to_owned()),
                    "the record list",
                )?;
            }
        }
    }
    Ok(walk.order)
}
