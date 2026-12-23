//! Turn the committed snapshot of the Nous declarations into static Rust tables.
//!
//!   sdk-generate --snapshot <json> --out <dir> [--report <json>] [--check]
//!
//! The output is `<dir>/generated.rs` and `<dir>/generated/*.rs`, formatted with `rustfmt`. The same
//! snapshot gives the same bytes. `--check` writes nothing in `<dir>`: it compares.
//! Descriptions say Mercury where the upstream prose says Hermes. Names that a plugin or the wire
//! depends on stay as they are.

mod emit;
mod literal;
mod model;
mod order;

use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// Mercury's `scripts/check-rust-size.sh` limit.
const LINE_LIMIT: usize = 2_000;

struct Arguments {
    snapshot: PathBuf,
    out: PathBuf,
    report: Option<PathBuf>,
    check: bool,
}

fn arguments() -> Result<Arguments, String> {
    let (mut snapshot, mut out, mut report) = (None, None, None);
    let mut check = false;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        if flag == "--check" {
            check = true;
            continue;
        }
        let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--snapshot" => snapshot = Some(PathBuf::from(value)),
            "--out" => out = Some(PathBuf::from(value)),
            "--report" => report = Some(PathBuf::from(value)),
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    match (snapshot, out) {
        (Some(snapshot), Some(out)) => Ok(Arguments {
            snapshot,
            out,
            report,
            check,
        }),
        _ => Err("usage: sdk-generate --snapshot FILE --out DIR [--report FILE] [--check]".into()),
    }
}

fn io(path: &Path, error: &std::io::Error) -> String {
    format!("{}: {error}", path.display())
}

/// Write the files into `directory` and format them.
fn write_files(directory: &Path, files: &BTreeMap<String, String>) -> Result<(), String> {
    let modules = directory.join("generated");
    if modules.exists() {
        std::fs::remove_dir_all(&modules).map_err(|error| io(&modules, &error))?;
    }
    std::fs::create_dir_all(&modules).map_err(|error| io(&modules, &error))?;
    for (name, text) in files {
        let path = directory.join(name);
        std::fs::write(&path, text).map_err(|error| io(&path, &error))?;
    }
    let status = Command::new("rustfmt")
        .args(["--edition", "2024"])
        .arg(directory.join("generated.rs"))
        .status()
        .map_err(|error| format!("cannot run rustfmt: {error}"))?;
    if !status.success() {
        return Err(format!("rustfmt failed: {status}"));
    }
    for (name, text) in read_files(directory)? {
        let lines = text.lines().count();
        if lines > LINE_LIMIT {
            return Err(format!(
                "{name}: {lines} lines, over the {LINE_LIMIT}-line limit"
            ));
        }
    }
    Ok(())
}

/// Read back the formatted files, keyed by their relative path.
fn read_files(directory: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut found = BTreeMap::new();
    let root = directory.join("generated.rs");
    let text = std::fs::read_to_string(&root).map_err(|error| io(&root, &error))?;
    found.insert("generated.rs".to_owned(), text);
    let modules = directory.join("generated");
    for entry in std::fs::read_dir(&modules).map_err(|error| io(&modules, &error))? {
        let path = entry.map_err(|error| io(&modules, &error))?.path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("not a UTF-8 file name: {}", path.display()))?;
        let text = std::fs::read_to_string(&path).map_err(|error| io(&path, &error))?;
        found.insert(format!("generated/{name}"), text);
    }
    Ok(found)
}

fn check(out: &Path, files: &BTreeMap<String, String>) -> Result<ExitCode, String> {
    let scratch = std::env::temp_dir().join(format!("sdk-generate-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).map_err(|error| io(&scratch, &error))?;
    let fresh = write_files(&scratch, files).and_then(|()| read_files(&scratch));
    std::fs::remove_dir_all(&scratch).map_err(|error| io(&scratch, &error))?;
    let (fresh, committed) = (fresh?, read_files(out)?);
    let mut output = std::io::stdout().lock();
    let mut names: Vec<&String> = fresh.keys().chain(committed.keys()).collect();
    names.sort();
    names.dedup();
    let changed: Vec<&&String> = names
        .iter()
        .filter(|name| fresh.get(**name) != committed.get(**name))
        .collect();
    if changed.is_empty() {
        writeln!(
            output,
            "PASS: {} generated files are byte-identical",
            fresh.len()
        )
        .map_err(|error| error.to_string())?;
        return Ok(ExitCode::SUCCESS);
    }
    writeln!(output, "FAIL: generated output differs: {changed:?}")
        .map_err(|error| error.to_string())?;
    Ok(ExitCode::FAILURE)
}

fn run() -> Result<ExitCode, String> {
    let arguments = arguments()?;
    let text = std::fs::read_to_string(&arguments.snapshot)
        .map_err(|error| io(&arguments.snapshot, &error))?;
    let mut snapshot: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    literal::rename_docstrings(&mut snapshot);
    let model = model::Model::load(&snapshot)?;
    let order = order::order(&model)?;
    let output = emit::emit(&model, &order)?;
    if let Some(path) = &arguments.report {
        let report =
            serde_json::to_string_pretty(&output.report).map_err(|error| error.to_string())?;
        std::fs::write(path, report + "\n").map_err(|error| io(path, &error))?;
    }
    if arguments.check {
        return check(&arguments.out, &output.files);
    }
    write_files(&arguments.out, &output.files)?;
    writeln!(
        std::io::stdout().lock(),
        "generated {} files in {}",
        output.files.len(),
        arguments.out.display()
    )
    .map_err(|error| error.to_string())?;
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            if writeln!(std::io::stderr(), "sdk-generate: {message}").is_err() {
                return ExitCode::from(3);
            }
            ExitCode::from(2)
        }
    }
}
