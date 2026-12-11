use std::{
    collections::BTreeMap,
    io::{self, Write},
};

use serde::{
    ser::{SerializeMap, SerializeSeq},
    Serialize, Serializer,
};
use serde_json::{ser::Formatter, Map, Value};
use tiacore_wire::{
    canonical::sha256_hex,
    runtime_graph::{
        parse_runtime_graph, Baseline, CachedTestResult, CoverageRecord, CoverageTemplate,
        RuntimePartition, TestEdgeRecord, TiaRuntimeGraph, GRAPH_SCHEMA_VERSION,
    },
    TiaError,
};

pub const PORTABLE_GRAPH_SCHEMA_VERSION: u8 = 3;
const GRAPH_LIMIT: &str = "TIA graph exceeds the artifact graph limit";
const COVERAGE_FAMILIES: [&str; 2] = ["collectionCoverage", "testCoverage"];

/// Reads either an already decoded document or JSON text in a string value.
pub fn parse_artifact_graph(source: &Value) -> Option<TiaRuntimeGraph> {
    match source {
        Value::String(text) => parse_artifact_graph_bytes(text.as_bytes()),
        value if is_portable(value) => compact_graph(value.clone()),
        value => parse_runtime_graph(value),
    }
}

pub fn parse_artifact_graph_bytes(source: &[u8]) -> Option<TiaRuntimeGraph> {
    let value = serde_json::from_slice(source).ok()?;
    if is_portable(&value) {
        compact_graph(value)
    } else {
        parse_runtime_graph(&value)
    }
}

fn is_portable(value: &Value) -> bool {
    value.get("schema").and_then(Value::as_f64) == Some(f64::from(PORTABLE_GRAPH_SCHEMA_VERSION))
}

fn compact_graph(mut value: Value) -> Option<TiaRuntimeGraph> {
    let graph = value.as_object_mut()?;
    let mut maps = Map::new();
    for family in COVERAGE_FAMILIES {
        for (id, record) in graph.get_mut(family)?.as_object_mut()? {
            if id == "__proto__" {
                return None;
            }
            for (path, file) in record.as_object_mut()? {
                if path == "__proto__" {
                    return None;
                }
                *file = compact_file(file, &mut maps)?;
            }
        }
    }
    graph
        .entry("collectionFiles")
        .or_insert_with(|| Value::Object(Map::new()));
    graph.insert("coverageMaps".into(), Value::Object(maps));
    graph.insert("schema".into(), GRAPH_SCHEMA_VERSION.into());
    parse_runtime_graph(&value)
}

fn safe_counter(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|n| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0)
}

fn compact_file(file: &Value, maps: &mut Map<String, Value>) -> Option<Value> {
    let file = file.as_object()?;
    let mut hits = Map::new();
    let mut template = Map::new();
    for (counter, map) in [("b", "branchMap"), ("f", "fnMap"), ("s", "statementMap")] {
        let mut zeros = Map::new();
        let mut advanced = Map::new();
        for (key, count) in file.get(counter)?.as_object()? {
            let (zero, positive) = if counter == "b" {
                let counts = count.as_array()?;
                let numbers = counts
                    .iter()
                    .map(safe_counter)
                    .collect::<Option<Vec<_>>>()?;
                (
                    Value::Array(vec![Value::from(0); counts.len()]),
                    numbers.iter().any(|n| *n > 0.0),
                )
            } else {
                (Value::from(0), safe_counter(count)? > 0.0)
            };
            if key != "__proto__" {
                zeros.insert(key.clone(), zero);
                if positive {
                    advanced.insert(key.clone(), count.clone());
                }
            }
        }
        hits.insert(counter.into(), advanced.into());
        template.insert(counter.into(), zeros.into());
        template.insert(map.into(), file.get(map)?.as_object()?.clone().into());
    }
    let template = Value::Object(template);
    let mut bytes = Vec::new();
    serialize_json(&mut bytes, &JsValue(&template)).ok()?;
    let map = sha256_hex(&bytes);
    maps.entry(&map).or_insert(template);
    hits.insert("map".into(), map.into());
    Some(hits.into())
}

/// Serializes dense Istanbul coverage directly to a byte-limited writer.
pub fn portable_graph_bytes(graph: &TiaRuntimeGraph, limit: u64) -> Result<Vec<u8>, TiaError> {
    let mut output = GraphWriter {
        bytes: Vec::new(),
        remaining: limit,
    };
    let coverage = |records| ExpandedRecords {
        records,
        templates: &graph.coverage_maps,
    };
    let portable = PortableGraph {
        baseline: &graph.baseline,
        collection_coverage: coverage(&graph.collection_coverage),
        collection_files: &graph.collection_files,
        complete: graph.complete,
        coverage_complete: graph.coverage_complete,
        edges: &graph.edges,
        fingerprint: &graph.fingerprint,
        results: &graph.results,
        schema: PORTABLE_GRAPH_SCHEMA_VERSION,
        test_coverage: coverage(&graph.test_coverage),
        test_edges: &graph.test_edges,
        updated_at: &graph.updated_at,
        partition: graph.partition.as_ref(),
    };
    serialize_json(&mut output, &portable).map_err(|error| TiaError::Invalid(error.to_string()))?;
    output
        .write_all(b"\n")
        .map_err(|error| TiaError::Invalid(error.to_string()))?;
    Ok(output.bytes)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PortableGraph<'a> {
    baseline: &'a Baseline,
    collection_coverage: ExpandedRecords<'a>,
    collection_files: &'a BTreeMap<String, Vec<String>>,
    complete: bool,
    coverage_complete: bool,
    edges: &'a BTreeMap<String, Vec<String>>,
    fingerprint: &'a str,
    results: &'a BTreeMap<String, CachedTestResult>,
    schema: u8,
    test_coverage: ExpandedRecords<'a>,
    test_edges: &'a BTreeMap<String, TestEdgeRecord>,
    updated_at: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    partition: Option<&'a RuntimePartition>,
}

struct GraphWriter {
    bytes: Vec<u8>,
    remaining: u64,
}

impl Write for GraphWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| io::Error::other(GRAPH_LIMIT))?;
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct ExpandedRecords<'a> {
    records: &'a BTreeMap<String, CoverageRecord>,
    templates: &'a BTreeMap<String, CoverageTemplate>,
}

impl Serialize for ExpandedRecords<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut output = serializer.serialize_map(Some(self.records.len()))?;
        for (id, record) in js_entries(self.records.iter()) {
            output.serialize_entry(
                id,
                &ExpandedRecord {
                    record,
                    templates: self.templates,
                },
            )?;
        }
        output.end()
    }
}

struct ExpandedRecord<'a> {
    record: &'a CoverageRecord,
    templates: &'a BTreeMap<String, CoverageTemplate>,
}

impl Serialize for ExpandedRecord<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut output = serializer.serialize_map(Some(self.record.len()))?;
        for (path, hits) in js_entries(self.record.iter()) {
            let template = self.templates.get(&hits.map).ok_or_else(|| {
                serde::ser::Error::custom(format!("TIA graph names a missing coverage map: {path}"))
            })?;
            output.serialize_entry(
                path,
                &ExpandedFile {
                    b: CounterOverlay(&template.b, &hits.b),
                    branch_map: JsObject(&template.branch_map),
                    f: CounterOverlay(&template.f, &hits.f),
                    fn_map: JsObject(&template.fn_map),
                    path,
                    s: CounterOverlay(&template.s, &hits.s),
                    statement_map: JsObject(&template.statement_map),
                },
            )?;
        }
        output.end()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExpandedFile<'a> {
    b: CounterOverlay<'a, Vec<i64>>,
    branch_map: JsObject<'a>,
    f: CounterOverlay<'a, i64>,
    fn_map: JsObject<'a>,
    path: &'a str,
    s: CounterOverlay<'a, i64>,
    statement_map: JsObject<'a>,
}

struct CounterOverlay<'a, T>(&'a BTreeMap<String, T>, &'a BTreeMap<String, T>);

impl<T: Serialize> Serialize for CounterOverlay<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let entries = self
            .0
            .iter()
            .map(|(key, value)| (key, self.1.get(key).unwrap_or(value)))
            .chain(self.1.iter().filter(|(key, _)| !self.0.contains_key(*key)));
        serializer.collect_map(js_entries(entries))
    }
}

// JavaScript enumerates array-index keys first, followed by the other keys in
// insertion order. Coverage map IDs hash that representation.
fn js_entries<'a, T: 'a>(entries: impl Iterator<Item = (&'a String, T)>) -> Vec<(&'a String, T)> {
    let mut entries: Vec<_> = entries.collect();
    entries.sort_by_key(|(key, _)| {
        key.parse::<u32>()
            .ok()
            .filter(|n| *n != u32::MAX && n.to_string() == **key)
            .unwrap_or(u32::MAX)
    });
    entries
}

struct JsObject<'a>(&'a Map<String, Value>);

impl Serialize for JsObject<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            js_entries(self.0.iter())
                .into_iter()
                .map(|(key, value)| (key, JsValue(value))),
        )
    }
}

struct JsValue<'a>(&'a Value);

impl Serialize for JsValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Object(object) => JsObject(object).serialize(serializer),
            Value::Array(array) => {
                let mut output = serializer.serialize_seq(Some(array.len()))?;
                for item in array {
                    output.serialize_element(&JsValue(item))?;
                }
                output.end()
            }
            value => value.serialize(serializer),
        }
    }
}

struct JsNumbers;

impl Formatter for JsNumbers {
    fn write_f64<W: Write + ?Sized>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        writer.write_all(ryu_js::Buffer::new().format_finite(value).as_bytes())
    }

    fn write_i64<W: Write + ?Sized>(&mut self, writer: &mut W, value: i64) -> io::Result<()> {
        self.write_f64(writer, value as f64)
    }

    fn write_u64<W: Write + ?Sized>(&mut self, writer: &mut W, value: u64) -> io::Result<()> {
        self.write_f64(writer, value as f64)
    }
}

fn serialize_json(writer: impl Write, value: &impl Serialize) -> serde_json::Result<()> {
    value.serialize(&mut serde_json::Serializer::with_formatter(
        writer, JsNumbers,
    ))
}
