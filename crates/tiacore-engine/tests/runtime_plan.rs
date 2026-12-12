use tiacore_engine::{
    explain::format_run_plan_details,
    plan::runtime::{plan_runtime, RuntimePlanInput, RuntimePlanOptions},
    replay::{replayed_results, ReplaySelection},
};
use tiacore_store::update::empty_graph;
use tiacore_wire::{
    runtime_graph::{
        BaselineSource, CachedTestResult, CachedTestState, TestEdgeRecord, TiaRuntimeGraph,
    },
    verification::{RunMode, RunPlanBaseline, RunPlanBaselineOrigin, RunPlanDecision},
};

fn graph() -> TiaRuntimeGraph {
    let mut graph = empty_graph();
    graph.complete = true;
    graph.coverage_complete = true;
    graph.fingerprint = "project".into();
    for id in ["a", "b", "c"] {
        let file = format!("test/{id}.test.ts");
        let files = vec![file.clone(), format!("src/{id}.ts")];
        graph.edges.insert(file.clone(), files.clone());
        graph.test_edges.insert(
            id.to_owned(),
            TestEdgeRecord {
                file: file.clone(),
                files,
            },
        );
        graph.results.insert(
            id.to_owned(),
            CachedTestResult {
                duration: None,
                file,
                full_name: format!("Suite {id}"),
                id: id.to_owned(),
                state: CachedTestState::Passed,
            },
        );
    }
    graph
}

fn baseline() -> RunPlanBaseline {
    RunPlanBaseline {
        artifact_id: None,
        origin: RunPlanBaselineOrigin::Local,
        provider: None,
        reason: "local graph loaded".into(),
        sha: Some("1234567890abcdef".into()),
        source: Some(BaselineSource::Git),
    }
}

#[test]
fn runtime_admission_fails_closed_in_scalar_order() {
    let baseline = baseline();
    let valid = graph();
    let mut incomplete = valid.clone();
    incomplete.complete = false;
    let mut no_coverage = valid.clone();
    no_coverage.coverage_complete = false;
    let default = RuntimePlanOptions::default();
    let fresh = RuntimePlanOptions {
        fresh: true,
        ..RuntimePlanOptions::default()
    };
    let input = |graph, options, fingerprint, environment_matches| RuntimePlanInput {
        baseline: &baseline,
        coverage_requested: true,
        environment_matches,
        fingerprint,
        graph,
        options,
        test_files: None,
    };
    for (input, changes, reason) in [
        (
            input(None, &fresh, "other", false),
            None,
            "fresh graph requested",
        ),
        (
            input(None, &default, "other", false),
            None,
            "no compatible graph found",
        ),
        (
            input(Some(&incomplete), &default, "other", false),
            None,
            "the previous graph is incomplete",
        ),
        (
            input(Some(&no_coverage), &default, "other", false),
            None,
            "the cached coverage graph is incomplete",
        ),
        (
            input(Some(&valid), &default, "other", false),
            None,
            "project structure changed",
        ),
        (
            input(Some(&valid), &default, "project", false),
            None,
            "execution environment changed",
        ),
        (
            input(Some(&valid), &default, "project", true),
            None,
            "the recorded commit is unavailable",
        ),
    ] {
        let result = plan_runtime(&input, changes, |_| {
            panic!("gate must precede filesystem checks")
        });
        assert_eq!(result.mode, RunMode::Record);
        assert_eq!(result.reason, reason);
        assert!(result.changed_files.is_empty());
    }
}

#[test]
fn runtime_selects_exact_residue_failed_and_direct_tests() {
    let mut graph = graph();
    graph.results.get_mut("b").unwrap().state = CachedTestState::Failed;
    graph
        .edges
        .get_mut("test/c.test.ts")
        .unwrap()
        .push("src/residue.ts".into());
    let baseline = baseline();
    let options = RuntimePlanOptions {
        ignore_changes: vec!["**/*.md".into()],
        ..RuntimePlanOptions::default()
    };
    let input = RuntimePlanInput {
        baseline: &baseline,
        coverage_requested: false,
        environment_matches: true,
        fingerprint: "project",
        graph: Some(&graph),
        options: &options,
        test_files: None,
    };
    let changes = [
        "src/a.ts",
        "src/residue.ts",
        "notes/ignored.md",
        "test/new.spec.ts",
    ]
    .map(str::to_owned);
    let result = plan_runtime(&input, Some(&changes), |_| true);
    assert_eq!(result.mode, RunMode::Replay);
    assert_eq!(result.affected_test_ids, ["a", "b"]);
    assert_eq!(
        result.affected_tests,
        [
            "test/a.test.ts",
            "test/b.test.ts",
            "test/c.test.ts",
            "test/new.spec.ts"
        ]
    );
    assert_eq!(
        result.whole_test_files,
        ["test/c.test.ts", "test/new.spec.ts"]
    );
    assert_eq!(
        result.reason,
        "2 affected test cases in 4 test files; 2 whole-file fallbacks"
    );
    assert_eq!(result.replayed_tests, 0);
    assert_eq!(
        result.decisions[1],
        RunPlanDecision::TestCase {
            file: "test/b.test.ts".into(),
            id: "b".into(),
            reasons: vec!["previous test failed: Suite b".into()]
        }
    );
    assert_eq!(
        result.decisions[2],
        RunPlanDecision::TestFile {
            file: "test/c.test.ts".into(),
            reasons: vec![
                "observed dependency changed: src/residue.ts".into(),
                "test-level dependency metadata is incomplete for change: src/residue.ts".into()
            ]
        }
    );
    assert_eq!(
        format_run_plan_details(&result, 1),
        [
            "TIA baseline: local git graph at 1234567890ab (local graph loaded).",
            "TIA selected test/a.test.ts#a: observed dependency changed: src/a.ts.",
            "TIA selection: 3 additional decisions omitted.",
        ]
    );
    let replay = ReplaySelection::new(&result.affected_test_ids, &result.whole_test_files);
    assert!(graph
        .results
        .values()
        .all(|test| replay.must_run(test) && !replay.replayable(test)));
}

#[test]
fn runtime_preserves_change_order_for_trips_and_excludes_deleted_tests_from_replay() {
    let graph = graph();
    let baseline = baseline();
    let options = RuntimePlanOptions::default();
    let input = RuntimePlanInput {
        baseline: &baseline,
        coverage_requested: false,
        environment_matches: true,
        fingerprint: "project",
        graph: Some(&graph),
        options: &options,
        test_files: None,
    };
    for (file, reason) in [
        (
            "../package.json",
            "structural file changed: ../package.json",
        ),
        (
            "unknown.ts",
            "changed file is unknown to the graph: unknown.ts",
        ),
    ] {
        let changes = [file.into(), "yarn.lock".into()];
        let result = plan_runtime(&input, Some(&changes), |_| true);
        assert_eq!(result.reason, reason);
        assert_eq!(result.changed_files, changes);
    }
    let result = plan_runtime(&input, Some(&["src/b.ts".into()]), |file| {
        file != "test/b.test.ts"
    });
    assert!(result.affected_tests.is_empty());
    assert_eq!(result.replayed_tests, 2);
    assert_eq!(
        replayed_results(&result)
            .iter()
            .map(|result| result.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "c"]
    );
}

#[test]
fn runtime_puts_module_failures_and_inexact_files_in_whole_file_selection() {
    let mut graph = graph();
    graph.test_edges.remove("a");
    graph.results.get_mut("a").unwrap().state = CachedTestState::Failed;
    graph.results.insert(
        "module:test/b.test.ts".into(),
        CachedTestResult {
            duration: None,
            file: "test/b.test.ts".into(),
            full_name: "module failed".into(),
            id: "module:test/b.test.ts".into(),
            state: CachedTestState::Failed,
        },
    );
    let baseline = baseline();
    let options = RuntimePlanOptions::default();
    let input = RuntimePlanInput {
        baseline: &baseline,
        coverage_requested: false,
        environment_matches: true,
        fingerprint: "project",
        graph: Some(&graph),
        options: &options,
        test_files: None,
    };
    let plan = plan_runtime(&input, Some(&[]), |_| true);
    assert_eq!(plan.whole_test_files, ["test/a.test.ts", "test/b.test.ts"]);
    assert!(plan.affected_test_ids.is_empty());
    assert_eq!(plan.replayed_tests, 1);
}
