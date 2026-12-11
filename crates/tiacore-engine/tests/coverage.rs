mod common;

use std::collections::BTreeMap;

use serde_json::json;
use tiacore_engine::{
    baseline::fingerprint::hash_bytes,
    coverage::{
        accumulate_coverage_window,
        files::{selected_coverage, CoverageFileOptions},
        merge::{merged_graph_coverage, CoverageMap},
        templates::{
            compact_file_coverage, coverage_map_id, coverage_template, CoverageTemplates,
            ProbeCounters,
        },
        thresholds::{coverage_threshold_failures, CoverageThresholds},
        CoverageEvent, FileCoverage, WindowError,
    },
};
use tiacore_store::update::empty_graph;
use tiacore_wire::runtime_graph::CoverageTemplate;

fn dense() -> CoverageTemplate {
    serde_json::from_value(json!({
        "b": {"0": [1, 0]}, "branchMap": {"0": { "locations": [ { "start": {"line": 1, "column": 0}, "end": {"line": 1, "column": 8} } ] }},
        "f": {"0": 1}, "fnMap": {"0": {"loc": {"start":{"line":1,"column":0},"end":{"line":1,"column":8}}}},
        "s": {"0": 1, "1": 0, "2": 0},
        "statementMap": {
            "0": {"start":{"line":1,"column":0},"end":{"line":1,"column":8}},
            "1": {"start":{"line":1,"column":8},"end":{"line":1,"column":12}},
            "2": {"start":{"line":2,"column":0},"end":{"line":2,"column":8}}
        }
    })).unwrap()
}

#[test]
fn template_digest_uses_javascript_index_order_and_deduplicates_by_content() {
    let file: CoverageTemplate = serde_json::from_value(json!({
        "b": {}, "branchMap": {}, "f": {}, "fnMap": {}, "s": {"10": 3, "2": 7},
        "statementMap": {
            "10": {"start":{"line":1,"column":2},"end":{"line":1,"column":3}},
            "2": {"start":{"line":2,"column":0},"end":{"line":2,"column":8}}
        }
    }))
    .unwrap();
    let expected = r#"{"b":{},"branchMap":{},"f":{},"fnMap":{},"s":{"2":0,"10":0},"statementMap":{"2":{"start":{"line":2,"column":0},"end":{"line":2,"column":8}},"10":{"start":{"line":1,"column":2},"end":{"line":1,"column":3}}}}"#;
    let template = coverage_template(&file);
    assert_eq!(coverage_map_id(&template), hash_bytes(expected));
    let mut templates = CoverageTemplates::default();
    templates.register(r#"var hash = "a10";"#, &file);
    templates.register(r#"var hash = "b10";"#, &template);
    let counters = |hash: &str| ProbeCounters {
        b: BTreeMap::new(),
        f: BTreeMap::new(),
        hash: hash.into(),
        s: [("2".into(), 1)].into(),
    };
    let inputs = [
        ("/repo/a.ts".into(), counters("a10")),
        ("/repo/b.ts".into(), counters("b10")),
        ("/repo/c.ts".into(), counters("abc")),
        ("/outside.ts".into(), counters("abc")),
    ]
    .into();
    let record = templates.record("/repo", &inputs, "/repo");
    assert_eq!(
        templates.unknown_files("/repo", &inputs, "/repo"),
        ["/repo/c.ts"]
    );
    assert_eq!(record.len(), 2);
    assert_eq!(record["a.ts"].map, record["b.ts"].map);
    assert_eq!(templates.maps([&record]).len(), 1);
}

#[test]
fn window_conserves_test_bodies_and_collection_with_invalid_events_rejected() {
    let window = accumulate_coverage_window(
        vec![2, 0],
        [
            CoverageEvent::Gap(vec![3, 2]),
            CoverageEvent::Body {
                id: 7,
                after: vec![6, 2],
            },
            CoverageEvent::Gap(vec![7, 3]),
            CoverageEvent::Body {
                id: 9,
                after: vec![7, 7],
            },
            CoverageEvent::Leftover(vec![9, 8]),
        ],
    )
    .unwrap();
    assert_eq!(window.collection(), [4, 4]);
    assert_eq!(window.tests()[0].counters, [3, 0]);
    assert_eq!(window.tests()[1].counters, [0, 4]);
    assert_eq!(window.boundary(), [9, 8]);
    assert_eq!(
        accumulate_coverage_window(vec![3], [CoverageEvent::Gap(vec![2])]).unwrap_err(),
        WindowError::CounterDecreased
    );
    assert_eq!(
        accumulate_coverage_window(vec![3], [CoverageEvent::Gap(vec![3, 0])]).unwrap_err(),
        WindowError::CounterCount
    );
}

#[test]
fn merges_collection_replayed_and_executed_counter_records_before_thresholds() {
    let first = dense();
    let mut second = first.clone();
    second.s.insert("1".into(), 5);
    let mut collection = first.clone();
    collection.b.insert("0".into(), vec![0, 7]);
    let (template, cached) = compact_file_coverage(&first);
    let (_, executed) = compact_file_coverage(&second);
    let (_, collected) = compact_file_coverage(&collection);
    let mut graph = empty_graph();
    graph.coverage_maps.insert(cached.map.clone(), template);
    graph
        .test_coverage
        .insert("cached".into(), [("src/a.ts".into(), cached)].into());
    graph
        .test_coverage
        .insert("executed".into(), [("src/a.ts".into(), executed)].into());
    graph
        .collection_coverage
        .insert("suite".into(), [("src/a.ts".into(), collected)].into());
    let coverage = merged_graph_coverage(&graph, "/repo");
    assert_eq!(
        coverage["/repo/src/a.ts"].data.s,
        [("0".into(), 3), ("1".into(), 5), ("2".into(), 0)].into()
    );
    assert_eq!(coverage["/repo/src/a.ts"].data.b["0"], [2, 7]);
    let thresholds: CoverageThresholds = serde_json::from_value(json!({
        "lines": 55, "statements": -1, "functions": 100, "branches": 100, "perFile": true,
        "src/**/*.ts": {"statements": 70}, "missing/*.ts": {"100": true}
    }))
    .unwrap();
    let failures = coverage_threshold_failures(&coverage, "/repo", Some(&thresholds));
    assert_eq!(failures.iter().map(|failure| failure.message.as_str()).collect::<Vec<_>>(), [
        "ERROR: Coverage for lines (50%) does not meet global threshold (55%) for src/a.ts",
        "ERROR: Coverage for statements (66.66%) does not meet \"src/**/*.ts\" threshold (70%) for src/a.ts",
        "ERROR: Coverage threshold \"missing/*.ts\" matches no files, so it cannot be met",
    ]);
    let passing: CoverageThresholds = serde_json::from_value(
        json!({ "lines": 50, "statements": -1, "functions": 100, "branches": 100 }),
    )
    .unwrap();
    assert!(coverage_threshold_failures(&coverage, "/repo", Some(&passing)).is_empty());
}

#[test]
fn filters_deleted_and_excluded_files_and_requests_zero_coverage_for_missing_files() {
    let root = tempfile::tempdir().unwrap();
    for file in [
        "src/hit.ts",
        "src/miss.ts",
        "src/ignored.ts",
        "src/invalid.ts",
        "outside.js",
    ] {
        common::write(root.path(), file, "");
    }
    let observed = |file: &str| {
        let path = root.path().join(file).to_string_lossy().into_owned();
        (
            path.clone(),
            FileCoverage {
                path,
                data: dense(),
            },
        )
    };
    let coverage: CoverageMap = [
        "src/hit.ts",
        "src/ignored.ts",
        "src/deleted.ts",
        "outside.js",
    ]
    .into_iter()
    .map(observed)
    .collect();
    let options = CoverageFileOptions {
        include: Some(vec!["src/**/*.ts".into()]),
        exclude: vec!["ignored.ts".into()],
    };
    let selected = selected_coverage(coverage, root.path().to_str().unwrap(), &options, |file| {
        if file.ends_with("invalid.ts") {
            return Err("syntax error".into());
        }
        Ok(FileCoverage {
            path: file.into(),
            data: coverage_template(&dense()),
        })
    })
    .unwrap();
    assert_eq!(selected.coverage.len(), 2);
    assert_eq!(
        selected.coverage[&root
            .path()
            .join("src/miss.ts")
            .to_string_lossy()
            .into_owned()]
            .data
            .s["0"],
        0
    );
    assert_eq!(selected.warnings.len(), 1);
    assert!(selected.warnings[0].ends_with("src/invalid.ts: syntax error"));
}
