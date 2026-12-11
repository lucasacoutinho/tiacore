use std::{collections::BTreeMap, ops::ControlFlow};

use ephyra::{Gen, GenExt, Source};
use serde_json::{json, Value};
use tiacore_store::coverage::empty_graph;
use tiacore_wire::runtime_graph::{
    parse_runtime_graph, BaselineSource, CachedTestResult, CachedTestState, CoverageHits,
    CoverageTemplate, RuntimePartition, TestEdgeRecord, TiaRuntimeGraph, GRAPH_SCHEMA_VERSION,
};

use super::{finite_number, unicode_text};

pub(crate) const UPDATED_AT: &str = "2026-12-10T00:00:00.000Z";

pub(crate) fn template(key: &str, count: i64) -> CoverageTemplate {
    CoverageTemplate {
        b: BTreeMap::from([("0".into(), vec![0, 0])]),
        branch_map: [(String::from("0"), json!({"z": [count, null], "a": key}))]
            .into_iter()
            .collect(),
        f: BTreeMap::from([("0".into(), 0)]),
        fn_map: [("0".into(), json!({"name": key}))].into_iter().collect(),
        s: BTreeMap::from([("0".into(), 0), ("1".into(), 0)]),
        statement_map: [("0".into(), Value::Null), ("1".into(), json!(count))]
            .into_iter()
            .collect(),
    }
}

pub(crate) fn put_records(graph: &mut TiaRuntimeGraph, key: &str, count: i64) {
    let id = format!("test-{key}");
    let file = format!("test/{key}.test.ts");
    let path = format!("src/{key}-{count}.ts");
    let map = format!("map-{key}-{count}");
    let hits = CoverageHits {
        b: BTreeMap::from([("0".into(), vec![count.max(1), count.min(0)])]),
        f: BTreeMap::from([("0".into(), count)]),
        map: map.clone(),
        s: BTreeMap::from([("1".into(), count)]),
    };
    let coverage = BTreeMap::from([(path.clone(), hits)]);
    graph
        .collection_coverage
        .insert(file.clone(), coverage.clone());
    graph
        .collection_files
        .insert(file.clone(), vec![path.clone()]);
    graph.coverage_maps.insert(map, template(key, count));
    graph.edges.insert(file.clone(), Vec::from([path.clone()]));
    graph.results.insert(
        id.clone(),
        CachedTestResult {
            duration: Some(count as f64 / 8.0),
            file: file.clone(),
            full_name: format!("checks {key} using {count}"),
            id: id.clone(),
            state: [
                CachedTestState::Passed,
                CachedTestState::Failed,
                CachedTestState::Skipped,
            ][count.rem_euclid(3) as usize],
        },
    );
    graph.test_coverage.insert(id.clone(), coverage);
    graph.test_edges.insert(
        id,
        TestEdgeRecord {
            file,
            files: vec![path],
        },
    );
}

fn counter(source: &mut Source) -> i64 {
    const MAX_SAFE: i64 = (1i64 << 53) - 1;
    match source.int(0..=5) {
        0 => -MAX_SAFE,
        1 => MAX_SAFE,
        2 => 0,
        _ => i64::from(source.int::<i32>(..)),
    }
}

fn generate_runtime_graph(source: &mut Source) -> TiaRuntimeGraph {
    let mut graph = TiaRuntimeGraph {
        complete: source.bool(),
        coverage_complete: source.bool(),
        fingerprint: format!("fp-{}", unicode_text(source)),
        updated_at: UPDATED_AT.into(),
        ..empty_graph()
    };
    graph.baseline.sha = format!("sha-{}", unicode_text(source));
    graph.baseline.source = *source.pick(&[
        None,
        Some(BaselineSource::Git),
        Some(BaselineSource::Filesystem),
    ]);
    if source.bool() {
        let total = source.int(1..=12);
        graph.partition = Some(RuntimePartition {
            index: source.int(1..=total),
            total,
            group: source.bool().then(|| unicode_text(source)),
        });
    }

    for index in 0..source.int(0..=source.size().min(12)) {
        let key = format!("r{index}-{}", unicode_text(source));
        put_records(&mut graph, &key, counter(source));
        graph
            .results
            .get_mut(&format!("test-{key}"))
            .unwrap()
            .duration = source.bool().then(|| finite_number(source));
        graph
            .baseline
            .working_tree
            .insert(format!("baseline/{key}.ts"), unicode_text(source));
    }

    // Vary which domains are present, leaving some maps unreferenced.
    if source.bool_with(0.20) {
        graph.collection_coverage.clear();
    }
    if source.bool_with(0.20) {
        graph.test_coverage.clear();
    }
    if source.bool_with(0.20) {
        graph.collection_files.clear();
    }
    if source.bool() {
        graph
            .coverage_maps
            .insert("unused".into(), template("unused", 0));
    }
    graph
}

#[ephyra::generator]
fn valid_runtime_graph(graph: &TiaRuntimeGraph) -> bool {
    parse_runtime_graph(&json!(graph)).as_ref() == Some(graph)
}

fn runtime_metrics(graph: &TiaRuntimeGraph, _: usize) -> Vec<(&'static str, f64)> {
    // Counts varied record domains, including maps left unused by sparse coverage.
    let referenced = tiacore_store::coverage::referenced_coverage_maps(graph);
    vec![
        ("results", graph.results.len() as f64),
        (
            "coverage records",
            (graph.collection_coverage.len() + graph.test_coverage.len()) as f64,
        ),
        (
            "unused maps",
            (graph.coverage_maps.len() - referenced.len()) as f64,
        ),
        (
            "partition total",
            graph
                .partition
                .as_ref()
                .map_or(0, |partition| partition.total) as f64,
        ),
    ]
}

#[ephyra::generator(valid_runtime_graph, metrics = runtime_metrics)]
pub(crate) fn runtime_graphs() -> impl Gen<Value = TiaRuntimeGraph> {
    generate_runtime_graph
        .with_shrink(|graph, visit| {
            // Each candidate removes a record, an unused template, or partition metadata.
            macro_rules! drop_record {
                ($records:ident) => {
                    if !graph.$records.is_empty() {
                        let mut smaller = graph.clone();
                        smaller.$records.pop_last();
                        visit(smaller)?;
                    }
                };
            }
            drop_record!(collection_coverage);
            drop_record!(collection_files);
            drop_record!(edges);
            drop_record!(results);
            drop_record!(test_coverage);
            drop_record!(test_edges);
            if !graph.baseline.working_tree.is_empty() {
                let mut smaller = graph.clone();
                smaller.baseline.working_tree.pop_last();
                visit(smaller)?;
            }
            let referenced = tiacore_store::coverage::referenced_coverage_maps(graph);
            if let Some(key) = graph
                .coverage_maps
                .keys()
                .find(|key| !referenced.contains(key.as_str()))
            {
                let mut smaller = graph.clone();
                smaller.coverage_maps.remove(key);
                visit(smaller)?;
            }
            if graph.partition.is_some() {
                let mut smaller = graph.clone();
                smaller.partition = None;
                visit(smaller)?;
            }
            ControlFlow::Continue(())
        })
        .with_mutate(|graph, source| {
            let mut graph = graph.clone();
            match source.int(0..=3) {
                0 => {
                    let key = format!("mutant-{}", unicode_text(source));
                    put_records(&mut graph, &key, counter(source));
                }
                1 => graph.coverage_complete = !graph.coverage_complete,
                2 => graph.partition = None,
                _ => return generate_runtime_graph(source),
            }
            graph
        })
}

#[ephyra::test(config = crate::coverage_for("tiacore_wire"))]
fn runtime_graph_rejects_invalid_schema_references_and_partition_bounds(
    #[ephyra(gen = runtime_graphs())] mut graph: TiaRuntimeGraph,
    wrong_schema_offset: u8,
    partition_size: u16,
) {
    put_records(&mut graph, "fixture", 1);
    let total = i64::from(partition_size) + 1;
    graph.partition = Some(RuntimePartition {
        group: None,
        index: 1,
        total,
    });
    let valid = json!(graph);
    assert_eq!(parse_runtime_graph(&valid), Some(graph));

    let mut invalid = valid.clone();
    invalid["schema"] = json!(GRAPH_SCHEMA_VERSION.wrapping_add(wrong_schema_offset.max(1)));
    assert!(parse_runtime_graph(&invalid).is_none());

    for (family, key) in [
        ("collectionCoverage", "test/fixture.test.ts"),
        ("testCoverage", "test-fixture"),
    ] {
        let mut invalid = valid.clone();
        invalid[family][key]["src/fixture-1.ts"]["map"] = json!("missing");
        assert!(
            parse_runtime_graph(&invalid).is_none(),
            "{family} accepted a missing map"
        );
    }

    for index in [1, total] {
        let mut valid_boundary = valid.clone();
        valid_boundary["partition"]["index"] = json!(index);
        assert!(parse_runtime_graph(&valid_boundary).is_some());
    }
    for index in [0, -total, total + 1] {
        let mut invalid = valid.clone();
        invalid["partition"]["index"] = json!(index);
        assert!(
            parse_runtime_graph(&invalid).is_none(),
            "accepted {index} of {total}"
        );
    }
}
