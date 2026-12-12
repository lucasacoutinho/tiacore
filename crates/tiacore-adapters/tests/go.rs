use std::{collections::BTreeMap, ffi::OsString, fs, path::Path, process::Command};

use serde::Deserialize;
use serde_json::Value;
use tiacore_adapters::go::{run, Options};
use tiacore_assurance::verify::verify_with;
use tiacore_engine::plan::protocol::UnknownChange;
use tiacore_wire::{
    protocol::{TiaImpactGraph, TiaImpactPlan, TiaImpactPlanMode as Mode},
    verification::{TiaProtocolVerificationSnapshot, TiaSuiteOutcome, TiaVerificationOptions},
};

const APP_A: &str = "go-package:example.com/fixture/app/a";
const APP_B: &str = "go-package:example.com/fixture/app/b";
const LIB_A: &str = "go-package:example.com/fixture/lib/a";
const LIB_B: &str = "go-package:example.com/fixture/lib/b";
const STATE: &str = ".tia/go/state.json";

struct Fixture {
    root: tempfile::TempDir,
    options: Options,
    env: BTreeMap<OsString, OsString>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut env: BTreeMap<_, _> = std::env::vars_os().collect();
        for name in [
            "TIA_FRESH",
            "TIA_VERIFICATION_DIRECTORY",
            "TIA_VERIFICATION_PHASE",
            "TIA_VERIFICATION_SNAPSHOT_PATH",
            "TIA_CACHE_DIR",
        ] {
            env.remove(&OsString::from(name));
        }
        for (key, value) in [
            ("GOFLAGS", "-p=2"),
            ("GOWORK", "off"),
            ("GOMAXPROCS", "2"),
            ("GOTOOLCHAIN", "local"),
        ] {
            env.insert(key.into(), value.into());
        }
        let options = Options {
            root: root.path().to_owned(),
            json_plan: true,
            ..Options::default()
        };
        let fixture = Self { root, options, env };
        for (path, contents) in [
            ("go.mod", include_str!("fixtures/project/go.mod")),
            ("app/a/a.go", include_str!("fixtures/project/app/a/a.go")),
            (
                "app/a/a_test.go",
                include_str!("fixtures/project/app/a/a_test.go"),
            ),
            ("app/b/b.go", include_str!("fixtures/project/app/b/b.go")),
            (
                "app/b/b_test.go",
                include_str!("fixtures/project/app/b/b_test.go"),
            ),
            ("lib/a/a.go", include_str!("fixtures/project/lib/a/a.go")),
            ("lib/b/b.go", include_str!("fixtures/project/lib/b/b.go")),
        ] {
            fixture.write(path, contents);
        }
        fixture
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn write(&self, path: &str, contents: &str) {
        let file = self.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    }

    fn execute(&self) -> Run {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let status = run(&self.options, &self.env, &mut stdout, &mut stderr)
            .unwrap_or_else(|error| panic!("{error}\n{}", String::from_utf8_lossy(&stderr)));
        let stdout = String::from_utf8(stdout).unwrap();
        let (plan, output) = stdout.split_once('\n').unwrap();
        let envelope: PlanLine = serde_json::from_str(plan).unwrap();
        Run {
            status,
            envelope,
            output: output.into(),
            stderr: String::from_utf8(stderr).unwrap(),
        }
    }

    fn state(&self) -> Vec<u8> {
        fs::read(self.path().join(STATE)).unwrap()
    }

    fn graph(&self) -> TiaImpactGraph {
        let value: Value = serde_json::from_slice(&self.state()).unwrap();
        serde_json::from_value(value["graph"].clone()).unwrap()
    }

    fn git(&self, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(self.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn verification_target(&mut self, directory: &Path, phase: &str) {
        self.env.insert(
            "TIA_VERIFICATION_DIRECTORY".into(),
            directory.as_os_str().into(),
        );
        self.env
            .insert("TIA_VERIFICATION_PHASE".into(), phase.into());
    }
}

#[derive(Debug, Deserialize)]
struct PlanLine {
    packages: Vec<String>,
    plan: TiaImpactPlan,
}

#[derive(Debug)]
struct Run {
    status: i32,
    envelope: PlanLine,
    output: String,
    stderr: String,
}

impl Run {
    fn mode(&self, expected: Mode) {
        assert_eq!(self.status, 0, "{self:?}");
        assert_eq!(self.envelope.plan.mode, expected, "{self:?}");
    }

    fn selected(&self, expected: &[&str]) {
        assert_eq!(self.envelope.plan.selected, expected, "{self:?}");
    }
}

fn snapshot(directory: &Path, phase: &str) -> TiaProtocolVerificationSnapshot {
    let paths: Vec<_> = fs::read_dir(directory.join(phase))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(paths.len(), 1, "{paths:?}");
    serde_json::from_slice(&fs::read(&paths[0]).unwrap()).unwrap()
}

#[test]
fn filesystem_baseline_selects_importers_and_compile_only_packages_then_invalidates_go_mod() {
    let fixture = Fixture::new();
    fixture.write("lib/standalone/standalone.go", "package standalone\n");
    let cold = fixture.execute();
    cold.mode(Mode::Full);
    cold.selected(&[
        APP_A,
        APP_B,
        LIB_A,
        LIB_B,
        "go-package:example.com/fixture/lib/standalone",
    ]);
    assert_eq!(cold.envelope.packages, ["./..."]);
    let graph = fixture.graph();
    assert_eq!(
        graph.suites[0].tags.as_deref().unwrap(),
        [APP_A, "go-tests"]
    );
    assert_eq!(
        graph.suites[2].tags.as_deref().unwrap(),
        [LIB_A, "go-compile"]
    );
    assert!(graph
        .observations
        .iter()
        .any(|edge| edge.suite_id == APP_A && edge.source == "lib/a/a.go"));

    let before = fixture.state();
    let clean = fixture.execute();
    clean.mode(Mode::Skip);
    assert!(clean.output.is_empty());
    assert_eq!(fixture.state(), before);

    fixture.write(
        "lib/a/a.go",
        "package a\nfunc Value() string { return \"a\" } // edited\n",
    );
    let edit = fixture.execute();
    edit.mode(Mode::Selective);
    edit.selected(&[APP_A, LIB_A]);
    assert_eq!(
        edit.envelope.packages,
        ["example.com/fixture/app/a", "example.com/fixture/lib/a"]
    );
    assert_eq!(edit.envelope.plan.changed_files, ["lib/a/a.go"]);

    fixture.write(
        "lib/standalone/standalone.go",
        "package standalone\nconst Value = 1\n",
    );
    let standalone = fixture.execute();
    standalone.mode(Mode::Selective);
    standalone.selected(&["go-package:example.com/fixture/lib/standalone"]);
    fixture.write(
        "go.mod",
        "module example.com/fixture\n\ngo 1.23\n\n// changed\n",
    );
    let module = fixture.execute();
    module.mode(Mode::Full);
    assert_eq!(module.envelope.plan.reason, "project structure changed");
}

#[test]
fn narrow_patterns_follow_gitignored_and_test_only_dependencies_outside_the_catalog() {
    let mut fixture = Fixture::new();
    fixture.options.package_patterns = vec!["./app/...".into()];
    fixture.write(".gitignore", "lib/a/a.go\n");
    fixture.write(
        "app/a/external_test.go",
        "package a_test\nimport _ \"example.com/fixture/lib/b\"\n",
    );
    fixture.git(&["init", "-q"]);
    fixture.git(&["add", "."]);
    fixture.git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.com",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "baseline",
    ]);
    fixture.execute().selected(&[APP_A, APP_B]);
    fixture.execute().mode(Mode::Skip);

    fixture.write(
        "lib/a/a.go",
        "package a\nfunc Value() string { return \"a\" } // ignored edit\n",
    );
    let result = fixture.execute();
    result.mode(Mode::Selective);
    result.selected(&[APP_A]);
    assert_eq!(result.envelope.packages, ["example.com/fixture/app/a"]);

    fixture.write(
        "lib/b/b.go",
        "package b\nfunc Value() string { return \"b\" } // edited\n",
    );
    fixture.git(&["add", "lib/b/b.go"]);
    fixture.git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.com",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "dependency change",
    ]);
    let result = fixture.execute();
    result.mode(Mode::Selective);
    result.selected(&[APP_A, APP_B]);
}

#[test]
fn environment_allowlist_and_fresh_requests_control_the_baseline() {
    let mut fixture = Fixture::new();
    fixture.options.environment_allowlist = vec!["APP_ENV".into(), "OTHER".into()];
    fixture.env.insert("APP_ENV".into(), "one".into());
    fixture.env.insert("CI_JOB_ID".into(), "first".into());
    fixture.execute().mode(Mode::Full);
    fixture.env.insert("CI_JOB_ID".into(), "second".into());
    fixture.options.environment_allowlist.reverse();
    fixture.options.environment_allowlist.push("APP_ENV".into());
    fixture.execute().mode(Mode::Skip);
    for fresh in ["1", "true", "YES", "On"] {
        fixture.env.insert("TIA_FRESH".into(), fresh.into());
        let result = fixture.execute();
        result.mode(Mode::Full);
        assert_eq!(result.envelope.plan.reason, "policy requires a full run");
    }
    fixture.env.insert("TIA_FRESH".into(), "no".into());
    fixture
        .options
        .environment
        .insert("TIA_FRESH".into(), "1".into());
    fixture.execute().mode(Mode::Skip);
    fixture.env.insert("APP_ENV".into(), "two".into());
    let result = fixture.execute();
    result.mode(Mode::Full);
    assert_eq!(result.envelope.plan.reason, "execution environment changed");
    fixture.options.environment_fingerprint_suffix = "new lane".into();
    fixture.execute().mode(Mode::Full);
    fixture.env.insert("GOFLAGS".into(), "-p=2 -count=1".into());
    fixture.execute().mode(Mode::Full);

    fixture.options.environment_allowlist.clear();
    fixture.execute().mode(Mode::Full);
    fixture.env.insert("PWD".into(), "/a-volatile-path".into());
    fixture.execute().mode(Mode::Skip);
    fixture.env.insert("CI_JOB_ID".into(), "third".into());
    fixture.execute().mode(Mode::Full);
}

#[test]
fn policy_ignores_paths_and_controls_unknown_changes() {
    let mut fixture = Fixture::new();
    fixture.execute().mode(Mode::Full);
    fixture.write("notes.md", "unknown change");
    fixture.options.on_unknown_change = UnknownChange::Ignore;
    fixture.execute().mode(Mode::Skip);
    fixture.options.on_unknown_change = UnknownChange::Full;
    fixture.options.ignore_changes = vec!["*.md".into()];
    fixture.execute().mode(Mode::Skip);
    fixture.options.ignore_changes.clear();
    let result = fixture.execute();
    result.mode(Mode::Full);
    assert!(result.envelope.plan.reason.contains("notes.md"));
}

#[test]
fn successful_partial_invocations_do_not_create_or_replace_state() {
    let mut fixture = Fixture::new();
    fixture.options.test_arguments = vec!["-run=DoesNotExist".into()];
    fixture.execute().mode(Mode::Full);
    assert!(!fixture.path().join(STATE).exists());

    fixture.options.test_arguments.clear();
    fixture.execute().mode(Mode::Full);
    let before = fixture.state();
    for args in [
        vec!["-count=0"],
        vec!["-list=."],
        vec!["-args", "-test.run=DoesNotExist"],
    ] {
        fixture.options.test_arguments = args.into_iter().map(str::to_owned).collect();
        fixture.options.package_patterns = vec!["./app/a".into()];
        fixture.execute().mode(Mode::Full);
        assert_eq!(fixture.state(), before);
    }
    fixture.options.test_arguments.clear();
    fixture
        .env
        .insert("GOFLAGS".into(), "-p=2 -run=DoesNotExist".into());
    fixture.execute().mode(Mode::Full);
    assert_eq!(fixture.state(), before);
}

#[test]
fn failed_test_and_build_keep_state_and_report_package_outcomes_in_both_formats() {
    let mut fixture = Fixture::new();
    fixture.execute().mode(Mode::Full);
    let before = fixture.state();
    fixture.write(
        "app/a/a_test.go",
        "package a\nimport \"testing\"\nfunc TestValue(t *testing.T) { t.Fatal(\"failure\") }\n",
    );
    let selective = fixture.execute();
    assert_eq!(selective.status, 1);
    assert_eq!(selective.envelope.plan.mode, Mode::Selective);
    selective.selected(&[APP_A]);
    assert_eq!(fixture.state(), before);

    fixture.write(
        "app/b/b_test.go",
        "package b\nimport \"testing\"\nfunc TestValue(t *testing.T) { _ = undefinedName }\n",
    );
    fixture.options.force_full = true;
    for json in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        fixture.options.test_arguments = if json { vec!["-json".into()] } else { vec![] };
        fixture.verification_target(directory.path(), "full");
        let result = fixture.execute();
        assert_eq!(result.status, 1, "{result:?}");
        let recorded = snapshot(directory.path(), "full");
        assert!(!recorded.success);
        assert!(recorded.graph.complete);
        for (id, outcome) in [
            (APP_A, TiaSuiteOutcome::Failed),
            (APP_B, TiaSuiteOutcome::Failed),
            (LIB_A, TiaSuiteOutcome::Passed),
            (LIB_B, TiaSuiteOutcome::Passed),
        ] {
            assert_eq!(recorded.suite_outcomes[id], outcome, "{result:?}");
        }
        assert_eq!(fixture.state(), before);
    }
}

#[test]
fn changes_during_a_successful_run_prevent_promotion_and_make_snapshots_incomplete() {
    let mut fixture = Fixture::new();
    fixture.execute().mode(Mode::Full);
    let before = fixture.state();
    fixture.write("app/a/a_test.go", "package a\nimport (\"os\"; \"testing\")\nfunc TestValue(t *testing.T) { if err := os.WriteFile(\"../../mutation.txt\", []byte(\"changed\"), 0600); err != nil { t.Fatal(err) } }\n");
    fixture.options.test_arguments = vec!["-count=1".into()];
    let first = fixture.execute();
    first.mode(Mode::Full);
    assert!(
        first
            .stderr
            .contains("project files changed during go test"),
        "{first:?}"
    );
    assert_eq!(fixture.state(), before);

    fs::remove_file(fixture.path().join("mutation.txt")).unwrap();
    let evidence = tempfile::tempdir().unwrap();
    fixture.verification_target(evidence.path(), "selective");
    fixture.execute().mode(Mode::Full);
    let recorded = snapshot(evidence.path(), "selective");
    assert!(!recorded.graph.complete);
    assert_eq!(fixture.state(), before);
}

#[test]
fn discovery_failure_runs_go_without_writing_state_and_bad_state_recovers() {
    let mut fixture = Fixture::new();
    fixture.options.package_patterns = vec!["./missing/...".into()];
    let result = fixture.execute();
    assert_eq!(result.envelope.plan.reason, "Go package discovery failed");
    assert!(result
        .stderr
        .contains("discovery failed; running the full Go suite"));
    assert!(!fixture.path().join(STATE).exists());

    fixture.options.package_patterns.clear();
    fixture.write(STATE, r#"{"stateVersion":1,"graph":{},"snapshot":{}}"#);
    let recovered = fixture.execute();
    recovered.mode(Mode::Full);
    assert!(recovered.stderr.contains("ignoring incompatible state"));
    assert_eq!(
        fs::read_dir(fixture.path().join(".tia/go"))
            .unwrap()
            .count(),
        1
    );
    fixture.execute().mode(Mode::Skip);
}

#[test]
fn build_tags_and_embed_files_shape_discovery() {
    let mut fixture = Fixture::new();
    fixture.options.package_patterns = vec!["./app/a".into()];
    fixture.options.test_arguments = vec!["-tags".into(), "featured".into()];
    fixture.write("app/a/extra_test.go", "//go:build featured\n\npackage a\nimport _ \"embed\"\n//go:embed data.txt\nvar data string\n");
    fixture.write("app/a/data.txt", "initial");
    fixture.execute().mode(Mode::Full);
    let graph = fixture.graph();
    assert!(graph
        .observations
        .iter()
        .any(|edge| edge.suite_id == APP_A && edge.source == "app/a/data.txt"));
    fixture.write("app/a/data.txt", "changed");
    let result = fixture.execute();
    result.mode(Mode::Selective);
    result.selected(&[APP_A]);
}

#[test]
fn overlay_files_are_discovered_and_external_replacement_changes_invalidate_state() {
    let mut fixture = Fixture::new();
    let contents = tempfile::tempdir().unwrap();
    let replacement = contents.path().join("overlaid.go");
    fs::write(&replacement, "package a\nconst Overlay = 1\n").unwrap();
    let manifest = serde_json::json!({
        "Replace": { "app/a/virtual.go": replacement }
    });
    fixture.write("overlay.json", &manifest.to_string());
    fixture.options.package_patterns = vec!["./app/a".into()];
    fixture.options.test_arguments = vec!["-overlay=overlay.json".into()];
    fixture.execute().mode(Mode::Full);
    assert!(fixture
        .graph()
        .observations
        .iter()
        .any(|edge| { edge.suite_id == APP_A && edge.source == "app/a/virtual.go" }));
    fixture.execute().mode(Mode::Skip);

    fs::write(replacement, "package a\nconst Overlay = 2\n").unwrap();
    let change = fixture.execute();
    change.mode(Mode::Full);
    assert_eq!(change.envelope.plan.reason, "project structure changed");
}

#[test]
fn a_workspace_uses_the_first_main_module_and_nested_mod_changes_force_full() {
    let mut fixture = Fixture::new();
    fixture.env.insert(
        "GOWORK".into(),
        fixture.path().join("go.work").into_os_string(),
    );
    fixture.write("go.work", "go 1.23.0\nuse (\n.\n./nested\n)\n");
    fixture.write("nested/go.mod", "module example.com/aaa\n\ngo 1.23\n");
    fixture.write("nested/a.go", "package nested\n");
    fixture.options.package_patterns = vec!["./app/...".into(), "./nested/...".into()];
    fixture.execute().mode(Mode::Full);
    assert!(fixture
        .graph()
        .suites
        .iter()
        .all(|suite| suite.project == "example.com/aaa"));
    fixture.execute().mode(Mode::Skip);
    fixture.write(
        "nested/go.mod",
        "module example.com/aaa\n\ngo 1.23\n// nested modification\n",
    );
    let result = fixture.execute();
    result.mode(Mode::Full);
    assert!(
        result.envelope.plan.reason.contains("nested/go.mod"),
        "{result:?}"
    );
}

#[cfg(unix)]
#[test]
fn symlinked_package_directories_outside_root_do_not_become_suites() {
    let mut fixture = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("x.go"), "package x\n").unwrap();
    std::os::unix::fs::symlink(outside.path(), fixture.path().join("alias")).unwrap();
    fixture.options.package_patterns = vec!["./app/...".into(), "./alias".into()];
    let result = fixture.execute();
    result.mode(Mode::Full);
    result.selected(&[APP_A, APP_B]);
    assert!(!fixture.path().join(STATE).exists());
    fixture.options.cache_directory = "alias/cache".into();
    let error = run(
        &fixture.options,
        &fixture.env,
        &mut Vec::new(),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert!(error
        .to_string()
        .contains("cache directory escapes project"));
}

#[test]
fn differential_verification_compares_a_selective_plan_with_a_fresh_full_run() {
    let mut fixture = Fixture::new();
    fixture.options.package_patterns = vec!["./app/...".into()];
    fixture.execute().mode(Mode::Full);
    let before = fixture.state();
    fixture.write(
        "lib/a/a.go",
        "package a\nfunc Value() string { return \"a\" } // changed\n",
    );

    let receipt = verify_with(
        &TiaVerificationOptions {
            command: "tiacore".into(),
            arguments: Some(vec!["go".into()]),
            cwd: Some(fixture.path().to_str().unwrap().into()),
            artifacts_directory: Some("evidence".into()),
            keep_artifacts: Some(true),
            environment: None,
            output: None,
        },
        |phase| {
            let mut env = fixture.env.clone();
            for (name, value) in &phase.environment {
                match value {
                    Some(value) => {
                        env.insert(name.into(), value.clone());
                    }
                    None => {
                        env.remove(&OsString::from(name));
                    }
                }
            }
            run(&fixture.options, &env, &mut Vec::new(), &mut Vec::new())
        },
    )
    .unwrap();
    assert!(receipt.success && receipt.verified, "{receipt:#?}");
    assert_eq!(receipt.performance.selective_executed_tests, 1);
    assert_eq!(receipt.performance.full_executed_tests, 2);
    let selection = receipt.runners[0].selection.as_ref().unwrap();
    assert_eq!(selection.expected_test_ids, [APP_A]);
    assert_eq!(selection.executed_test_ids, [APP_A]);
    assert_eq!(fixture.state(), before);
}
