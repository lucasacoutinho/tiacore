use std::collections::BTreeMap;

use serde::{de, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::decode::{self, Object, SafeInteger};

pub const GRAPH_SCHEMA_VERSION: u8 = 6;

pub const RECORD_FAMILIES: [&str; 7] = [
    "collectionCoverage",
    "collectionFiles",
    "coverageMaps",
    "edges",
    "results",
    "testCoverage",
    "testEdges",
];

pub type Counters = BTreeMap<String, i64>;
pub type BranchCounters = BTreeMap<String, Vec<i64>>;
pub type CoverageRecord = BTreeMap<String, CoverageHits>;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BaselineSource {
    Filesystem,
    Git,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Baseline {
    pub sha: String,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub source: Option<BaselineSource>,
    pub working_tree: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CachedTestState {
    Passed,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedTestResult {
    #[serde(
        default,
        deserialize_with = "duration",
        skip_serializing_if = "Option::is_none"
    )]
    pub duration: Option<f64>,
    pub file: String,
    pub full_name: String,
    pub id: String,
    pub state: CachedTestState,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CoverageHits {
    #[serde(deserialize_with = "branch_counters")]
    pub b: BranchCounters,
    #[serde(deserialize_with = "counters")]
    pub f: Counters,
    pub map: String,
    #[serde(deserialize_with = "counters")]
    pub s: Counters,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageTemplate {
    #[serde(deserialize_with = "branch_counters")]
    pub b: BranchCounters,
    pub branch_map: Map<String, Value>,
    #[serde(deserialize_with = "counters")]
    pub f: Counters,
    pub fn_map: Map<String, Value>,
    #[serde(deserialize_with = "counters")]
    pub s: Counters,
    pub statement_map: Map<String, Value>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct TestEdgeRecord {
    pub file: String,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RuntimePartition {
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub group: Option<String>,
    #[serde(deserialize_with = "decode::safe_integer")]
    pub index: i64,
    #[serde(deserialize_with = "decode::safe_integer")]
    pub total: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaRuntimeGraph {
    #[serde(deserialize_with = "decode::object")]
    pub baseline: Baseline,
    #[serde(deserialize_with = "coverage_records")]
    pub collection_coverage: BTreeMap<String, CoverageRecord>,
    pub collection_files: BTreeMap<String, Vec<String>>,
    pub complete: bool,
    pub coverage_complete: bool,
    #[serde(deserialize_with = "decode::records")]
    pub coverage_maps: BTreeMap<String, CoverageTemplate>,
    pub edges: BTreeMap<String, Vec<String>>,
    pub fingerprint: String,
    #[serde(
        default,
        deserialize_with = "decode::optional_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub partition: Option<RuntimePartition>,
    #[serde(deserialize_with = "decode::records")]
    pub results: BTreeMap<String, CachedTestResult>,
    #[serde(deserialize_with = "decode::version::<GRAPH_SCHEMA_VERSION, _>")]
    pub schema: u8,
    #[serde(deserialize_with = "coverage_records")]
    pub test_coverage: BTreeMap<String, CoverageRecord>,
    #[serde(deserialize_with = "decode::records")]
    pub test_edges: BTreeMap<String, TestEdgeRecord>,
    pub updated_at: String,
}

fn duration<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    let number = f64::deserialize(deserializer)?;
    if number.is_finite() {
        Ok(Some(number))
    } else {
        Err(de::Error::custom("expected a finite duration"))
    }
}

fn counters<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Counters, D::Error> {
    let counts = BTreeMap::<String, SafeInteger>::deserialize(deserializer)?;
    Ok(counts
        .into_iter()
        .map(|(key, count)| (key, count.0))
        .collect())
}

fn branch_counters<'de, D: Deserializer<'de>>(deserializer: D) -> Result<BranchCounters, D::Error> {
    let counts = BTreeMap::<String, Vec<SafeInteger>>::deserialize(deserializer)?;
    Ok(counts
        .into_iter()
        .map(|(key, branch)| (key, branch.into_iter().map(|count| count.0).collect()))
        .collect())
}

#[derive(Deserialize)]
#[serde(transparent)]
struct CoverageRecordWire(#[serde(deserialize_with = "decode::records")] CoverageRecord);

fn coverage_records<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, CoverageRecord>, D::Error> {
    let records = BTreeMap::<String, CoverageRecordWire>::deserialize(deserializer)?;
    Ok(records
        .into_iter()
        .map(|(key, record)| (key, record.0))
        .collect())
}

/// Reads a valid graph of the current schema. Stale or damaged graphs are cache misses.
///
/// As in the stored-graph guard, unrecognized fields are accepted.
pub fn parse_runtime_graph(value: &Value) -> Option<TiaRuntimeGraph> {
    let Object(graph) = Object::<TiaRuntimeGraph>::deserialize(value).ok()?;
    if let Some(partition) = &graph.partition
        && (partition.index < 1 || partition.total < partition.index)
    {
        return None;
    }
    let maps_resolve = [&graph.collection_coverage, &graph.test_coverage]
        .into_iter()
        .flat_map(BTreeMap::values)
        .flat_map(BTreeMap::values)
        .all(|hits| graph.coverage_maps.contains_key(&hits.map));
    maps_resolve.then_some(graph)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn graph() -> Value {
        let hits = json!({"b": {"0": [1, -1]}, "f": {"0": 2}, "map": "m", "s": {"0": 3}});
        json!({
            "baseline": {"sha": "abc", "source": "git", "workingTree": {"src/a.ts": "hash"}},
            "collectionCoverage": {"test/a.ts": {"src/a.ts": hits}},
            "collectionFiles": {"test/a.ts": ["src/setup.ts"]},
            "complete": true,
            "coverageComplete": true,
            "coverageMaps": {"m": {
                "b": {"0": [0, 0]},
                "branchMap": {"0": {"arbitrary": [1, null]}},
                "f": {"0": 0},
                "fnMap": {"newLocationFormat": "opaque"},
                "s": {"0": 0},
                "statementMap": {"0": null}
            }},
            "edges": {"test/a.ts": ["src/a.ts"]},
            "fingerprint": "fp",
            "partition": {"group": "", "index": 1, "total": 2},
            "results": {"a": {
                "duration": 2.5, "file": "test/a.ts", "fullName": "a", "id": "a", "state": "passed"
            }},
            "schema": GRAPH_SCHEMA_VERSION,
            "testCoverage": {"a": {"src/a.ts": hits}},
            "testEdges": {"a": {"file": "test/a.ts", "files": ["src/a.ts"]}},
            "updatedAt": "2026-10-25T00:00:00.000Z"
        })
    }

    #[test]
    fn runtime_graph_round_trips_opaque_tables_and_optional_fields() {
        let mut value = graph();
        let graph = parse_runtime_graph(&value).unwrap();
        assert_eq!(graph.baseline.source, Some(BaselineSource::Git));
        assert_eq!(graph.test_coverage["a"]["src/a.ts"].b["0"], [1, -1]);
        assert_eq!(graph.coverage_maps["m"].statement_map["0"], Value::Null);
        assert_eq!(serde_json::to_value(graph).unwrap(), value);

        for (parent, field) in [
            ("", "partition"),
            ("/baseline", "source"),
            ("/results/a", "duration"),
        ] {
            value
                .pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .shift_remove(field);
        }
        let graph = parse_runtime_graph(&value).unwrap();
        assert!(graph.partition.is_none());
        assert!(graph.baseline.source.is_none());
        assert!(graph.results["a"].duration.is_none());
        assert_eq!(serde_json::to_value(graph).unwrap(), value);
    }

    #[test]
    fn stored_graph_accepts_unrecognized_fields_and_arbitrary_record_keys() {
        let mut value = graph();
        value["future"] = json!({"arbitrary": [1]});
        value["baseline"]["future"] = json!(true);
        value["results"]["__proto__"] = value["results"]["a"].clone();
        let graph = parse_runtime_graph(&value).unwrap();
        assert!(graph.results.contains_key("__proto__"));
    }

    #[test]
    fn rejects_stale_missing_and_ill_typed_runtime_fields() {
        for (pointer, replacement) in [
            ("", Value::Null),
            ("", json!([])),
            ("/schema", json!(5)),
            ("/schema", json!("6")),
            ("/baseline", json!(["abc", "git", {}])),
            ("/baseline/source", Value::Null),
            ("/baseline/source", json!("svn")),
            ("/baseline/workingTree", json!({"src/a.ts": false})),
            ("/collectionCoverage", json!([])),
            ("/collectionFiles", json!({"test/a.ts": [1]})),
            ("/complete", json!(0)),
            ("/coverageComplete", Value::Null),
            ("/coverageMaps/m", json!([{}, {}, {}, {}, {}, {}])),
            ("/coverageMaps/m/branchMap", json!([])),
            ("/coverageMaps/m/fnMap", Value::Null),
            ("/coverageMaps/m/statementMap", json!(false)),
            ("/edges", json!({"test/a.ts": "src/a.ts"})),
            ("/fingerprint", json!(5)),
            ("/results/a", json!([2.5, "test/a.ts", "a", "a", "passed"])),
            ("/results/a/duration", Value::Null),
            ("/results/a/duration", json!("Infinity")),
            ("/results/a/state", json!("flaky")),
            ("/testEdges/a/files", json!(["src/a.ts", false])),
            ("/updatedAt", Value::Null),
        ] {
            let mut value = graph();
            *value.pointer_mut(pointer).unwrap() = replacement;
            assert!(parse_runtime_graph(&value).is_none(), "{pointer}");
        }
        let mut value = graph();
        let fields: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        for field in fields.iter().filter(|field| field.as_str() != "partition") {
            let mut value = value.clone();
            value.as_object_mut().unwrap().shift_remove(field);
            assert!(parse_runtime_graph(&value).is_none(), "{field}");
        }
        value["schema"] = json!(6.0);
        assert!(parse_runtime_graph(&value).is_some());
    }

    #[test]
    fn checks_all_coverage_counters_for_safe_integers() {
        const MAX: i64 = 9_007_199_254_740_991;
        for pointer in [
            "/coverageMaps/m/b/0/0",
            "/coverageMaps/m/f/0",
            "/coverageMaps/m/s/0",
            "/collectionCoverage/test~1a.ts/src~1a.ts/b/0/0",
            "/collectionCoverage/test~1a.ts/src~1a.ts/f/0",
            "/collectionCoverage/test~1a.ts/src~1a.ts/s/0",
            "/testCoverage/a/src~1a.ts/b/0/0",
            "/testCoverage/a/src~1a.ts/f/0",
            "/testCoverage/a/src~1a.ts/s/0",
        ] {
            let mut value = graph();
            for invalid in [json!(MAX + 1), json!(-MAX - 1), json!(1.5), json!("1")] {
                *value.pointer_mut(pointer).unwrap() = invalid;
                assert!(parse_runtime_graph(&value).is_none(), "{pointer}");
            }
            for valid in [json!(MAX), json!(-MAX), json!(2.0)] {
                *value.pointer_mut(pointer).unwrap() = valid;
                assert!(parse_runtime_graph(&value).is_some(), "{pointer}");
            }
        }
    }

    #[test]
    fn checks_map_references_in_both_coverage_families() {
        for pointer in [
            "/collectionCoverage/test~1a.ts/src~1a.ts/map",
            "/testCoverage/a/src~1a.ts/map",
        ] {
            let mut value = graph();
            *value.pointer_mut(pointer).unwrap() = json!("__proto__");
            assert!(parse_runtime_graph(&value).is_none(), "{pointer}");
            value["coverageMaps"]["__proto__"] = value["coverageMaps"]["m"].clone();
            assert!(parse_runtime_graph(&value).is_some(), "{pointer}");
        }
    }

    #[test]
    fn enforces_safe_one_based_partitions() {
        for partition in [
            Value::Null,
            json!({"index": 0, "total": 2}),
            json!({"index": 3, "total": 2}),
            json!({"index": 1.5, "total": 2}),
            json!({"index": 1, "total": 9_007_199_254_740_992_i64}),
            json!({"index": 1, "total": 2, "group": null}),
        ] {
            let mut value = graph();
            value["partition"] = partition;
            assert!(
                parse_runtime_graph(&value).is_none(),
                "{}",
                value["partition"]
            );
        }
        let mut value = graph();
        value["partition"] =
            json!({"index": 9_007_199_254_740_991_i64, "total": 9_007_199_254_740_991_i64});
        assert!(parse_runtime_graph(&value).is_some());
    }
}
