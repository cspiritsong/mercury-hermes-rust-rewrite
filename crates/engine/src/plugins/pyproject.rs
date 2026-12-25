//! What a Python plugin declares in `pyproject.toml`: the packages it needs and the Python it runs on.
//!
//! A `[project]` table replaces the `plugin.yaml` lists, as in the upstream agent. Only a review
//! and an install read it. [`read_package`] does not: older versions recorded the `plugin.yaml` lists, and a
//! plugin installed then must stay admitted until its next update.
use super::{Package, Server, UPSTREAM_PACKAGE, python_host, read_package, yaml_field};
use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, de::IgnoredAny};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
};

const MAX_BYTES: u64 = 512 * 1024;

/// A name with one of these ends is a file in the working folder to pip, not a package on the index.
const ARCHIVES: [&str; 12] =
    [".whl", ".zip", ".tar", ".tgz", ".tbz", ".txz", ".tlz", ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.lz", ".tar.lzma"];

/// pip judges the markers with this same library, on this same Python.
const CHECK_PYTHON: &str = "
import platform, sys
from pip._vendor.packaging.specifiers import InvalidSpecifier, SpecifierSet
wanted, host = sys.argv[1], platform.python_version()
try:
    fits = SpecifierSet(wanted).contains(host, prereleases=True)
except InvalidSpecifier:
    sys.exit(f'The requires-python of this plugin is not valid: {wanted!r}')
if not fits:
    sys.exit(f'This plugin requires Python {wanted!r}, and Mercury runs plugins on Python {host}')
";

#[derive(Deserialize)]
struct Document {
    project: Option<Project>,
    #[serde(default)]
    tool: Tool,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Project {
    #[serde(default)]
    dependencies: Vec<String>,
    requires_python: Option<String>,
    #[serde(default)]
    dynamic: Vec<String>,
}

#[derive(Default, Deserialize)]
struct Tool {
    #[serde(default)]
    uv: Uv,
}

#[derive(Default, Deserialize)]
struct Uv {
    #[serde(default)]
    sources: BTreeMap<String, IgnoredAny>,
}

/// The package as a review or an install takes it, with the dependencies that need approval.
pub(super) fn read_candidate(root: &Path) -> Result<Package> {
    let mut package = read_package(root)?;
    if let Some(project) = project(root, &package)? {
        package.python_dependencies = project.dependencies;
    }
    Ok(package)
}

/// Whether an installed checkout declares the `recorded` requirements, in either file.
pub(super) fn declares(root: &Path, package: &Package, recorded: &[String]) -> bool {
    package.python_dependencies == recorded
        || matches!(project(root, package), Ok(Some(project)) if project.dependencies == recorded)
}

/// Refuse a plugin whose `requires-python` excludes the embedded Python. This starts the host, so
/// call it without the profile lock. A build with no host runs plugins on the installed agent's Python.
pub(super) fn check_python(root: &Path) -> Result<()> {
    let wanted = project(root, &read_package(root)?)?.and_then(|project| project.requires_python);
    let (Some(wanted), Some(host)) = (wanted, python_host()) else { return Ok(()) };
    ensure!(!wanted.contains(char::is_control), "The requires-python in the plugin's pyproject.toml has a control character: {wanted:?}");
    let output = Command::new(host).args(["-c", CHECK_PYTHON, &wanted]).output()
        .context("Could not start mercury-python-host")?;
    let reason = String::from_utf8_lossy(&output.stderr);
    ensure!(output.status.success(), "{}. Nothing was installed", reason.trim());
    Ok(())
}

/// The `[project]` table of a Python plugin. Its dependencies are only those that pip gets from the index.
fn project(root: &Path, package: &Package) -> Result<Option<Project>> {
    let path = root.join("pyproject.toml");
    let Ok(meta) = fs::symlink_metadata(&path) else { return Ok(None) };
    // Installing a checkout leaves its links out.
    if !meta.is_file() || !matches!(package.servers.get("python"), Some(Server::Python)) || brings_its_own_python(root) {
        return Ok(None);
    }
    ensure!(meta.len() <= MAX_BYTES, "The plugin's pyproject.toml is too large");
    let text = fs::read_to_string(&path).context("Could not read the plugin's pyproject.toml")?;
    let document: Document = toml::from_str(&text)
        .map_err(|error| anyhow!("The plugin's pyproject.toml is not valid: {}", error.message()))?;
    let Some(mut project) = document.project else { return Ok(None) };
    ensure!(
        !project.dynamic.iter().any(|field| field == "dependencies"),
        "The plugin's pyproject.toml has dynamic dependencies. Mercury does not run a build to find them"
    );
    // The author takes these from somewhere else. Their names on the index can belong to other projects.
    let elsewhere: BTreeSet<String> = document.tool.uv.sources.keys().map(|name| normalized(name)).collect();
    let mut dependencies = vec![];
    for text in project.dependencies {
        ensure!(!text.contains(char::is_control), "The plugin's pyproject.toml has a dependency with a control character: {text:?}");
        let (name, from_url) = requirement(&text)
            .with_context(|| format!("The plugin's pyproject.toml has a dependency that is not a package requirement: {text:?}"))?;
        if !from_url && name != UPSTREAM_PACKAGE && !elsewhere.contains(&name) {
            dependencies.push(text);
        }
    }
    project.dependencies = dependencies;
    Ok(Some(project))
}

/// With `python_runtime: external`, `pyproject.toml` describes a program that the plugin starts itself.
fn brings_its_own_python(root: &Path) -> bool {
    ["plugin.yaml", "plugin.yml"].iter().find_map(|name| fs::read_to_string(root.join(name)).ok())
        .is_some_and(|yaml| yaml_field(&yaml, "python_runtime").eq_ignore_ascii_case("external"))
}

/// The normalized package name of a requirement, and whether it names a URL. `None` for anything
/// that does not start like one (`name`, `[extras]`, then a version, a URL, a marker or the end),
/// so a pip option or a path never passes. pip checks the rest.
fn requirement(text: &str) -> Option<(String, bool)> {
    let text = text.trim();
    let end = text.find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.')).unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) || !name.ends_with(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    if ARCHIVES.iter().any(|end| name.to_ascii_lowercase().ends_with(end)) {
        return None;
    }
    let rest = rest.trim_start();
    let rest = match rest.strip_prefix('[') {
        Some(extras) => extras.split_once(']')?.1.trim_start(),
        None => rest,
    };
    (rest.is_empty() || rest.starts_with(['<', '>', '=', '!', '~', '(', ';', '@']))
        .then(|| (normalized(name), rest.starts_with('@')))
}

/// `Some_Lib` and `some.lib` are the package `some-lib`.
fn normalized(name: &str) -> String {
    name.split(['-', '_', '.']).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-").to_ascii_lowercase()
}
