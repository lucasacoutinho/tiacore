use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

use ephyra::{gens, Gen, GenExt};
use serde_json::{json, Value};
use tiacore_assurance::{
    certify::certify_adapter_receipt,
    verify::{
        compare::compare_verification_snapshots, protocol_compare::compare_protocol_snapshots,
    },
    workspace::{TiaWorkspaceLane, TiaWorkspaceOptions, TiaWorkspaceRunner},
};
use tiacore_wire::{
    conformance::{
        TiaAdapterCapabilityLevel as Level, TiaAdapterFeature as Feature,
        TiaAdapterSelectionGranularity as Granularity, TIA_ADAPTER_CONFORMANCE_SCENARIOS,
    },
    protocol::{
        EdgeConfidence, EdgeKind, TiaDependencyObservation, TiaImpactGraph, TiaImpactPlan,
        TiaImpactPlanMode, TiaSuiteDescriptor, TIA_PROTOCOL_VERSION,
    },
    runtime_graph::{
        Baseline, CachedTestResult, CachedTestState, TestEdgeRecord, TiaRuntimeGraph,
        GRAPH_SCHEMA_VERSION,
    },
    verification::{
        ProtocolSnapshotKind, RunMode, RunPlanBaseline, RunPlanBaselineOrigin,
        TiaProtocolVerificationSnapshot, TiaReplayRunEvent, TiaSuiteOutcome,
        TiaVerificationIssueCode, TiaVerificationPhase, TiaVerificationRunnerResult,
        TiaVerificationSnapshot, TIA_VERIFICATION_SNAPSHOT_VERSION,
    },
    TiaError,
};

const TIMESTAMP: &str = "2026-07-31T00:00:00.000Z";
const SHARED_SOURCE: &str = "src/shared.ts";

#[derive(Clone, Debug)]
struct Case {
    id: String,
    file: String,
    source: String,
    failed: bool,
    selected: bool,
    cached_failure: bool,
}

#[ephyra::generator]
fn comparison_cases() -> impl Gen<Value = Vec<Case>> {
    gens::vec((gens::bool(), gens::bool(), gens::bool()))
        .len(0..=10)
        .map(|rows| {
            rows.into_iter()
                .enumerate()
                .map(|(index, (failed, selected, cached_failure))| {
                    let prefix = ["case", "\u{e000}", "\u{10000}"][index % 3];
                    Case {
                        id: format!("{prefix}-{index}"),
                        file: format!("test/case-{index}.ts"),
                        source: format!("src/case-{index}.ts"),
                        failed,
                        selected,
                        cached_failure,
                    }
                })
                .collect()
        })
}

fn runtime_snapshot(cases: &[Case], full: bool) -> TiaVerificationSnapshot {
    let dependencies = |case: &Case| vec![case.source.clone(), SHARED_SOURCE.into()];
    let results: BTreeMap<_, _> = cases
        .iter()
        .map(|case| {
            let failed = case.failed && (full || case.selected || case.cached_failure);
            (
                case.id.clone(),
                CachedTestResult {
                    duration: None,
                    file: case.file.clone(),
                    full_name: case.id.clone(),
                    id: case.id.clone(),
                    state: if failed {
                        CachedTestState::Failed
                    } else {
                        CachedTestState::Passed
                    },
                },
            )
        })
        .collect();
    let success = results
        .values()
        .all(|result| result.state != CachedTestState::Failed);
    TiaVerificationSnapshot {
        baseline: None,
        executed_test_ids: ids_matching(cases, |case| full || case.selected),
        generated_at: TIMESTAMP.into(),
        graph: TiaRuntimeGraph {
            baseline: Baseline {
                sha: "head".into(),
                source: None,
                working_tree: BTreeMap::new(),
            },
            collection_coverage: BTreeMap::new(),
            collection_files: BTreeMap::new(),
            complete: true,
            coverage_complete: false,
            coverage_maps: BTreeMap::new(),
            edges: cases
                .iter()
                .map(|case| (case.file.clone(), dependencies(case)))
                .collect(),
            fingerprint: "assurance".into(),
            partition: None,
            results,
            schema: GRAPH_SCHEMA_VERSION,
            test_coverage: BTreeMap::new(),
            test_edges: cases
                .iter()
                .map(|case| {
                    (
                        case.id.clone(),
                        TestEdgeRecord {
                            file: case.file.clone(),
                            files: dependencies(case),
                        },
                    )
                })
                .collect(),
            updated_at: TIMESTAMP.into(),
        },
        kind: None,
        phase: phase(full),
        plan: TiaReplayRunEvent {
            affected_test_ids: ids_matching(cases, |case| !full && case.selected),
            affected_tests: Vec::new(),
            baseline: RunPlanBaseline {
                artifact_id: None,
                origin: RunPlanBaselineOrigin::Local,
                provider: None,
                reason: "verification".into(),
                sha: None,
                source: None,
            },
            changed_files: changed_files(cases, full),
            decisions: Vec::new(),
            mode: if full {
                RunMode::Record
            } else {
                RunMode::Replay
            },
            reason: "verification".into(),
            replayed_tests: cases.iter().filter(|case| !full && !case.selected).count() as u64,
            whole_test_files: Vec::new(),
        },
        runner: "vitest:assurance".into(),
        schema: TIA_VERIFICATION_SNAPSHOT_VERSION,
        success,
    }
}

fn ids_matching(cases: &[Case], keep: impl Fn(&Case) -> bool) -> Vec<String> {
    cases
        .iter()
        .filter(|case| keep(case))
        .map(|case| case.id.clone())
        .collect()
}

fn changed_files(cases: &[Case], full: bool) -> Vec<String> {
    cases
        .iter()
        .filter(|case| !full && case.selected)
        .map(|case| case.source.clone())
        .collect()
}

fn phase(full: bool) -> TiaVerificationPhase {
    if full {
        TiaVerificationPhase::Full
    } else {
        TiaVerificationPhase::Selective
    }
}

fn protocol_snapshot(cases: &[Case], full: bool) -> TiaProtocolVerificationSnapshot {
    let executed_test_ids = ids_matching(cases, |case| full || case.selected);
    let suite_outcomes: BTreeMap<_, _> = cases
        .iter()
        .filter(|case| full || case.selected)
        .map(|case| {
            let outcome = if case.failed {
                TiaSuiteOutcome::Failed
            } else {
                TiaSuiteOutcome::Passed
            };
            (case.id.clone(), outcome)
        })
        .collect();
    let success = suite_outcomes
        .values()
        .all(|outcome| *outcome != TiaSuiteOutcome::Failed);
    TiaProtocolVerificationSnapshot {
        executed_test_ids: executed_test_ids.clone(),
        generated_at: TIMESTAMP.into(),
        graph: TiaImpactGraph {
            complete: true,
            environment_fingerprint: "environment".into(),
            fingerprint: "assurance".into(),
            invalidators: None,
            known_sources: None,
            observations: cases
                .iter()
                .flat_map(|case| {
                    [case.source.as_str(), SHARED_SOURCE].map(|source| TiaDependencyObservation {
                        confidence: EdgeConfidence::Exact,
                        kind: EdgeKind::Import,
                        source: source.into(),
                        suite_id: case.id.clone(),
                    })
                })
                .collect(),
            protocol_version: TIA_PROTOCOL_VERSION,
            suites: cases
                .iter()
                .map(|case| TiaSuiteDescriptor {
                    adapter: "custom".into(),
                    depends_on: None,
                    file: case.file.clone(),
                    id: case.id.clone(),
                    project: "assurance".into(),
                    resource_locks: None,
                    tags: None,
                })
                .collect(),
        },
        kind: ProtocolSnapshotKind::Protocol,
        phase: phase(full),
        plan: TiaImpactPlan {
            cached: ids_matching(cases, |case| !full && !case.selected),
            changed_files: changed_files(cases, full),
            mode: if full {
                TiaImpactPlanMode::Full
            } else if executed_test_ids.is_empty() {
                TiaImpactPlanMode::Skip
            } else {
                TiaImpactPlanMode::Selective
            },
            protocol_version: TIA_PROTOCOL_VERSION,
            reason: "verification".into(),
            reasons: BTreeMap::new(),
            resource_locks: Vec::new(),
            selected: executed_test_ids,
        },
        runner: "custom:assurance".into(),
        schema: TIA_VERIFICATION_SNAPSHOT_VERSION,
        suite_outcomes,
        success,
    }
}

fn assert_missed_failures(cases: &[Case], result: &TiaVerificationRunnerResult) {
    let mut expected = ids_matching(cases, |case| case.failed && !case.selected);
    expected.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    assert_eq!(result.verified, expected.is_empty(), "{result:?}");
    let diagnostic = result
        .issues
        .iter()
        .find(|issue| issue.code == TiaVerificationIssueCode::OutcomeMismatch)
        .map(|issue| issue.message.as_str());
    let missed_failures = format!("selective phase missed failures: {}", expected.join(", "));
    assert_eq!(
        diagnostic,
        (!expected.is_empty()).then_some(missed_failures.as_str()),
        "{result:?}"
    );
}

#[ephyra::test(config = crate::coverage_for("tiacore_assurance"), gen = comparison_cases())]
fn runtime_verdict_identifies_every_omitted_failure(cases: Vec<Case>) {
    let selected = runtime_snapshot(&cases, false);
    let full = runtime_snapshot(&cases, true);
    assert_missed_failures(&cases, &compare_verification_snapshots(&selected, &full));
}

#[ephyra::test(config = crate::coverage_for("tiacore_assurance"), gen = comparison_cases())]
fn protocol_verdict_identifies_every_omitted_failure(cases: Vec<Case>) {
    let selected = protocol_snapshot(&cases, false);
    let full = protocol_snapshot(&cases, true);
    assert_missed_failures(&cases, &compare_protocol_snapshots(&selected, &full));
}

fn permute<T>(items: &mut [T], offset: u8) {
    if !items.is_empty() {
        items.reverse();
        items.rotate_left(usize::from(offset) % items.len());
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_assurance"))]
fn runtime_comparison_is_invariant_under_permutation(
    #[ephyra(gen = comparison_cases())] cases: Vec<Case>,
    offset: u8,
) {
    let mut selected = runtime_snapshot(&cases, false);
    let mut full = runtime_snapshot(&cases, true);
    let expected = compare_verification_snapshots(&selected, &full);
    for snapshot in [&mut selected, &mut full] {
        permute(&mut snapshot.executed_test_ids, offset);
        permute(&mut snapshot.plan.changed_files, offset);
        permute(&mut snapshot.plan.affected_test_ids, offset);
    }
    for files in selected.graph.edges.values_mut() {
        files.reverse();
    }
    for edge in selected.graph.test_edges.values_mut() {
        edge.files.reverse();
    }
    assert_eq!(compare_verification_snapshots(&selected, &full), expected);
}

#[ephyra::test(config = crate::coverage_for("tiacore_assurance"))]
fn protocol_comparison_is_invariant_under_permutation(
    #[ephyra(gen = comparison_cases())] cases: Vec<Case>,
    offset: u8,
) {
    let mut selected = protocol_snapshot(&cases, false);
    let mut full = protocol_snapshot(&cases, true);
    for snapshot in [&mut selected, &mut full] {
        for (index, suite) in snapshot.graph.suites.iter_mut().enumerate().skip(2) {
            suite.depends_on = Some(vec![cases[0].id.clone(), cases[index - 1].id.clone()]);
        }
    }
    let expected = compare_protocol_snapshots(&selected, &full);
    for snapshot in [&mut selected, &mut full] {
        permute(&mut snapshot.executed_test_ids, offset);
        permute(&mut snapshot.plan.cached, offset);
        permute(&mut snapshot.plan.changed_files, offset);
        permute(&mut snapshot.plan.selected, offset);
    }
    permute(&mut selected.graph.suites, offset);
    permute(&mut full.graph.observations, offset.wrapping_add(1));
    for suite in &mut full.graph.suites {
        if let Some(dependencies) = &mut suite.depends_on {
            dependencies.reverse();
        }
    }
    assert_eq!(compare_protocol_snapshots(&selected, &full), expected);
}

#[ephyra::generator]
fn workspace_edges() -> impl Gen<Value = Vec<u16>> {
    gens::vec(gens::int(..)).len(0..=12)
}

fn workspace_lanes(edges: &[u16]) -> Vec<TiaWorkspaceLane> {
    let id = |index: usize| {
        let prefix = ["lane", "\u{e000}", "\u{10000}"][index % 3];
        format!("{prefix}-{index}")
    };
    edges
        .iter()
        .enumerate()
        .map(|(index, mask)| TiaWorkspaceLane {
            id: id(index),
            command: "unused".into(),
            depends_on: (0..index)
                .filter(|dependency| mask & (1 << dependency) != 0)
                .map(id)
                .collect(),
            ..Default::default()
        })
        .collect()
}

fn workspace_execution_order(lanes: &[TiaWorkspaceLane], concurrency: u8) -> Vec<String> {
    let runner = TiaWorkspaceRunner::new(TiaWorkspaceOptions {
        concurrency: Some(f64::from(concurrency)),
        lanes: lanes.to_vec(),
        ..Default::default()
    })
    .unwrap();
    let order = Mutex::new(Vec::new());
    let receipt = runner
        .run_with(|lane, _| {
            order.lock().unwrap().push(lane.id.clone());
            Ok(Value::Null)
        })
        .unwrap();
    assert!(receipt.success, "{receipt:?}");
    assert!(receipt
        .lanes
        .iter()
        .map(|lane| &lane.id)
        .eq(lanes.iter().map(|lane| &lane.id)));
    order.into_inner().unwrap()
}

fn workspace_coverage() -> ephyra::Config {
    let mut config = crate::coverage_for("tiacore_assurance");
    config.tests = 512;
    config
}

#[ephyra::test(config = workspace_coverage())]
fn workspace_executes_every_lane_after_its_dependencies(
    #[ephyra(gen = workspace_edges())] edges: Vec<u16>,
    offset: u8,
    concurrency: u8,
) {
    let mut lanes = workspace_lanes(&edges);
    permute(&mut lanes, offset);
    let order = workspace_execution_order(&lanes, concurrency % 4 + 1);
    let positions: BTreeMap<_, _> = order
        .iter()
        .enumerate()
        .map(|(index, id)| (id, index))
        .collect();
    assert_eq!(order.len(), lanes.len());
    assert_eq!(positions.len(), lanes.len());
    for lane in &lanes {
        for dependency in &lane.depends_on {
            assert!(positions[dependency] < positions[&lane.id], "{order:?}");
        }
    }
}

#[ephyra::test(config = workspace_coverage())]
fn workspace_serial_order_is_invariant_under_permutation(
    #[ephyra(gen = workspace_edges())] edges: Vec<u16>,
    offset: u8,
) {
    let mut lanes = workspace_lanes(&edges);
    let expected = workspace_execution_order(&lanes, 1);
    permute(&mut lanes, offset);
    assert_eq!(workspace_execution_order(&lanes, 1), expected);
}

#[ephyra::test(config = crate::coverage_for("tiacore_assurance"))]
fn workspace_rejects_dependency_cycles(
    #[ephyra(gen = workspace_edges())] mut edges: Vec<u16>,
    length: u8,
    offset: u8,
) {
    if edges.is_empty() {
        edges.push(0);
    }
    let mut lanes = workspace_lanes(&edges);
    let cycle_len = usize::from(length) % lanes.len() + 1;
    let start = lanes.len() - cycle_len;
    for index in start..lanes.len() {
        let previous = if index == start {
            lanes.len() - 1
        } else {
            index - 1
        };
        let dependency = lanes[previous].id.clone();
        lanes[index].depends_on.push(dependency);
    }
    permute(&mut lanes, offset);
    let result = TiaWorkspaceRunner::new(TiaWorkspaceOptions {
        lanes,
        ..Default::default()
    });
    assert!(
        matches!(&result, Err(TiaError::Invalid(message)) if message.contains("dependency cycle")),
        "{:?}",
        result.err()
    );
}

#[ephyra::test(config = crate::coverage_for("tiacore_assurance"))]
fn adapter_certification_requires_matching_capabilities_and_passing_evidence(
    capability: u8,
    granularity: u8,
    feature_mask: u8,
    scenario_index: u8,
    defect: u8,
) {
    let capability = [
        Level::StaticImpact,
        Level::ObservedFileTia,
        Level::RuntimeTia,
    ][usize::from(capability % 3)];
    let granularity = [
        Granularity::TestCase,
        Granularity::TestFile,
        Granularity::Flow,
        Granularity::Package,
        Granularity::Profile,
    ][usize::from(granularity % 5)];
    let features: Vec<_> = [
        Feature::CachedOutcomes,
        Feature::CoverageReconstruction,
        Feature::Parallelism,
        Feature::Partitions,
        Feature::SubprocessObservation,
        Feature::Worktrees,
    ]
    .into_iter()
    .enumerate()
    .filter_map(|(index, feature)| (feature_mask & (1 << index) != 0).then_some(feature))
    .collect();
    let definitions = TIA_ADAPTER_CONFORMANCE_SCENARIOS;
    let target = definitions[usize::from(scenario_index) % definitions.len()].id;
    let required: BTreeSet<_> = definitions
        .iter()
        .filter(|definition| {
            definition
                .capability_levels
                .is_none_or(|levels| levels.contains(&capability))
                && definition
                    .feature
                    .is_none_or(|feature| features.contains(&feature))
        })
        .map(|definition| definition.id)
        .collect();
    let defect = defect % 4;
    let scenarios: Vec<_> = definitions
        .iter()
        .filter(|definition| definition.id != target || defect != 1)
        .map(|definition| {
            let affected = definition.id == target;
            json!({
                "id": definition.id,
                "passed": !(affected && defect == 2),
                "evidence": { "assertions": u8::from(!(affected && defect == 3)), "fixture": "test" },
            })
        })
        .collect();
    let mut receipt = json!({
        "adapter": "custom",
        "capabilityLevel": capability,
        "contractVersion": 1,
        "environment": { "architecture": "x64", "operatingSystem": "linux" },
        "features": features,
        "generatedAt": TIMESTAMP,
        "protocolVersion": TIA_PROTOCOL_VERSION,
        "runner": { "name": "test", "version": "1" },
        "scenarios": scenarios,
        "selectionGranularity": granularity,
        "sourceRevision": "head",
    });
    let result = certify_adapter_receipt(&receipt);
    receipt["scenarios"].as_array_mut().unwrap().reverse();
    receipt["features"].as_array_mut().unwrap().reverse();
    assert_eq!(certify_adapter_receipt(&receipt), result);

    let compatible = match capability {
        Level::StaticImpact => true,
        Level::ObservedFileTia => granularity == Granularity::TestFile,
        Level::RuntimeTia => granularity == Granularity::TestCase,
    };
    if compatible && (defect == 0 || !required.contains(target)) {
        let certification = result.unwrap();
        assert!(certification
            .required_scenarios
            .iter()
            .map(String::as_str)
            .eq(required.iter().copied()));
        assert_eq!(certification.passed_scenarios, required.len());
        assert_eq!(certification.features, features);
    } else {
        assert!(matches!(result, Err(TiaError::Invalid(_))), "{result:?}");
    }
}
