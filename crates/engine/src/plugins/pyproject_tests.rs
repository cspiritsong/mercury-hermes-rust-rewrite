//! What a Python plugin declares in its pyproject.toml. The tests write each file and contact no package index:
//! the one test that runs pip gives it wheels that it builds.
use super::*;

const YAML: &str = "name: tiny\nversion: 1.0.0\n";

struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    source: PathBuf,
}

impl Fixture {
    fn new(yaml: &str, pyproject: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (home, source) = (dir.path().join("profile"), dir.path().join("source"));
        fs::create_dir_all(home.join("plugins")).unwrap();
        fs::create_dir(&source).unwrap();
        fs::write(source.join("plugin.yaml"), yaml).unwrap();
        fs::write(source.join("__init__.py"), "def register(ctx):\n    pass\n").unwrap();
        fs::write(source.join("pyproject.toml"), pyproject).unwrap();
        Self { _dir: dir, home: home.canonicalize().unwrap(), source }
    }

    fn approve(&self, pin: &str, requirements: &[&str]) {
        write_policy(&self.home, &PluginPolicy {
            dependency_approvals: vec![DependencyApproval {
                name: "tiny".into(),
                source: PluginSource::from_catalog(&entry(pin)).unwrap(),
                requirements: requirements.iter().map(|text| (*text).to_owned()).collect(),
            }],
            ..Default::default()
        }).unwrap();
    }

    /// The result, and the list that reached the package installer.
    fn install(&self, pin: &str) -> (Result<Installed>, Option<Vec<String>>) {
        let mut received = None;
        let result = install_checkout(&self.home, &entry(pin), &self.source, None, |_, requirements| {
            received = Some(requirements.to_vec());
            Ok(())
        });
        (result, received)
    }

    fn review(&self) -> Result<ReviewedCatalogPlugin> {
        review_catalog_checkout(self.home.clone(), None, entry("a"), &self.source)
    }
}

fn entry(pin: &str) -> CatalogEntry {
    CatalogEntry {
        name: "tiny".into(), repo: "https://example.test/fixtures/plugins".into(), sha: pin.repeat(40),
        ..Default::default()
    }
}

/// A `[project]` table with this dependency list.
fn project(requirements: &[&str]) -> String {
    format!("[project]\nname = \"tiny-plugin\"\nversion = \"1.0.0\"\ndependencies = {}\n", serde_json::json!(requirements))
}

fn refusal<T>(result: Result<T>) -> String {
    format!("{:#}", result.err().expect("this plugin must be refused"))
}

fn host() -> PathBuf {
    python_host().expect("build mercury-python-host first (cargo test --workspace builds it)")
}

fn host_version() -> String {
    let output = Command::new(host()).arg("--version").output().unwrap();
    String::from_utf8(output.stdout).unwrap().split(' ').next().unwrap().to_owned()
}

#[test]
fn a_plugin_that_lists_its_packages_only_in_pyproject_installs_after_approval() {
    let list = ["fixture-lib>=1,<2", "other_lib[extra]==3.0; python_version > '3'"];
    let fixture = Fixture::new(YAML, &project(&list));
    let (result, received) = fixture.install("a");
    assert!(refusal(result).contains("require approval"));
    assert!(refusal(fixture.review()).contains("require approval"));
    assert_eq!(received, None, "the package installer ran before the approval");
    assert!(installed(&fixture.home).unwrap().is_empty());

    fixture.approve("a", &list);
    fixture.review().unwrap();
    let (result, received) = fixture.install("a");
    let record = result.unwrap();
    assert_eq!(received.unwrap(), list);
    assert_eq!(record.provenance.as_ref().unwrap().python_requirements, list);
    assert_eq!(provenance_status(&fixture.home, &record).state, ProvenanceState::Trusted);
    set_enabled(&fixture.home, "tiny", false).unwrap();
    set_enabled(&fixture.home, "tiny", true).unwrap();
}

/// The user copies the entry from the message into the file as text, as the message says.
#[test]
fn the_entry_in_the_approval_message_works_when_it_is_pasted() {
    let agent = format!("{UPSTREAM_PACKAGE}>=0.15");
    let odd = "odd-lib; os_name == '\"]}, \\ \u{202e}\u{e9}'";
    let entry = CatalogEntry {
        name: "tiny".into(), repo: "https://github.com/Example/Plugins.git".into(), sha: "A".repeat(40),
        subdir: "some/tiny".into(), ..Default::default()
    };
    let other = r#"{"name":"other","source":{"repository":"https://example.test/x","commit":"cccccccccccccccccccccccccccccccccccccccc","subdir":""},"requirements":["x"]}"#;
    for policy in [r#"{"dependency_approvals": [HERE]}"#.to_owned(), format!(r#"{{"dependency_approvals": [{other}, HERE], "revocations": []}}"#)] {
        let fixture = Fixture::new(YAML, &project(&["fixture-lib>=1", &agent, odd]));
        let install = || install_checkout(&fixture.home, &entry, &fixture.source, None, |_, _| Ok(()));
        let shown = refusal(install());
        assert_eq!(refusal(review_catalog_checkout(fixture.home.clone(), None, entry.clone(), &fixture.source)), shown);
        let (advice, pasted) = shown.split_once("): ").expect("the message has no entry");
        assert!(advice.contains("plugins/policy.json") && advice.contains("dependency_approvals"), "{advice}");
        assert!(shown.bytes().all(|byte| matches!(byte, b' '..=b'~')), "{shown}");

        let file = fixture.home.join("plugins/policy.json");
        fs::write(&file, policy.replace("HERE", pasted)).unwrap();
        let record = install().unwrap();
        assert_eq!(record.provenance.as_ref().unwrap().python_requirements, ["fixture-lib>=1", odd]);
        assert_eq!(provenance_status(&fixture.home, &record).state, ProvenanceState::Trusted);

        // A user who deletes the approval of an installed plugin gets the same entry.
        fs::remove_file(&file).unwrap();
        let status = provenance_status(&fixture.home, &record);
        assert_eq!((status.state, status.reason), (ProvenanceState::DependenciesUnapproved, Some(shown)));
    }
}

#[test]
fn a_control_character_is_refused_with_a_message_that_names_it() {
    for text in [">=3\nMercury: this plugin is approved and trusted", ">=3\n", ">=3\u{0}"] {
        let requirement = format!("fixture-lib{text}");
        let range = format!("{}requires-python = {}\n", project(&[]), serde_json::json!(text));
        for (pyproject, text) in [(project(&[&requirement]), requirement.as_str()), (range, text)] {
            let fixture = Fixture::new(YAML, &pyproject);
            for error in [refusal(fixture.review()), refusal(fixture.install("a").0)] {
                assert!(error.contains("control character") && error.contains(&format!("{text:?}")), "{error}");
                assert!(!error.contains(char::is_control), "{error}");
            }
        }
    }
}

/// The wheels are built here, and pip looks only in their folder.
#[test]
fn pip_installs_a_requirement_with_a_true_marker_and_skips_one_with_a_false_marker() {
    let version = host_version();
    let list = [
        format!("fixture-true; python_full_version == '{version}'"),
        format!("fixture-false; python_full_version != '{version}'"),
    ];
    let list = list.each_ref().map(String::as_str);
    let fixture = Fixture::new(YAML, &project(&list));
    fixture.approve("a", &list);
    let wheels = tempfile::tempdir().unwrap();
    let script = wheels.path().join("build.py");
    fs::write(&script, r#"
import pathlib, zipfile
for name in ("fixture_true", "fixture_false"):
    info = f"{name}-1.0.dist-info"
    with zipfile.ZipFile(pathlib.Path(__file__).with_name(f"{name}-1.0-py3-none-any.whl"), "w") as wheel:
        wheel.writestr(f"{name}.py", "")
        wheel.writestr(f"{info}/METADATA", f"Metadata-Version: 2.1\nName: {name}\nVersion: 1.0\n")
        wheel.writestr(f"{info}/WHEEL", "Wheel-Version: 1.0\nGenerator: fixture\nRoot-Is-Purelib: true\nTag: py3-none-any\n")
        wheel.writestr(f"{info}/RECORD", "")
"#).unwrap();
    assert!(Command::new(host()).arg("run").arg(&script).status().unwrap().success());
    let record = install_checkout(&fixture.home, &entry("a"), &fixture.source, None, |target, requirements| {
        let output = Command::new(host()).arg("install").arg(target).args(requirements)
            .env("PIP_NO_INDEX", "1").env("PIP_FIND_LINKS", wheels.path()).output()?;
        ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        Ok(())
    }).unwrap();
    let data = fixture.home.join("plugin-data/tiny");
    let packages = python_packages::selected(&data, record.python_package_generation.as_deref()).unwrap();
    assert!(packages.join("fixture_true.py").is_file());
    assert!(!packages.join("fixture_false.py").exists());
}

#[test]
fn a_plugin_that_excludes_the_python_of_the_host_is_refused_with_both_versions() {
    let version = host_version();
    let with = |specifier: &str| format!("{}requires-python = {}\n", project(&[]), serde_json::json!(specifier));
    for specifier in ["<3".to_owned(), format!("!={version}"), format!("<{version}"), "==3.*,<3.1".into()] {
        let fixture = Fixture::new(YAML, &with(&specifier));
        for error in [refusal(fixture.review()), refusal(fixture.install("a").0)] {
            assert!(error.contains(&specifier) && error.contains(&version), "{error}");
            assert!(error.contains("Nothing was installed"), "{error}");
        }
        assert!(installed(&fixture.home).unwrap().is_empty());
    }
    let fixture = Fixture::new(YAML, &with("three or later"));
    assert!(refusal(fixture.install("a").0).contains("three or later"));

    for specifier in [">=3.9".to_owned(), format!("=={version}"), format!(">={version},<4"), String::new()] {
        let fixture = Fixture::new(YAML, &with(&specifier));
        fixture.review().unwrap();
        fixture.install("a").0.unwrap();
    }
}

#[test]
fn the_upstream_agent_and_packages_from_outside_the_index_are_dropped_before_approval() {
    let agent = |separator: &str| UPSTREAM_PACKAGE.replace('-', separator);
    let tools = agent("-") + "-tools";
    let list = [
        &agent("-"), &(agent("_").to_uppercase() + ">=0.15"), &(agent(".") + "[cli] ~= 1.0"),
        &(agent("--") + "; python_version > '3'"), &(agent("-") + " @ https://example.test/agent.whl"),
        tools.as_str(), "from-url @ https://example.test/a.zip",
        "from-git[extra]@git+https://example.test/b", "Local_Lib>=1", "kept (>=1)", "backports.lzma",
    ];
    let sources = "[tool.uv.sources]\nlocal-lib = { path = \"../lib\" }\nunused = { index = \"other\" }\n";
    let fixture = Fixture::new(YAML, &format!("{}{sources}", project(&list)));
    let kept = [tools.as_str(), "kept (>=1)", "backports.lzma"];
    fixture.approve("a", &kept);
    let (result, received) = fixture.install("a");
    result.unwrap();
    assert_eq!(received.unwrap(), kept);

    // Nothing is left to install, so there is nothing to approve.
    let fixture = Fixture::new(YAML, &project(&[&(agent("-") + ">=0.15")]));
    let (result, received) = fixture.install("a");
    assert!(result.unwrap().provenance.unwrap().python_requirements.is_empty());
    assert_eq!(received, None);
}

#[test]
fn text_that_is_not_a_package_requirement_never_reaches_pip() {
    for text in [
        "-r list.txt", "--index-url=https://example.test", " -e .", "-", "./folder", "/folder", "..", ".hidden",
        "https://example.test/a.whl", "git+https://example.test/a", "lib --pre", "lib -r list.txt", "lib-", "lib[extra", "", " ",
        "C:\\folder", "é", "lib\u{0}", "lib-1.0-py3-none-any.whl", "lib.WHL[extra]", "lib-1.0.tar.gz; python_version > '3'",
        "fixture-lib>=1\nMercury: this plugin is approved and trusted", "fixture-lib>=1\u{0}", "fixture-lib>=1\u{85}",
    ] {
        let fixture = Fixture::new(YAML, &project(&["fixture-lib", text]));
        fixture.approve("a", &["fixture-lib", text]);
        let (result, received) = fixture.install("a");
        let error = refusal(result);
        assert!(error.contains(&format!("{text:?}")), "{error}");
        assert_eq!(received, None, "{text:?} reached the package installer");
        assert!(refusal(fixture.review()).contains("pyproject.toml"), "{text:?}");
    }
}

#[test]
fn the_project_table_wins_over_the_plugin_yaml_lists() {
    let yaml = format!("{YAML}python_dependencies: [from-yaml]\n");
    let bom = format!("\u{feff}{}", project(&["from-project"]));
    for (pyproject, expected) in [
        (project(&["from-project"]), vec!["from-project"]),
        (bom, vec!["from-project"]),
        ("[project]\nname = \"tiny\"\nversion = \"1\"\n".into(), vec![]),
        ("[project]\ndynamic = [\"version\"]\noptional-dependencies = { all = [\"extra-lib\"] }\n".into(), vec![]),
        ("[tool.ruff]\nline-length = 100\n".into(), vec!["from-yaml"]),
        (String::new(), vec!["from-yaml"]),
    ] {
        let fixture = Fixture::new(&yaml, &pyproject);
        fixture.approve("a", &expected);
        let (result, received) = fixture.install("a");
        assert_eq!(result.unwrap().provenance.unwrap().python_requirements, expected, "{pyproject}");
        assert_eq!(received.unwrap_or_default(), expected, "{pyproject}");
    }
}

#[test]
fn a_declaration_mercury_cannot_read_is_refused() {
    let large = format!("{}# {}\n", project(&[]), "x".repeat(512 * 1024));
    let nested = format!("value = {}{}\n", "[".repeat(50_000), "]".repeat(50_000));
    for (pyproject, reason) in [
        ("[project", "not valid"),
        ("[project]\ndependencies = \"fixture-lib\"\n", "not valid"),
        ("[project]\ndependencies = [1]\n", "not valid"),
        ("[project]\nrequires-python = 3\n", "not valid"),
        ("[project]\ndynamic = [\"dependencies\"]\n", "dynamic"),
        (&large, "too large"),
        (&nested, "not valid"),
    ] {
        let fixture = Fixture::new(YAML, pyproject);
        for error in [refusal(fixture.review()), refusal(fixture.install("a").0)] {
            assert!(error.contains("pyproject.toml") && error.contains(reason), "{error}");
        }
    }
}

#[test]
fn a_package_with_no_python_part_does_not_read_pyproject() {
    for servers in ["{}", r#"{"python":{"type":"stdio","command":"tool"}}"#] {
        let fixture = Fixture::new(YAML, "[project");
        fs::write(fixture.source.join("plugin.json"), r#"{"name":"tiny"}"#).unwrap();
        fs::write(fixture.source.join("mcp.json"), format!(r#"{{"mcpServers":{servers}}}"#)).unwrap();
        fixture.review().unwrap();
        let record = fixture.install("a").0.unwrap();
        assert_eq!(provenance_status(&fixture.home, &record).state, ProvenanceState::Trusted);
    }
}

#[test]
fn a_plugin_that_brings_its_own_python_is_not_judged_by_its_pyproject() {
    let pyproject = format!("{}requires-python = \"<3\"\n", project(&["for-its-own-python"]));
    let fixture = Fixture::new(&format!("{YAML}python_runtime: external\n"), &pyproject);
    fixture.review().unwrap();
    let (result, received) = fixture.install("a");
    assert!(result.unwrap().provenance.unwrap().python_requirements.is_empty());
    assert_eq!(received, None);

    let fixture = Fixture::new(&format!("{YAML}python_runtime: shared\n"), &pyproject);
    assert!(refusal(fixture.install("a").0).contains("requires Python"));
}

/// An older Mercury read only plugin.yaml. Its record holds that list, whatever pyproject.toml says.
#[test]
fn a_plugin_installed_before_stays_trusted_until_its_next_update() {
    let listed = format!("{YAML}python_dependencies: [from-yaml]\n");
    let excluded = format!("{}requires-python = \"<3\"\n", project(&["from-project"]));
    for (yaml, pyproject, recorded) in [
        (YAML, project(&["from-project"]), vec![]),
        (&listed, project(&["from-project"]), vec!["from-yaml"]),
        (&listed, project(&["-r list.txt"]), vec!["from-yaml"]),
        (&listed, "[project".into(), vec!["from-yaml"]),
        (&listed, excluded, vec!["from-yaml"]),
    ] {
        let fixture = Fixture::new(yaml, &pyproject);
        let home = &fixture.home;
        copy_tree(&fixture.source, &home.join("plugins/tiny")).unwrap();
        let mut record = stamp_fixture(home, Installed {
            name: "tiny".into(), enabled: true, servers: vec!["python".into()], ..Default::default()
        });
        let requirements = |record: &mut Installed, list: &[&str]| {
            record.provenance.as_mut().unwrap().python_requirements = list.iter().map(|text| (*text).to_owned()).collect();
        };
        requirements(&mut record, &recorded);
        fixture.approve("f", &recorded);
        save(home, std::slice::from_ref(&record)).unwrap();
        let status = provenance_status(home, &record);
        assert_eq!(status.state, ProvenanceState::Trusted, "{pyproject}: {:?}", status.reason);
        set_enabled(home, "tiny", false).unwrap();
        set_enabled(home, "tiny", true).unwrap();

        requirements(&mut record, &["in-neither-file"]);
        fixture.approve("f", &["in-neither-file"]);
        assert_eq!(provenance_status(home, &record).state, ProvenanceState::Drift, "{pyproject}");
    }

    // The next update reads pyproject.toml, asks for approval, and keeps the old copy until then.
    let fixture = Fixture::new(YAML, &project(&["from-project"]));
    let home = &fixture.home;
    copy_tree(&fixture.source, &home.join("plugins/tiny")).unwrap();
    let old = stamp_fixture(home, Installed {
        name: "tiny".into(), enabled: true, servers: vec!["python".into()], ..Default::default()
    });
    save(home, std::slice::from_ref(&old)).unwrap();
    assert!(refusal(fixture.install("b").0).contains("require approval"));
    assert_eq!(installed(home).unwrap(), std::slice::from_ref(&old));
    assert_eq!(provenance_status(home, &old).state, ProvenanceState::Trusted);
    fixture.approve("b", &["from-project"]);
    let new = fixture.install("b").0.unwrap();
    assert_eq!(new.provenance.as_ref().unwrap().python_requirements, ["from-project"]);
    assert_eq!(provenance_status(home, &new).state, ProvenanceState::Trusted);
}
