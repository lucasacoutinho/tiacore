use std::{
    collections::{BTreeMap, HashMap},
    sync::LazyLock,
};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tiacore_wire::runtime_graph::{
    BranchCounters, Counters, CoverageHits, CoverageRecord, CoverageTemplate,
};

use crate::{baseline::fingerprint::hash_bytes, host_path::tracked_file};

static INSTRUMENTATION_HASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bvar hash\s*=\s*"([0-9a-f]+)""#).unwrap());

pub fn instrumentation_hash(instrumented: &str) -> Option<&str> {
    Some(
        INSTRUMENTATION_HASH
            .captures(instrumented)?
            .get(1)?
            .as_str(),
    )
}

pub fn coverage_template(file: &CoverageTemplate) -> CoverageTemplate {
    CoverageTemplate {
        b: file
            .b
            .iter()
            .map(|(key, counts)| (key.clone(), vec![0; counts.len()]))
            .collect(),
        branch_map: file.branch_map.clone(),
        f: file.f.keys().map(|key| (key.clone(), 0)).collect(),
        fn_map: file.fn_map.clone(),
        s: file.s.keys().map(|key| (key.clone(), 0)).collect(),
        statement_map: file.statement_map.clone(),
    }
}

fn array_index(key: &str) -> Option<u32> {
    key.parse::<u32>()
        .ok()
        .filter(|index| *index != u32::MAX && index.to_string() == key)
}

pub(super) fn js_entries<T>(items: impl IntoIterator<Item = (String, T)>) -> Vec<(String, T)> {
    let mut entries: Vec<_> = items.into_iter().collect();
    entries.sort_by_key(|(key, _)| array_index(key).unwrap_or(u32::MAX));
    entries
}

/// JSON.stringify orders array-index keys numerically and keeps all other
/// properties in insertion order, including nested Istanbul locations.
fn write_js_json(value: Value, json: &mut String) {
    match value {
        Value::Object(map) => {
            json.push('{');
            for (index, (key, item)) in js_entries(map).into_iter().enumerate() {
                if index > 0 {
                    json.push(',');
                }
                json.push_str(&serde_json::to_string(&key).expect("serializing a JSON key"));
                json.push(':');
                write_js_json(item, json);
            }
            json.push('}');
        }
        Value::Array(items) => {
            json.push('[');
            for (index, item) in items.into_iter().enumerate() {
                if index > 0 {
                    json.push(',');
                }
                write_js_json(item, json);
            }
            json.push(']');
        }
        Value::Number(number) => {
            json.push_str(
                ryu_js::Buffer::new().format_finite(number.as_f64().expect("finite JSON number")),
            );
        }
        other => json.push_str(&other.to_string()),
    }
}

pub fn coverage_map_id(template: &CoverageTemplate) -> String {
    let mut json = String::new();
    write_js_json(
        serde_json::to_value(template).expect("serializing a coverage template"),
        &mut json,
    );
    hash_bytes(json)
}

pub fn expand_coverage_hits(template: &CoverageTemplate, hits: &CoverageHits) -> CoverageTemplate {
    let mut file = template.clone();
    file.b.extend(hits.b.clone());
    file.f.extend(hits.f.clone());
    file.s.extend(hits.s.clone());
    file
}

pub fn compact_file_coverage(file: &CoverageTemplate) -> (CoverageTemplate, CoverageHits) {
    let template = coverage_template(file);
    let hits = CoverageHits {
        b: file
            .b
            .iter()
            .filter(|(_, counts)| counts.iter().any(|count| *count > 0))
            .map(|(key, counts)| (key.clone(), counts.clone()))
            .collect(),
        f: positive(&file.f),
        map: coverage_map_id(&template),
        s: positive(&file.s),
    };
    (template, hits)
}

fn positive(counters: &Counters) -> Counters {
    counters
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(key, count)| (key.clone(), *count))
        .collect()
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProbeCounters {
    pub b: BranchCounters,
    pub f: Counters,
    pub hash: String,
    pub s: Counters,
}

pub type ProbeCounterMap = BTreeMap<String, ProbeCounters>;

#[derive(Default)]
pub struct CoverageTemplates {
    by_hash: HashMap<String, String>,
    by_id: BTreeMap<String, CoverageTemplate>,
}

impl CoverageTemplates {
    pub fn register(&mut self, instrumented: &str, coverage: &CoverageTemplate) {
        let Some(hash) =
            instrumentation_hash(instrumented).filter(|hash| !self.by_hash.contains_key(*hash))
        else {
            return;
        };
        let template = coverage_template(coverage);
        let id = coverage_map_id(&template);
        self.by_hash.insert(hash.to_owned(), id.clone());
        self.by_id.entry(id).or_insert(template);
    }

    pub fn unknown_files(
        &self,
        root: &str,
        counters: &ProbeCounterMap,
        repository_root: &str,
    ) -> Vec<String> {
        counters
            .iter()
            .filter(|(path, file)| {
                !self.by_hash.contains_key(&file.hash)
                    && tracked_file(root, path, repository_root).is_some()
            })
            .map(|(path, _)| path.clone())
            .collect()
    }

    pub fn record(
        &self,
        root: &str,
        counters: &ProbeCounterMap,
        repository_root: &str,
    ) -> CoverageRecord {
        counters
            .iter()
            .filter_map(|(path, file)| {
                let map = self.by_hash.get(&file.hash)?.clone();
                let path = tracked_file(root, path, repository_root)?;
                Some((
                    path,
                    CoverageHits {
                        b: file.b.clone(),
                        f: file.f.clone(),
                        map,
                        s: file.s.clone(),
                    },
                ))
            })
            .collect()
    }

    pub fn maps<'a>(
        &self,
        records: impl IntoIterator<Item = &'a CoverageRecord>,
    ) -> BTreeMap<String, CoverageTemplate> {
        let mut maps = BTreeMap::new();
        for hits in records.into_iter().flat_map(|record| record.values()) {
            if let Some(template) = self.by_id.get(&hits.map) {
                maps.entry(hits.map.clone())
                    .or_insert_with(|| template.clone());
            }
        }
        maps
    }
}
