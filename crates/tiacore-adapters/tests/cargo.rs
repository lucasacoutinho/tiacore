#![forbid(unsafe_code)]

use std::{collections::BTreeMap, ffi::OsString, fs, path::Path, process::Command};

use serde::Deserialize;
use serde_json::Value;
use tiacore_adapters::cargo::{run, run_cargo, CargoOptions, CargoResult};
use tiacore_assurance::verify::verify_with;
use tiacore_engine::plan::protocol::UnknownChange;
use tiacore_wire::{
    protocol::{TiaImpactGraph, TiaImpactPlan, TiaImpactPlanMode as Mode},
    verification::{
        TiaProtocolVerificationSnapshot,
        TiaSuiteOutcome::{Failed, Passed, Unknown},
        TiaVerificationOptions,
    },
};

const A: &str = "cargo-package:app_a";
const B: &str = "cargo-package:app_b";
const CORE: &str = "cargo-package:core_lib";
const STATE: &str = ".tia/cargo/state.json";
const WORKSPACE: &str = "[workspace]\nresolver = \"2\"\nmembers = [\"crates/*\"]\n";
const LIB: &str =
    "pub fn value() -> usize { 42 }\n#[test] fn core_test() { assert_eq!(value(), 42); }\n";
const APP: &str = "#[test] fn app_a_test() { assert_eq!(core_lib::value(), 42); }\n";

struct Fixture {
    _temp: tempfile::TempDir,
    options: CargoOptions,
    env: BTreeMap<OsString, OsString>,
}

#[derive(Debug, Deserialize)]
struct Envelope {
    packages: Vec<String>,
    plan: TiaImpactPlan,
}

#[derive(Debug)]
struct Run {
    status: i32,
    plan: TiaImpactPlan,
    packages: Vec<String>,
    output: String,
    stderr: String,
}

impl Run {
    fn expect(&self, mode: Mode, selected: &[&str]) {
        assert_eq!(self.status, 0, "{self:#?}");
        assert_eq!(self.plan.mode, mode, "{self:#?}");
        assert_eq!(self.plan.selected, selected, "{self:#?}");
        assert_eq!(
            self.packages,
            selected
                .iter()
                .map(|id| id.trim_start_matches("cargo-package:"))
                .collect::<Vec<_>>()
        );
    }
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let mut env: BTreeMap<_, _> = std::env::vars_os().collect();
        for key in [
            "TIA_FRESH",
            "TIA_VERIFICATION_DIRECTORY",
            "TIA_VERIFICATION_PHASE",
            "TIA_CACHE_DIR",
            "TIA_VERIFICATION_SNAPSHOT_PATH",
        ] {
            env.remove(&OsString::from(key));
        }
        let options = CargoOptions {
            root: temp.path().join("workspace"),
            json_plan: true,
            environment: BTreeMap::from([
                (
                    "CARGO_TARGET_DIR".into(),
                    temp.path().join("shared-target").into_os_string(),
                ),
                ("CARGO_BUILD_JOBS".into(), "2".into()),
                ("CARGO_NET_OFFLINE".into(), "true".into()),
                ("CARGO_TERM_COLOR".into(), "never".into()),
            ]),
            ..CargoOptions::default()
        };
        let fixture = Self {
            _temp: temp,
            options,
            env,
        };
        fixture.write("Cargo.toml", WORKSPACE);
        fixture.member("core_lib", "", LIB);
        fixture.member(
            "app_a",
            "[dependencies]\ncore_lib = { path = \"../core_lib\" }\n",
            APP,
        );
        fixture.member("app_b", "", "#[test] fn app_b_test() {}\n");
        fixture
    }

    fn member(&self, name: &str, deps: &str, source: &str) {
        self.write(
            &format!("crates/{name}/Cargo.toml"),
            &format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{deps}"
            ),
        );
        self.write(&format!("crates/{name}/src/lib.rs"), source);
    }

    fn write(&self, path: &str, contents: &str) {
        let file = self.options.root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    }

    fn execute(&self) -> Run {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let status = run(&self.options, &self.env, &mut stdout, &mut stderr)
            .unwrap_or_else(|error| panic!("{error}\n{}", String::from_utf8_lossy(&stderr)));
        let stdout = String::from_utf8(stdout).unwrap();
        let (line, output) = stdout.split_once('\n').unwrap();
        let Envelope { plan, packages } = serde_json::from_str(line).unwrap();
        Run {
            status,
            plan,
            packages,
            output: output.into(),
            stderr: String::from_utf8(stderr).unwrap(),
        }
    }

    fn state(&self) -> Vec<u8> {
        fs::read(self.options.root.join(STATE)).unwrap()
    }

    fn graph(&self) -> TiaImpactGraph {
        let value: Value = serde_json::from_slice(&self.state()).unwrap();
        serde_json::from_value(value["graph"].clone()).unwrap()
    }

    fn verification(&mut self, dir: &Path) {
        self.env
            .insert("TIA_VERIFICATION_DIRECTORY".into(), dir.as_os_str().into());
        self.env
            .insert("TIA_VERIFICATION_PHASE".into(), "full".into());
        self.env.insert("TIA_FRESH".into(), "true".into());
    }

    fn git(&self, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(&self.options.root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn snapshot(dir: &Path) -> TiaProtocolVerificationSnapshot {
    let files: Vec<_> = fs::read_dir(dir.join("full"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1);
    serde_json::from_slice(&fs::read(&files[0]).unwrap()).unwrap()
}

#[test]
fn cold_workspace_records_catalog_then_skips_and_selects_only_affected_packages() {
    let fixture = Fixture::new();
    let cold = fixture.execute();
    cold.expect(Mode::Full, &[A, B, CORE]);
    assert!(cold.output.contains("app_b_test"));
    let graph = fixture.graph();
    assert!(graph.complete);
    assert_eq!(graph.suites[0].adapter, "cargo-test");
    assert_eq!(graph.suites[0].file, "crates/app_a/Cargo.toml");
    assert_eq!(graph.suites[0].tags.as_deref().unwrap(), [A, "cargo-tests"]);
    assert!(graph.suites.iter().all(|suite| suite.project == "app_a"));
    assert_eq!(graph.invalidators.as_ref().unwrap().len(), 6);
    let clean = fixture.execute();
    clean.expect(Mode::Skip, &[]);
    assert!(clean.output.is_empty());
    assert!(!clean.stderr.contains("Running unittests"));
    fixture.write("crates/app_a/src/lib.rs", &format!("{APP}// app edit\n"));
    let app = fixture.execute();
    app.expect(Mode::Selective, &[A]);
    assert!(app.output.contains("app_a_test"));
    assert!(!app.output.contains("core_test") && !app.output.contains("app_b_test"));
    fixture.write(
        "crates/core_lib/src/lib.rs",
        &format!("{LIB}// core edit\n"),
    );
    let core = fixture.execute();
    core.expect(Mode::Selective, &[A, CORE]);
    assert!(core.output.contains("app_a_test") && core.output.contains("core_test"));
    assert!(!core.output.contains("app_b_test"));
    fixture.execute().expect(Mode::Skip, &[]);
    assert_eq!(graph.fingerprint, fixture.graph().fingerprint);
}

#[test]
fn lockfile_and_workspace_configuration_invalidate_the_full_catalog() {
    let fixture = Fixture::new();
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    let lock = fs::read_to_string(fixture.options.root.join("Cargo.lock")).unwrap();
    fixture.write("Cargo.lock", &format!("{lock}\n# changed\n"));
    let changed = fixture.execute();
    changed.expect(Mode::Full, &[A, B, CORE]);
    assert!(changed.plan.changed_files.contains(&"Cargo.lock".into()));
    fixture.write(".cargo/config.toml", "[build]\njobs = 1\n");
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    fixture.write("Cargo.toml", &format!("{WORKSPACE}# changed\n"));
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
}

#[test]
fn allowlist_fresh_force_and_fingerprint_suffix_control_execution() {
    let mut fixture = Fixture::new();
    fixture.options.environment_allowlist = vec!["SIGNIFICANT".into()];
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    fixture
        .options
        .environment
        .insert("CI_RUN_ID".into(), "123".into());
    fixture.execute().expect(Mode::Skip, &[]);
    fixture
        .options
        .environment
        .insert("SIGNIFICANT".into(), "1".into());
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    fixture.env.insert("TIA_FRESH".into(), "yes".into());
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    fixture.env.remove(&OsString::from("TIA_FRESH"));
    fixture.execute().expect(Mode::Skip, &[]);
    fixture.options.force_full = true;
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    fixture.options.force_full = false;
    fixture.options.environment_fingerprint_suffix = "new runtime".into();
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
}

#[test]
fn package_and_test_filters_never_create_or_overwrite_workspace_state() {
    let mut fixture = Fixture::new();
    fixture.options.packages = vec!["app_a".into()];
    let filtered = fixture.execute();
    filtered.expect(Mode::Full, &[A]);
    assert!(!filtered.output.contains("app_b_test"));
    assert!(!fixture.options.root.join(STATE).exists());
    fixture.options.packages.clear();
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    let before = fixture.state();
    fixture.write("crates/app_a/src/lib.rs", &format!("{APP}// edited\n"));
    fixture.options.test_arguments = vec!["app_a_test".into(), "--".into(), "--nocapture".into()];
    let partial = fixture.execute();
    partial.expect(Mode::Full, &[A, B, CORE]);
    assert!(partial.output.contains("app_a_test"));
    assert!(!partial.output.contains("app_b_test"));
    assert_eq!(fixture.state(), before);
    fixture.options.test_arguments.clear();
    fixture.options.packages = vec!["app_a".into()];
    fixture.execute().expect(Mode::Selective, &[A]);
    assert_eq!(fixture.state(), before);
    fixture.options.packages.clear();
    fixture.execute().expect(Mode::Selective, &[A]);
}

#[test]
fn failures_preserve_state_and_snapshots_distinguish_failed_passed_and_unknown_packages() {
    let mut fixture = Fixture::new();
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    let before = fixture.state();
    fixture.write(
        "crates/app_b/src/lib.rs",
        "#[test] fn bad() { panic!(\"failed\"); }\n",
    );
    let failed = fixture.execute();
    assert_ne!(failed.status, 0);
    assert_eq!(failed.plan.selected, [B]);
    assert!(failed.output.contains("test result: FAILED"));
    assert_eq!(fixture.state(), before);
    let dir = tempfile::tempdir().unwrap();
    fixture.verification(dir.path());
    fixture.options.test_arguments = vec!["--no-fail-fast".into()];
    let rerun = fixture.execute();
    assert_ne!(rerun.status, 0);
    let failure = snapshot(dir.path());
    assert!(!failure.success);
    assert_eq!(failure.suite_outcomes[A], Passed, "{rerun:#?}");
    assert_eq!(failure.suite_outcomes[B], Failed, "{rerun:#?}");
    assert_eq!(failure.suite_outcomes[CORE], Passed, "{rerun:#?}");
    fixture.write(
        "crates/core_lib/src/lib.rs",
        "compile_error!(\"broken core\");\n",
    );
    let broken = fixture.execute();
    assert_ne!(broken.status, 0);
    let compile = snapshot(dir.path());
    assert_eq!(compile.suite_outcomes[CORE], Failed, "{broken:#?}");
    assert_eq!(compile.suite_outcomes[A], Unknown);
    assert_eq!(compile.suite_outcomes[B], Unknown);
    assert_eq!(fixture.state(), before);
}

#[test]
fn a_successful_test_that_modifies_inputs_cannot_promote_or_verify() {
    let mut fixture = Fixture::new();
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    let before = fixture.state();
    fixture.write(
        "crates/app_b/src/lib.rs",
        r#"
        #[test] fn modify() {
            std::fs::write("changed.txt", "changed").unwrap();
        }
    "#,
    );
    let run = fixture.execute();
    run.expect(Mode::Selective, &[B]);
    assert!(run.stderr.contains("not promoted"));
    assert_eq!(fixture.state(), before);
    fs::remove_file(fixture.options.root.join("crates/app_b/changed.txt")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    fixture.verification(dir.path());
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    assert!(!snapshot(dir.path()).graph.complete);
    assert_eq!(fixture.state(), before);
}

#[test]
fn a_test_deleting_an_ignored_lockfile_cannot_be_hidden_by_metadata_refresh() {
    let fixture = Fixture::new();
    fixture.write(".gitignore", "Cargo.lock\n");
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    let before = fixture.state();
    fixture.write(
        "crates/app_b/src/lib.rs",
        r#"
        #[test] fn remove_lock() {
            std::fs::remove_file("../../Cargo.lock").unwrap();
        }
    "#,
    );
    let changed = fixture.execute();
    changed.expect(Mode::Selective, &[B]);
    assert!(changed.stderr.contains("not promoted"), "{changed:#?}");
    assert_eq!(fixture.state(), before);
    assert!(!fixture.options.root.join("Cargo.lock").exists());
}

#[test]
fn differential_verification_compares_selective_and_fresh_workspace_and_preserves_state() {
    let fixture = Fixture::new();
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    let before = fixture.state();
    fixture.write("crates/core_lib/src/lib.rs", &format!("{LIB}// change\n"));
    let receipt = verify_with(
        &TiaVerificationOptions {
            command: "tiacore".into(),
            arguments: Some(vec!["cargo".into()]),
            cwd: Some(fixture.options.root.to_str().unwrap().into()),
            artifacts_directory: Some("evidence".into()),
            keep_artifacts: Some(true),
            environment: None,
            output: None,
        },
        |phase| {
            let mut env = fixture.env.clone();
            for (key, value) in &phase.environment {
                if let Some(value) = value {
                    env.insert(key.into(), value.clone());
                } else {
                    env.remove(&OsString::from(key));
                }
            }
            run(&fixture.options, &env, &mut Vec::new(), &mut Vec::new())
        },
    )
    .unwrap();
    assert!(receipt.success && receipt.verified, "{receipt:#?}");
    assert!(receipt.issues.is_empty(), "{receipt:#?}");
    assert_eq!(receipt.performance.selective_executed_tests, 2);
    assert_eq!(receipt.performance.full_executed_tests, 3);
    let selection = receipt.runners[0].selection.as_ref().unwrap();
    assert_eq!(selection.expected_test_ids, [A, CORE]);
    assert_eq!(selection.executed_test_ids, [A, CORE]);
    assert_eq!(fixture.state(), before);
}

#[test]
fn public_entrypoint_rejects_relative_cache_paths_outside_workspace() {
    let mut fixture = Fixture::new();
    fixture.options.cache_directory = "../cache".into();
    let result: CargoResult = run_cargo(&fixture.options, &mut Vec::new(), &mut Vec::new());
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("cache directory escapes project"));
}

#[test]
fn gitignored_assets_and_new_files_select_transitive_dev_and_build_dependents() {
    let fixture = Fixture::new();
    const TOOL: &str = "cargo-package:tool";
    const CLIENT: &str = "cargo-package:client";
    fixture.member(
        "tool",
        "[build-dependencies]\nrenamed = { package = \"core_lib\", path = \"../core_lib\" }\n",
        "pub fn tool() {}\n",
    );
    fixture.write(
        "crates/tool/build.rs",
        "fn main() { assert_eq!(renamed::value(), 42); }\n",
    );
    fixture.member(
        "client",
        "[dev-dependencies]\ntool = { path = \"../tool\" }\n",
        "#[test] fn check_tool() { tool::tool(); }\n",
    );
    fixture.write(".gitignore", ".tia/\nasset.txt\nCargo.lock\n");
    fixture.write(
        "crates/core_lib/src/lib.rs",
        &format!("{LIB}pub const ASSET: &str = include_str!(\"asset.txt\");\n"),
    );
    fixture.write("crates/core_lib/src/asset.txt", "first");
    fixture.git(&["init", "-q"]);
    fixture.git(&["add", "."]);
    fixture.git(&[
        "-c",
        "user.name=fixture",
        "-c",
        "user.email=fixture@example.org",
        "-c",
        "commit.gpgSign=false",
        "commit",
        "-qm",
        "initial",
    ]);
    fixture
        .execute()
        .expect(Mode::Full, &[A, B, CLIENT, CORE, TOOL]);
    fixture.execute().expect(Mode::Skip, &[]);
    fixture.write("crates/core_lib/src/asset.txt", "second");
    fixture
        .execute()
        .expect(Mode::Selective, &[A, CLIENT, CORE, TOOL]);
    fixture.write("crates/core_lib/data.bin", "new");
    fixture
        .execute()
        .expect(Mode::Selective, &[A, CLIENT, CORE, TOOL]);
    fs::remove_file(fixture.options.root.join("crates/core_lib/data.bin")).unwrap();
    fixture
        .execute()
        .expect(Mode::Selective, &[A, CLIENT, CORE, TOOL]);
    fs::remove_file(fixture.options.root.join("Cargo.lock")).unwrap();
    fixture
        .execute()
        .expect(Mode::Full, &[A, B, CLIENT, CORE, TOOL]);
}

#[test]
fn root_package_owns_only_its_own_files_and_excludes_build_cache_and_nested_members() {
    let mut fixture = Fixture::new();
    fixture.write(
        "Cargo.toml",
        &format!(
            "{WORKSPACE}\n[package]\nname = \"z_root\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"
        ),
    );
    fixture.write("src/lib.rs", "#[test] fn root_test() {}\n");
    fixture.options.cache_directory = "cache/tia".into();
    fixture.options.environment.insert(
        "CARGO_TARGET_DIR".into(),
        fixture.options.root.join("custom-build").into_os_string(),
    );
    const ROOT: &str = "cargo-package:z_root";
    fixture.execute().expect(Mode::Full, &[A, B, CORE, ROOT]);
    let value: Value = serde_json::from_slice(
        &fs::read(fixture.options.root.join("cache/tia/state.json")).unwrap(),
    )
    .unwrap();
    let graph: TiaImpactGraph = serde_json::from_value(value["graph"].clone()).unwrap();
    assert!(graph.suites.iter().all(|suite| suite.project == "z_root"));
    assert!(!graph
        .observations
        .iter()
        .any(|edge| edge.suite_id == ROOT && edge.source.starts_with("crates/")));
    for file in [
        "target/log",
        "crates/app_b/target/log",
        "crates/app_a/node_modules/pkg/data",
        ".tia/other",
        "custom-build/extra",
    ] {
        fixture.write(file, "ignored");
    }
    fixture.execute().expect(Mode::Skip, &[]);
    fixture.write("crates/app_b/src/lib.rs", "#[test] fn changed() {}\n");
    fixture.execute().expect(Mode::Selective, &[B]);
    fixture.write("src/asset.bin", "new");
    fixture.execute().expect(Mode::Selective, &[ROOT]);
}

#[test]
fn project_override_unknown_change_policy_and_corrupt_cache_recovery() {
    let mut fixture = Fixture::new();
    fixture.options.project = Some("project-override".into());
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    assert!(fixture
        .graph()
        .suites
        .iter()
        .all(|suite| suite.project == "project-override"));
    fixture.write("README.md", "outside all members");
    fixture.options.on_unknown_change = UnknownChange::Ignore;
    fixture.execute().expect(Mode::Skip, &[]);
    fixture.options.on_unknown_change = UnknownChange::Full;
    fixture.options.ignore_changes = vec!["README.md".into()];
    fixture.execute().expect(Mode::Skip, &[]);
    fixture.options.ignore_changes.clear();
    fixture.execute().expect(Mode::Full, &[A, B, CORE]);
    fixture.write(STATE, "{");
    let recovered = fixture.execute();
    recovered.expect(Mode::Full, &[A, B, CORE]);
    assert!(recovered.stderr.contains("ignoring incompatible state"));
    fixture.execute().expect(Mode::Skip, &[]);
}

#[cfg(unix)]
#[test]
fn symlinks_cannot_redirect_cache_or_workspace_members_outside_the_root() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), fixture.options.root.join(".tia")).unwrap();
    let rejected = run(
        &fixture.options,
        &fixture.env,
        &mut Vec::new(),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert!(rejected
        .to_string()
        .contains("cache directory escapes project"));
    fs::remove_file(fixture.options.root.join(".tia")).unwrap();
    fs::create_dir_all(outside.path().join("src")).unwrap();
    fs::write(
        outside.path().join("Cargo.toml"),
        "[package]\nname = \"outside\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(outside.path().join("src/lib.rs"), "").unwrap();
    symlink(outside.path(), fixture.options.root.join("crates/link")).unwrap();
    let error = run(
        &fixture.options,
        &fixture.env,
        &mut Vec::new(),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("external manifest"), "{error}");
    assert!(!fixture.options.root.join(STATE).exists());
}
