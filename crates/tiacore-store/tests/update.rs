use std::{
    collections::{BTreeMap, HashSet},
    fs,
};

use serde_json::json;
use tempfile::tempdir;
use tiacore_store::{
    coverage::{clone_graph, empty_graph, referenced_coverage_maps},
    update::{update_runtime_graph, GraphHeader, GraphUpdateInput},
};
use tiacore_wire::runtime_graph::{
    CachedTestResult, CachedTestState, CoverageHits, CoverageTemplate, RuntimePartition,
    TestEdgeRecord, GRAPH_SCHEMA_VERSION,
};

fn result(file: &str, id: &str) -> CachedTestResult {
    CachedTestResult {
        duration: None,
        file: file.into(),
        full_name: id.into(),
        id: id.into(),
        state: CachedTestState::Passed,
    }
}

fn hits(map: &str, b: &[i64], f: i64, s: i64) -> CoverageHits {
    CoverageHits {
        b: BTreeMap::from([("0".into(), b.to_vec())]),
        f: BTreeMap::from([("0".into(), f)]),
        s: BTreeMap::from([("0".into(), s)]),
        map: map.into(),
    }
}

fn template() -> CoverageTemplate {
    serde_json::from_value(json!({
        "b": {}, "branchMap": {}, "f": {}, "fnMap": {}, "s": {}, "statementMap": {}
    }))
    .unwrap()
}

fn header() -> GraphHeader {
    GraphHeader {
        baseline: empty_graph().baseline,
        fingerprint: "next".into(),
        complete: true,
        coverage_complete: true,
        partition: None,
        updated_at: "later".into(),
    }
}

#[test]
fn full_execution_and_missing_files_remove_old_records_and_unused_maps() {
    let root = tempdir().unwrap();
    fs::write(root.path().join("full.ts"), "").unwrap();
    let mut previous = empty_graph();
    previous.schema = 5;
    previous.partition = Some(RuntimePartition {
        index: 1,
        total: 2,
        group: None,
    });
    for (file, id) in [
        ("full.ts", "old"),
        ("deleted.ts", "deleted"),
        ("known.ts", "replayed"),
    ] {
        previous.edges.insert(file.into(), vec![file.into()]);
        previous.results.insert(id.into(), result(file, id));
        previous.test_edges.insert(
            id.into(),
            TestEdgeRecord {
                file: file.into(),
                files: vec![],
            },
        );
        previous
            .collection_files
            .insert(file.into(), vec!["collect.ts".into()]);
        previous
            .collection_coverage
            .insert(file.into(), BTreeMap::new());
        previous.test_coverage.insert(
            id.into(),
            BTreeMap::from([("a.ts".into(), hits(id, &[], 1, 1))]),
        );
        previous.coverage_maps.insert(id.into(), template());
    }
    let snapshot = clone_graph(&previous);
    let mut input = GraphUpdateInput::new(root.path(), header());
    input.previous = Some(&previous);
    input.present_files = vec!["known.ts".into()];
    input.executed_files = vec!["full.ts".into(), "full.ts".into()];
    input.fully_executed_files = vec!["full.ts".into()];
    input.results.insert("new".into(), result("full.ts", "new"));
    input
        .fallback_edges
        .insert("full.ts".into(), vec!["fallback.ts".into()]);
    input.collection_files = Some(BTreeMap::new());
    input.collection_coverage = Some(BTreeMap::new());

    let updated = update_runtime_graph(input);
    assert_eq!(previous, snapshot);
    assert_eq!(updated.schema, GRAPH_SCHEMA_VERSION);
    assert!(updated.complete && updated.coverage_complete);
    assert!(updated.partition.is_none());
    assert_eq!(updated.fingerprint, "next");
    assert_eq!(updated.updated_at, "later");
    assert_eq!(
        updated
            .results
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["new", "replayed"]
    );
    assert_eq!(updated.edges["full.ts"], ["fallback.ts"]);
    assert!(!updated.edges.contains_key("deleted.ts"));
    assert!(!updated.collection_files.contains_key("full.ts"));
    assert!(!updated.collection_files.contains_key("deleted.ts"));
    assert!(!updated.collection_coverage.contains_key("deleted.ts"));
    assert_eq!(
        referenced_coverage_maps(&updated),
        HashSet::from(["replayed"])
    );
    assert_eq!(
        updated
            .coverage_maps
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["replayed"]
    );
}

#[test]
fn partial_execution_unions_collection_and_preserves_replayed_tests() {
    let root = tempdir().unwrap();
    let file = "partial.ts";
    let mut previous = empty_graph();
    previous
        .collection_files
        .insert(file.into(), vec!["\u{e000}".into(), "old.ts".into()]);
    previous.collection_coverage.insert(
        file.into(),
        BTreeMap::from([
            ("same.ts".into(), hits("m", &[1, 2, 3], 5, 3)),
            ("replace.ts".into(), hits("old", &[3, 4], 3, 3)),
            ("kept.ts".into(), hits("m", &[0, 1], 0, 0)),
        ]),
    );
    previous
        .coverage_maps
        .extend([("m".into(), template()), ("old".into(), template())]);
    previous
        .results
        .insert("replayed".into(), result(file, "replayed"));
    previous.test_edges.insert(
        "replayed".into(),
        TestEdgeRecord {
            file: file.into(),
            files: vec!["replay.ts".into()],
        },
    );
    let mut input = GraphUpdateInput::new(root.path(), header());
    input.previous = Some(&previous);
    input.present_files = vec![file.into()];
    input.executed_files = vec![file.into()];
    input.collection_files = Some(BTreeMap::from([(
        file.into(),
        vec!["😀".into(), "old.ts".into()],
    )]));
    input.collection_coverage = Some(BTreeMap::from([(
        file.into(),
        BTreeMap::from([
            ("same.ts".into(), hits("m", &[0, 4], 1, 6)),
            ("replace.ts".into(), hits("new", &[0], 0, 0)),
        ]),
    )]));
    input.coverage_maps.insert("new".into(), template());
    input.test_edges.insert(
        "ran".into(),
        TestEdgeRecord {
            file: file.into(),
            files: vec!["body.ts".into()],
        },
    );

    let updated = update_runtime_graph(input);
    assert!(updated.results.contains_key("replayed"));
    assert_eq!(updated.collection_files[file], ["old.ts", "😀", "\u{e000}"]);
    assert_eq!(
        updated.test_edges["replayed"].files,
        ["old.ts", "replay.ts", "😀", "\u{e000}"]
    );
    assert_eq!(
        updated.edges[file],
        ["body.ts", "old.ts", file, "replay.ts", "😀", "\u{e000}"]
    );
    assert_eq!(
        updated.collection_coverage[file]["same.ts"],
        hits("m", &[1, 4], 5, 6)
    );
    assert_eq!(
        updated.collection_coverage[file]["replace.ts"],
        hits("new", &[0], 0, 0)
    );
    assert_eq!(
        updated.collection_coverage[file]["kept.ts"],
        previous.collection_coverage[file]["kept.ts"]
    );
    assert!(!updated.coverage_maps.contains_key("old"));
}
