//! Snapshot the declarations of the pinned Nous SDK into JSON.
//!
//! The Nous files are read as text and parsed with CPython's `ast` module. No Nous code is imported
//! or run. A construct that the reader does not know is an error.
//!
//!   sdk-snapshot --source <hermes_sdk dir> --pin <commit> --out <file>
//!   sdk-snapshot --source <hermes_sdk dir> --pin <commit> --check <file>

mod expr;
mod scan;

use pyo3::prelude::*;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

struct Arguments {
    source: PathBuf,
    pin: String,
    target: PathBuf,
    check: bool,
}

fn arguments() -> Result<Arguments, String> {
    let mut source = None;
    let mut pin = None;
    let mut target = None;
    let mut check = false;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--source" => source = Some(PathBuf::from(value)),
            "--pin" => pin = Some(value),
            "--out" => target = Some(PathBuf::from(value)),
            "--check" => {
                target = Some(PathBuf::from(value));
                check = true;
            }
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    match (source, pin, target) {
        (Some(source), Some(pin), Some(target)) => Ok(Arguments {
            source,
            pin,
            target,
            check,
        }),
        _ => Err("usage: sdk-snapshot --source DIR --pin ID (--out FILE | --check FILE)".into()),
    }
}

/// Only top-level modules are read. A sub-package would be skipped without a word, so refuse it.
fn refuse_subpackage(path: &Path) -> Result<(), String> {
    if path.file_name().is_some_and(|name| name == "__pycache__") {
        return Ok(());
    }
    for entry in std::fs::read_dir(path).map_err(|error| error.to_string())? {
        let inner = entry.map_err(|error| error.to_string())?.path();
        if inner.is_dir() {
            refuse_subpackage(&inner)?;
        } else if inner.extension().is_some_and(|extension| extension == "py") {
            return Err(format!(
                "sub-package source {} is not read by this tool",
                inner.display()
            ));
        }
    }
    Ok(())
}

fn sources(directory: &Path) -> Result<Vec<(String, String)>, String> {
    let mut found = Vec::new();
    let entries = std::fs::read_dir(directory).map_err(|error| error.to_string())?;
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.is_dir() {
            refuse_subpackage(&path)?;
            continue;
        }
        if path.extension().is_none_or(|extension| extension != "py") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| format!("not a UTF-8 file name: {}", path.display()))?;
        let text = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
        found.push((name.to_owned(), text));
    }
    found.sort();
    if found.is_empty() {
        return Err(format!("no source files in {}", directory.display()));
    }
    Ok(found)
}

fn render(arguments: &Arguments) -> Result<String, String> {
    let files = sources(&arguments.source)?;
    Python::initialize();
    let modules = Python::attach(|py| scan::modules(py, &files))?;
    let document = json!({ "pin": arguments.pin, "modules": modules });
    let text = serde_json::to_string_pretty(&document).map_err(|error| error.to_string())?;
    Ok(text + "\n")
}

/// Names of the modules and definitions that differ, for a useful failure message.
fn differences(committed: &Value, fresh: &Value) -> Vec<String> {
    let mut found = Vec::new();
    let empty = serde_json::Map::new();
    let old = committed["modules"].as_object().unwrap_or(&empty);
    let new = fresh["modules"].as_object().unwrap_or(&empty);
    let mut names: Vec<&String> = old.keys().chain(new.keys()).collect();
    names.sort();
    names.dedup();
    for name in names {
        let (before, after) = (&committed["modules"][name], &fresh["modules"][name]);
        if before == after {
            continue;
        }
        if before["items"] == after["items"] {
            found.push(format!(
                "{name}: source bytes differ (method body or comment); declarations are equal"
            ));
            continue;
        }
        let items = |module: &Value| module["items"].as_array().cloned().unwrap_or_default();
        let (before, after) = (items(before), items(after));
        for item in after.iter().filter(|item| !before.contains(item)) {
            found.push(format!(
                "{name}: new or changed declaration {}",
                item["name"]
            ));
        }
        for item in &before {
            if !after.iter().any(|other| other["name"] == item["name"]) {
                found.push(format!("{name}: removed declaration {}", item["name"]));
            }
        }
    }
    found
}

fn run() -> Result<ExitCode, String> {
    let arguments = arguments()?;
    let fresh = render(&arguments)?;
    let mut output = std::io::stdout().lock();
    if !arguments.check {
        std::fs::write(&arguments.target, &fresh).map_err(|error| error.to_string())?;
        writeln!(output, "snapshot written: {}", arguments.target.display())
            .map_err(|error| error.to_string())?;
        return Ok(ExitCode::SUCCESS);
    }
    let committed =
        std::fs::read_to_string(&arguments.target).map_err(|error| error.to_string())?;
    if committed == fresh {
        writeln!(output, "PASS: the source matches the committed snapshot")
            .map_err(|error| error.to_string())?;
        return Ok(ExitCode::SUCCESS);
    }
    let parse = |text: &str| serde_json::from_str::<Value>(text).map_err(|error| error.to_string());
    writeln!(
        output,
        "FAIL: the source differs from the committed snapshot"
    )
    .map_err(|error| error.to_string())?;
    for line in differences(&parse(&committed)?, &parse(&fresh)?) {
        writeln!(output, "  {line}").map_err(|error| error.to_string())?;
    }
    Ok(ExitCode::FAILURE)
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            if writeln!(std::io::stderr(), "sdk-snapshot: {message}").is_err() {
                return ExitCode::from(3);
            }
            ExitCode::from(2)
        }
    }
}
