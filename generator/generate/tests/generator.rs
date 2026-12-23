//! The generator against the committed snapshot: the committed output is reproduced, and each form
//! that needs a decision stops the run.
//!
//! `SDK_GEN_SNAPSHOT` is the snapshot file (default: `declarations/` beside the crate). `SDK_GEN_OUT`
//! is the folder with the committed `generated.rs`, in a Mercury checkout: `crates/python-host/src/sdk`.

use serde_json::{Value, json};
use std::error::Error;
use std::path::PathBuf;
use std::process::{Command, Output};

type Outcome = Result<(), Box<dyn Error>>;

fn snapshot_file() -> PathBuf {
    std::env::var_os("SDK_GEN_SNAPSHOT").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../declarations/hermes_sdk.json"),
        PathBuf::from,
    )
}

fn run(snapshot: &PathBuf, out: &PathBuf, check: bool) -> Result<Output, Box<dyn Error>> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sdk-generate"));
    command
        .arg("--snapshot")
        .arg(snapshot)
        .arg("--out")
        .arg(out);
    if check {
        command.arg("--check");
    }
    Ok(command.output()?)
}

fn committed_snapshot() -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_str(&std::fs::read_to_string(
        snapshot_file(),
    )?)?)
}

/// The class `name` of module `module` (a file stem) in a snapshot.
fn class<'a>(snapshot: &'a mut Value, module: &str, name: &str) -> Result<&'a mut Value, String> {
    snapshot["modules"][module]["items"]
        .as_array_mut()
        .and_then(|items| items.iter_mut().find(|item| item["name"] == name))
        .ok_or_else(|| format!("no class {module}.{name} in the snapshot"))
}

fn add_method(class: &mut Value, name: &str, role: &str) -> Result<(), String> {
    class["methods"]
        .as_array_mut()
        .ok_or("a class without methods")?
        .push(json!({ "name": name, "role": role }));
    Ok(())
}

/// Generate from a changed snapshot into a fresh folder. Gives the exit code and the error text.
fn generate(label: &str, snapshot: &Value) -> Result<(Option<i32>, String), Box<dyn Error>> {
    let folder = std::env::temp_dir().join(format!("sdk-gen-{label}-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let file = folder.join("snapshot.json");
    std::fs::write(&file, serde_json::to_string(snapshot)?)?;
    let output = run(&file, &folder, false)?;
    std::fs::remove_dir_all(&folder)?;
    Ok((output.status.code(), String::from_utf8(output.stderr)?))
}

fn refuses(label: &str, snapshot: &Value, expected: &str) -> Outcome {
    let (code, error) = generate(label, snapshot)?;
    assert!(
        code == Some(2) && error.contains(expected),
        "{label}: exit {code:?}, {error:?}"
    );
    Ok(())
}

#[test]
fn the_committed_output_is_reproduced() -> Outcome {
    let out = std::env::var_os("SDK_GEN_OUT").ok_or("SDK_GEN_OUT is not set")?;
    let output = run(&snapshot_file(), &PathBuf::from(out), true)?;
    let text = String::from_utf8(output.stdout)?;
    assert!(
        output.status.success() && text.starts_with("PASS"),
        "{text}{}",
        String::from_utf8(output.stderr)?
    );
    Ok(())
}

#[test]
fn a_new_check_code_needs_a_port() -> Outcome {
    let mut snapshot = committed_snapshot()?;
    add_method(
        class(&mut snapshot, "jobs", "Job")?,
        "__post_init__",
        "method",
    )?;
    refuses("new-check", &snapshot, "has no hand-written port")
}

#[test]
fn a_port_without_its_method_is_stale() -> Outcome {
    let mut snapshot = committed_snapshot()?;
    class(&mut snapshot, "middleware", "Forward")?["methods"] = json!([]);
    refuses(
        "stale-port",
        &snapshot,
        "hand-written port without a Nous method",
    )
}

#[test]
fn an_unknown_method_role_is_refused() -> Outcome {
    let mut snapshot = committed_snapshot()?;
    add_method(
        class(&mut snapshot, "jobs", "Job")?,
        "later",
        "cached_property",
    )?;
    refuses("role", &snapshot, "unsupported method role cached_property")
}

#[test]
fn the_product_name_outside_a_docstring_is_refused() -> Outcome {
    let mut snapshot = committed_snapshot()?;
    class(&mut snapshot, "jobs", "Job")?["fields"][0]["annotation"] = json!({ "str": "Hermes" });
    refuses("name", &snapshot, "the upstream product name is left")
}

#[test]
fn a_protocol_member_of_another_kind_is_refused() -> Outcome {
    for (label, name, role) in [
        ("property", "ready", "property"),
        ("dunder", "__len__", "method"),
    ] {
        let mut snapshot = committed_snapshot()?;
        add_method(
            class(&mut snapshot, "services", "StateService")?,
            name,
            role,
        )?;
        refuses(label, &snapshot, "unsupported protocol member")?;
    }
    for part in ["fields", "assigns", "classes"] {
        let mut snapshot = committed_snapshot()?;
        class(&mut snapshot, "services", "StateService")?[part] = json!([{ "name": "extra" }]);
        refuses(part, &snapshot, "protocol with an attribute")?;
    }
    Ok(())
}

#[test]
fn a_call_member_of_a_protocol_is_kept() -> Outcome {
    let mut snapshot = committed_snapshot()?;
    add_method(
        class(&mut snapshot, "services", "StateService")?,
        "__call__",
        "method",
    )?;
    let (code, error) = generate("call", &snapshot)?;
    assert_eq!(code, Some(0), "{error}");
    Ok(())
}
