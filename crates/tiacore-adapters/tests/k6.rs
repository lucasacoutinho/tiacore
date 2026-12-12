use std::{fs, path::Path, thread};

use tiacore_adapters::{
    k6::{create_graph, discover, plan, run, Options},
    RunOptions,
};
use tiacore_assurance::verify::{verify, TiaVerificationOptions};
use tiacore_engine::plan::protocol::UnknownChange;
use tiacore_wire::protocol::{TiaImpactGraph, TiaImpactPlanMode as Mode};

const STATE: &str = ".tia/k6/state.json";
const GRAPH: &str = ".tia/k6/graph.json";
const BASELINE: &str = "k6:app:k6/profiles/baseline.js";
const SMOKE: &str = "k6:app:k6/profiles/smoke.js";

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn options(root: &Path) -> Options {
    Options {
        common: RunOptions {
            root: root.into(),
            project: "app".into(),
            command: Some("sh".into()),
            command_arguments: Some(vec!["fake-k6.sh".into()]),
            ..RunOptions::default()
        },
        ..Options::default()
    }
}

fn project() -> (tempfile::TempDir, Options) {
    let root = tempfile::tempdir().unwrap();
    for file in [
        "fake-k6.sh",
        "k6/profiles/baseline.js",
        "k6/profiles/smoke.js",
        "k6/shared/http.js",
        "k6/shared/member.js",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/k6-project")
            .join(file);
        write(root.path(), file, &fs::read_to_string(path).unwrap());
    }
    let options = options(root.path());
    (root, options)
}

#[test]
fn auto_baseline_and_explicit_policy_respect_shared_and_private_imports() {
    let (root, mut options) = project();
    let first = run(&options).unwrap();
    assert!(first.success);
    assert_eq!(first.plan.mode, Mode::Full);
    assert_eq!(first.plan.resource_locks, ["performance-host"]);
    assert_eq!(first.executions.len(), 2);
    assert_eq!(run(&options).unwrap().plan.mode, Mode::Skip);
    write(
        root.path(),
        "k6/shared/member.js",
        "export const member = 42",
    );
    let next = run(&options).unwrap();
    assert_eq!(next.plan.mode, Mode::Selective);
    assert_eq!(next.plan.selected, [BASELINE]);
    write(root.path(), "k6/shared/http.js", "export const health = 42");
    assert_eq!(run(&options).unwrap().plan.selected, [BASELINE, SMOKE]);
    options.common.graph = Some(create_graph(&options).unwrap());
    options.common.changes = Some(vec!["src/app.ts".into()]);
    assert_eq!(plan(&options).unwrap().mode, Mode::Full);
    options.common.on_unknown_change = UnknownChange::Ignore;
    assert_eq!(plan(&options).unwrap().mode, Mode::Skip);
    options.common.environment_fingerprint = "different".into();
    assert_eq!(
        plan(&options).unwrap().reason,
        "execution environment changed"
    );
}

#[test]
fn ignored_local_modules_still_participate_in_automatic_changes() {
    let (root, options) = project();
    write(root.path(), ".gitignore", "k6/shared/\n");
    assert!(run(&options).unwrap().success);
    assert_eq!(plan(&options).unwrap().mode, Mode::Skip);
    write(
        root.path(),
        "k6/shared/member.js",
        "export const member = 2",
    );
    assert_eq!(plan(&options).unwrap().selected, [BASELINE]);
}

#[test]
fn profile_roots_are_shallow_and_sorted_by_utf16() {
    let (root, mut options) = project();
    options.profiles = "profiles".into();
    assert!(discover(&options).unwrap().is_empty());
    for name in [
        "x.d.ts",
        "smoke.test.js",
        "smoke.js",
        ".dot.js",
        "nested/run.js",
        "ignored.txt",
        "a.mjs",
        "\u{10000}.ts",
        "\u{e000}.js",
    ] {
        write(root.path(), &format!("profiles/{name}"), "");
    }
    let suites = discover(&options).unwrap();
    assert_eq!(
        suites
            .iter()
            .map(|s| s.profile.as_str())
            .collect::<Vec<_>>(),
        ["a", "smoke", "smoke.test", "x.d", "\u{10000}", "\u{e000}"]
    );
}

#[test]
fn transitive_import_cycles_probe_extensions_and_ignore_remote_missing_and_index_files() {
    let (root, options) = project();
    write(root.path(), "k6/profiles/smoke.js",
        "import 'k6/http'\nimport 'https://example.invalid/a.js'\nimport '../lib/mod'\nimport '../lib/nested'\nimport './missing.js'");
    write(root.path(), "k6/lib/mod.mjs", "export * from './cycle.ts'");
    write(root.path(), "k6/lib/mod.ts", "import {");
    write(root.path(), "k6/lib/nested/index.js", "import {");
    write(root.path(), "k6/lib/cycle.ts", "import './mod.mjs'");
    let graph = create_graph(&options).unwrap();
    assert_eq!(
        graph
            .observations
            .iter()
            .filter(|o| o.suite_id == SMOKE)
            .map(|o| o.source.as_str())
            .collect::<Vec<_>>(),
        ["k6/lib/cycle.ts", "k6/lib/mod.mjs", "k6/profiles/smoke.js"]
    );
    assert!(run(&options).unwrap().success);
    write(
        root.path(),
        "k6/lib/cycle.ts",
        "import './mod.mjs'\nexport const a = 1",
    );
    assert_eq!(plan(&options).unwrap().selected, [SMOKE]);
}

#[test]
fn type_only_imports_and_exports_comments_and_nonliteral_imports_do_not_create_edges() {
    let (root, options) = project();
    write(
        root.path(),
        "k6/profiles/typed.ts",
        r#"
        import type { T } from '../lib/types.ts'
        export type { U } from '../lib/more.ts'
        export type * from '../lib/types.ts'
        import { type T as X } from '../lib/types.ts'
        import { type U, value } from '../lib/value.ts'
        export * from '../lib/star.ts'
        // import '../lib/types.ts'
        /* export * from '../lib/types.ts' */
        const noise = "import '../lib/types.ts'"
        const re = /import "bad"/g
        const lazy = import('../lib/lazy.ts')
        const dynamic = import(name)
        const glob = import(`../lib/${name}.ts`)
        const text = `${import('../lib/nested.ts')}`
        void [value, lazy, dynamic, glob, import.meta.url]
    "#,
    );
    for name in ["types", "more", "value", "lazy", "star", "nested"] {
        write(
            root.path(),
            &format!("k6/lib/{name}.ts"),
            "export const v = 1",
        );
    }
    let graph = create_graph(&options).unwrap();
    let files = graph
        .observations
        .iter()
        .filter(|o| o.suite_id.ends_with("/typed.ts"))
        .map(|o| o.source.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        files,
        [
            "k6/lib/lazy.ts",
            "k6/lib/nested.ts",
            "k6/lib/star.ts",
            "k6/lib/value.ts",
            "k6/profiles/typed.ts"
        ]
    );
}

#[test]
fn unlexable_profile_or_import_forces_full_now_and_after_repair() {
    let (root, mut options) = project();
    options.common.changes = Some(vec![]);
    assert!(run(&options).unwrap().success);
    for (file, broken) in [
        ("k6/profiles/baseline.js", "import { from './x.js'"),
        ("k6/shared/http.js", "const x = 'unterminated"),
        ("k6/shared/member.js", "/* open"),
        ("k6/shared/member.js", "const re = /unterminated"),
        ("k6/shared/http.js", "import { a } from"),
    ] {
        let original = fs::read_to_string(root.path().join(file)).unwrap();
        write(root.path(), file, broken);
        assert!(create_graph(&options)
            .unwrap_err()
            .to_string()
            .contains("Parse error"));
        let result = run(&options).unwrap();
        assert!(result.success);
        assert_eq!(result.plan.mode, Mode::Full);
        assert!(result.plan.reason.contains(file));
        assert_eq!(
            result.plan.reasons[SMOKE],
            std::slice::from_ref(&result.plan.reason)
        );
        assert_eq!(result.executions.len(), 2);
        let graph: TiaImpactGraph =
            serde_json::from_slice(&fs::read(root.path().join(GRAPH)).unwrap()).unwrap();
        assert!(!graph.complete);
        write(root.path(), file, &original);
        let repaired = run(&options).unwrap();
        assert_eq!(repaired.plan.mode, Mode::Full);
        assert!(repaired.plan.reason.contains("incomplete"));
        assert_eq!(plan(&options).unwrap().mode, Mode::Skip);
    }
}

#[test]
fn byte_order_mark_keeps_the_first_import_and_invalid_encoding_fails_closed() {
    let (root, options) = project();
    write(
        root.path(),
        "k6/profiles/smoke.js",
        "\u{feff}import '../shared/member.js'",
    );
    let graph = create_graph(&options).unwrap();
    assert!(graph
        .observations
        .iter()
        .any(|edge| edge.suite_id == SMOKE && edge.source == "k6/shared/member.js"));
    assert!(run(&options).unwrap().success);
    fs::write(root.path().join("k6/shared/member.js"), [0xff]).unwrap();
    let result = run(&options).unwrap();
    assert_eq!(result.plan.mode, Mode::Full);
    assert!(result.plan.reason.contains("k6/shared/member.js"));
}

#[test]
fn existing_import_outside_project_is_rejected() {
    let (root, mut options) = project();
    write(
        root.path(),
        "project/k6/profiles/test.js",
        "import '../../../outside.js'",
    );
    write(root.path(), "outside.js", "");
    options.common.root = root.path().join("project");
    assert!(run(&options)
        .unwrap_err()
        .to_string()
        .contains("project-relative"));
    assert!(!options.common.root.join(STATE).exists());
}

#[test]
fn policy_counts_each_requested_name_and_never_expands_an_authorized_lane() {
    let (root, mut options) = project();
    write(root.path(), "k6/profiles/smoke.ts", "");
    for names in [vec!["smoke", "missing"], vec!["missing"], vec!["smoke"]] {
        options.allowed_profiles = Some(names.into_iter().map(str::to_owned).collect());
        assert!(run(&options)
            .unwrap_err()
            .to_string()
            .contains("unknown or duplicate profile"));
    }
    assert!(!root.path().join(".tia/k6.log").exists());
    options.allowed_profiles = Some(Vec::new());
    assert!(plan(&options).unwrap().selected.is_empty());
    options.allowed_profiles = Some(vec!["baseline".into(), "baseline".into()]);
    options.common.force_full = true;
    write(root.path(), "k6/profiles/smoke.ts", "import {");
    let result = run(&options).unwrap();
    assert_eq!(result.plan.selected, [BASELINE]);
    assert_eq!(result.executions.len(), 1);
    assert!(result.plan.reason.contains("smoke.ts"));
}

#[test]
fn restricted_runs_record_all_profiles_but_cannot_advance_a_wider_automatic_lane() {
    let (root, mut options) = project();
    options.allowed_profiles = Some(vec!["smoke".into()]);
    let first = run(&options).unwrap();
    assert_eq!(first.plan.selected, [SMOKE]);
    let state: serde_json::Value =
        serde_json::from_slice(&fs::read(root.path().join(STATE)).unwrap()).unwrap();
    assert_eq!(state["graph"]["suites"].as_array().unwrap().len(), 2);
    assert_eq!(plan(&options).unwrap().mode, Mode::Skip);
    options.allowed_profiles = None;
    assert_eq!(plan(&options).unwrap().mode, Mode::Full);
}

#[test]
fn all_selected_profiles_run_after_a_failure_and_state_is_unchanged() {
    let (root, mut options) = project();
    options.max_concurrency = 8;
    assert!(run(&options).unwrap().success);
    let prior = fs::read(root.path().join(STATE)).unwrap();
    write(root.path(), "k6/shared/http.js", "export const health = 0");
    options
        .common
        .environment
        .insert("FAIL_FILE".into(), "baseline.js".into());
    let result = run(&options).unwrap();
    assert!(!result.success);
    assert_eq!(result.status, 7);
    assert_eq!(result.executions.len(), 2);
    assert_eq!(result.executions[1].status, 0);
    assert_eq!(fs::read(root.path().join(STATE)).unwrap(), prior);
    assert_eq!(plan(&options).unwrap().selected, [BASELINE, SMOKE]);
}

#[test]
fn invalid_concurrency_and_spawn_failure_do_not_promote() {
    let (root, mut options) = project();
    options.max_concurrency = 0;
    assert!(run(&options)
        .unwrap_err()
        .to_string()
        .contains("positive integer"));
    options.max_concurrency = 1;
    options.common.command = Some("tiacore-nonexistent-k6".into());
    assert!(run(&options).is_err());
    assert!(!root.path().join(".tia/k6.log").exists());
    assert!(!root.path().join(STATE).exists());
}

#[test]
fn graph_promotion_is_atomic_under_contention_and_cleans_up_failed_writes() {
    let (root, mut options) = project();
    options.common.changes = Some(vec![]);
    write(root.path(), GRAPH, "{broken");
    assert_eq!(run(&options).unwrap().plan.mode, Mode::Full);
    let graph = root.path().join(GRAPH);
    let directory = graph.parent().unwrap();
    thread::scope(|scope| {
        for _ in 0..12 {
            scope.spawn(|| assert_eq!(run(&options).unwrap().plan.mode, Mode::Skip));
        }
    });
    let recorded: TiaImpactGraph = serde_json::from_slice(&fs::read(&graph).unwrap()).unwrap();
    assert_eq!(recorded, create_graph(&options).unwrap());
    assert_eq!(fs::read_dir(directory).unwrap().count(), 1);
    fs::remove_file(&graph).unwrap();
    fs::create_dir(&graph).unwrap();
    options.common.graph = Some(recorded);
    assert!(run(&options).is_err());
    assert_eq!(fs::read_dir(directory).unwrap().count(), 1);
}

#[test]
fn differential_verification() {
    // The verifier launches this exact test twice, each time in the fixture's root.
    if std::env::var_os("TIACORE_TEST_K6_PHASE").is_some() {
        assert!(run(&options(Path::new("."))).unwrap().success);
        return;
    }
    let (root, options) = project();
    assert_eq!(run(&options).unwrap().plan.mode, Mode::Full);
    let state = root.path().join(STATE);
    let before = fs::read(&state).unwrap();
    write(
        root.path(),
        "k6/shared/member.js",
        "export const member = 1",
    );
    let receipt = verify(&TiaVerificationOptions {
        command: std::env::current_exe().unwrap().to_str().unwrap().into(),
        arguments: Some(vec!["--exact".into(), "differential_verification".into()]),
        cwd: Some(root.path().to_str().unwrap().into()),
        environment: Some([("TIACORE_TEST_K6_PHASE".into(), Some("1".into()))].into()),
        artifacts_directory: None,
        keep_artifacts: None,
        output: None,
    })
    .unwrap();
    assert!(receipt.verified && receipt.success, "{receipt:#?}");
    assert_eq!(receipt.performance.selective_executed_tests, 1);
    assert_eq!(receipt.performance.full_executed_tests, 2);
    assert_eq!(fs::read(state).unwrap(), before);
}
