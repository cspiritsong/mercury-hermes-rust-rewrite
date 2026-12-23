//! Snapshot expressions as Rust literals of the spec types.

use crate::model::{PACKAGE, array, reference, string};
use serde_json::Value;

pub fn quoted(text: &str) -> String {
    format!("{text:?}")
}

/// A module name of the tables: the SDK package is named once, in the builder, so the tables name
/// its modules relative to it (`.` and `.services`).
pub fn module_name(module: &str) -> String {
    match module.strip_prefix(PACKAGE) {
        Some("") => quoted("."),
        Some(inner) if inner.starts_with('.') => quoted(inner),
        _ => quoted(module),
    }
}

/// Docstrings name the product. Mercury's naming rule asks for its own name (`Use Mercury or
/// register the exact compatibility literal`). The order matters: the longer forms come first.
/// Names in `COMPATIBILITY` stay as upstream has them.
const PRODUCT_NAME: [(&str, &str); 4] = [
    // A command that a person types. Mercury has it as a chat command.
    ("`hermes cron`", "`/cron`"),
    ("Hermes's", "Mercury's"),
    ("Hermes'", "Mercury's"),
    ("Hermes", "Mercury"),
];

/// Names in descriptions that a plugin or the wire depends on: a header, and a header value.
const COMPATIBILITY: [&str; 2] = ["x-hermes-request-id", "(`hermes`)"];

/// A line in lower case, without the compatibility names.
pub fn without_compatibility_names(line: &str) -> String {
    COMPATIBILITY
        .iter()
        .fold(line.to_ascii_lowercase(), |rest, name| {
            rest.replace(name, "")
        })
}

fn product_name(text: &str) -> String {
    PRODUCT_NAME
        .iter()
        .fold(text.to_owned(), |done, (before, after)| {
            done.replace(before, after)
        })
}

/// Apply the table to every docstring of a snapshot.
pub fn rename_docstrings(value: &mut Value) {
    match value {
        Value::Object(entries) => {
            for (key, entry) in entries {
                match entry {
                    Value::String(text) if key == "doc" => *text = product_name(text),
                    _ => rename_docstrings(entry),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(rename_docstrings),
        _ => {}
    }
}

pub fn optional(value: Option<String>) -> String {
    value.map_or_else(|| "None".to_owned(), |inner| format!("Some({inner})"))
}

pub fn slice(items: &[String]) -> String {
    format!("&[{}]", items.join(", "))
}

pub fn expressions(values: &[Value]) -> Result<String, String> {
    let items: Result<Vec<String>, String> = values.iter().map(expression).collect();
    Ok(slice(&items?))
}

fn pair<'a>(value: &'a Value, key: &str) -> Result<(&'a Value, &'a Value), String> {
    match array(&value[key]) {
        [left, right] => Ok((left, right)),
        _ => Err(format!("expected two parts in {value}")),
    }
}

fn empty_call(value: &Value, name: &str) -> bool {
    reference(&value["call"]) == Some(("builtins", name))
        && array(&value["args"]).is_empty()
        && value["kwargs"]
            .as_object()
            .is_some_and(serde_json::Map::is_empty)
}

/// One expression. A form without a Rust meaning is an error.
pub fn expression(value: &Value) -> Result<String, String> {
    if let Some((module, name)) = reference(value) {
        return Ok(format!(
            "Expr::Ref({}, {})",
            module_name(module),
            quoted(name)
        ));
    }
    if value["none"] == true {
        return Ok("Expr::None".to_owned());
    }
    if value["ellipsis"] == true {
        return Ok("Expr::Ellipsis".to_owned());
    }
    if let Some(text) = value["str"].as_str() {
        return Ok(format!("Expr::Str({})", quoted(text)));
    }
    if let Some(flag) = value["bool"].as_bool() {
        return Ok(format!("Expr::Bool({flag})"));
    }
    if let Some(number) = value["int"].as_i64() {
        return Ok(format!("Expr::Int({number})"));
    }
    if value.get("sub").is_some() {
        let (left, right) = pair(value, "sub")?;
        return Ok(format!(
            "Expr::Sub(&{}, &{})",
            expression(left)?,
            expression(right)?
        ));
    }
    if value.get("or").is_some() {
        let (left, right) = pair(value, "or")?;
        return Ok(format!(
            "Expr::Or(&{}, &{})",
            expression(left)?,
            expression(right)?
        ));
    }
    if value.get("list").is_some() {
        return Ok(format!(
            "Expr::List({})",
            expressions(array(&value["list"]))?
        ));
    }
    if value.get("tuple").is_some() {
        return Ok(format!(
            "Expr::Tuple({})",
            expressions(array(&value["tuple"]))?
        ));
    }
    if empty_call(value, "frozenset") {
        return Ok("Expr::EmptyFrozenset".to_owned());
    }
    Err(format!("no Rust form for the expression {value}"))
}

/// `{"a": x}` as a slice of `(name, expression)`.
pub fn named(table: &Value) -> Result<String, String> {
    let table = table
        .as_object()
        .ok_or_else(|| format!("expected named values, found {table}"))?;
    let mut items = Vec::new();
    for (name, value) in table {
        items.push(format!("({}, {})", quoted(name), expression(value)?));
    }
    Ok(slice(&items))
}

/// A literal `{"a": x}` dictionary expression with string keys.
pub fn dictionary(value: &Value) -> Result<String, String> {
    let mut items = Vec::new();
    for entry in array(&value["dict"]) {
        let [key, item] = array(entry) else {
            return Err(format!("unexpected dictionary entry {entry}"));
        };
        items.push(format!(
            "({}, {})",
            quoted(string(&key["str"])?),
            expression(item)?
        ));
    }
    Ok(slice(&items))
}

/// `UPPER_SNAKE` for a static name. A leading underscore becomes `P_`.
pub fn static_name(name: &str) -> String {
    let mut result = String::new();
    let mut previous_lower = false;
    if name.starts_with('_') {
        result.push_str("P_");
    }
    for character in name.trim_start_matches('_').chars() {
        if character.is_ascii_uppercase() && previous_lower {
            result.push('_');
        }
        previous_lower = character.is_ascii_lowercase() || character.is_ascii_digit();
        result.push(character.to_ascii_uppercase());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{module_name, product_name, without_compatibility_names};

    #[test]
    fn package_modules_are_relative_and_others_are_not() {
        assert_eq!(module_name("hermes_sdk"), "\".\"");
        assert_eq!(module_name("hermes_sdk.services"), "\".services\"");
        assert_eq!(module_name("builtins"), "\"builtins\"");
        assert_eq!(module_name("hermes_sdk_other"), "\"hermes_sdk_other\"");
    }

    #[test]
    fn only_the_registered_names_may_stay() {
        let kept = without_compatibility_names("`x-hermes-request-id` and (`hermes`)");
        assert!(!kept.contains("hermes"), "{kept}");
        for text in ["Hermes", "x-hermes-other", "`hermes`", "hermes_home"] {
            assert!(
                without_compatibility_names(text).contains("hermes"),
                "{text}"
            );
        }
    }

    #[test]
    fn longer_product_forms_are_replaced_first() {
        assert_eq!(
            product_name("Hermes' own, Hermes's and Hermes."),
            "Mercury's own, Mercury's and Mercury."
        );
        assert_eq!(
            product_name("`x-hermes-request-id` (`hermes`) `hermes cron`"),
            "`x-hermes-request-id` (`hermes`) `/cron`"
        );
    }
}
