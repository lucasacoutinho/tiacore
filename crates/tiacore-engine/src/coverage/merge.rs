use std::collections::{BTreeMap, HashMap};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tiacore_wire::runtime_graph::{
    CoverageHits, CoverageRecord, CoverageTemplate, TiaRuntimeGraph,
};

use super::templates::{expand_coverage_hits, js_entries};
use crate::host_path::resolve_path;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FileCoverage {
    pub path: String,
    #[serde(flatten)]
    pub data: CoverageTemplate,
}

pub type CoverageMap = BTreeMap<String, FileCoverage>;

trait Counts: Clone {
    fn add(&mut self, other: &Self);
}

impl Counts for i64 {
    fn add(&mut self, other: &Self) {
        *self = self.saturating_add(*other);
    }
}

impl Counts for Vec<i64> {
    fn add(&mut self, other: &Self) {
        for (left, right) in self.iter_mut().zip(other) {
            left.add(right);
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct Location {
    start: (i64, i64),
    end: (i64, i64),
}

fn location(value: &Value) -> Option<Location> {
    let point = |key: &str| {
        let point = value.get(key)?;
        Some((point.get("line")?.as_i64()?, point.get("column")?.as_i64()?))
    };
    Some(Location {
        start: point("start")?,
        end: point("end")?,
    })
}

fn item_location(item: &Value) -> Option<Location> {
    location(item).or_else(|| item.get("loc").and_then(location))
}

fn nearest_hits<'a, C>(
    item: &Value,
    map: &'a [(String, &Value)],
    counters: &'a BTreeMap<String, C>,
) -> Option<&'a C> {
    let item = item_location(item)?;
    let mut nearest: Option<([i64; 4], &str)> = None;
    for (id, value) in map {
        let Some(outer) =
            item_location(value).filter(|outer| outer.start <= item.start && outer.end >= item.end)
        else {
            continue;
        };
        let distance = [
            item.start.0.saturating_sub(outer.start.0),
            item.start.1.saturating_sub(outer.start.1),
            outer.end.0.saturating_sub(item.end.0),
            outer.end.1.saturating_sub(item.end.1),
        ];
        if nearest.is_none_or(|(previous, _)| {
            distance[0] < previous[0]
                || (distance[0] == 0 && distance[1] < previous[1])
                || distance[2] < previous[2]
                || (distance[2] == 0 && distance[3] < previous[3])
        }) {
            nearest = Some((distance, id));
        }
    }
    counters.get(nearest?.1)
}

#[derive(Eq, Hash, PartialEq)]
enum ItemKey {
    Location(Location),
    Id(String),
}

fn by_location<C: Counts>(
    counts: &BTreeMap<String, C>,
    map: &Map<String, Value>,
    key: impl Fn(&Value) -> Option<Location>,
) -> IndexMap<ItemKey, (C, Value)> {
    let mut rows = IndexMap::with_capacity(counts.len());
    for (id, count) in js_entries(counts.iter().map(|(id, count)| (id.clone(), count))) {
        let item = map.get(&id).cloned().unwrap_or(Value::Null);
        let key = key(&item).map_or(ItemKey::Id(id), ItemKey::Location);
        rows.insert(key, (count.clone(), item));
    }
    rows
}

fn merge_counters<C: Counts>(
    left: &mut BTreeMap<String, C>,
    left_map: &mut Map<String, Value>,
    right: &BTreeMap<String, C>,
    right_map: &Map<String, Value>,
    key: impl Fn(&Value) -> Option<Location> + Copy,
) {
    let a = by_location(left, left_map, key);
    let b = by_location(right, right_map, key);
    let a_map = js_entries(left_map.iter().map(|(id, item)| (id.clone(), item)));
    let b_map = js_entries(right_map.iter().map(|(id, item)| (id.clone(), item)));
    let mut merged = Vec::new();
    for (key, (count, item)) in &a {
        let mut count = count.clone();
        if let Some(other) = b
            .get(key)
            .map(|row| &row.0)
            .or_else(|| nearest_hits(item, &b_map, right))
        {
            count.add(other);
        }
        merged.push((count, item.clone()));
    }
    for (key, (mut count, item)) in b {
        if a.contains_key(&key) {
            continue;
        }
        if let Some(other) = nearest_hits(&item, &a_map, left) {
            count.add(other);
        }
        merged.push((count, item));
    }
    left.clear();
    left_map.clear();
    for (index, (count, item)) in merged.into_iter().enumerate() {
        let id = index.to_string();
        left.insert(id.clone(), count);
        left_map.insert(id, item);
    }
}

fn merge_file(left: &mut CoverageTemplate, right: &CoverageTemplate) {
    merge_counters(
        &mut left.s,
        &mut left.statement_map,
        &right.s,
        &right.statement_map,
        location,
    );
    merge_counters(
        &mut left.f,
        &mut left.fn_map,
        &right.f,
        &right.fn_map,
        |item| item.get("loc").and_then(location),
    );
    merge_counters(
        &mut left.b,
        &mut left.branch_map,
        &right.b,
        &right.branch_map,
        |item| item.pointer("/locations/0").and_then(location),
    );
}

pub fn merged_graph_coverage(graph: &TiaRuntimeGraph, root: &str) -> CoverageMap {
    merge_coverage_records(
        root,
        &graph.coverage_maps,
        graph
            .collection_coverage
            .values()
            .chain(graph.test_coverage.values()),
    )
}

/// Sum sparse counters by file and template before expanding each template.
pub fn merge_coverage_records<'a>(
    root: &str,
    templates: &BTreeMap<String, CoverageTemplate>,
    records: impl IntoIterator<Item = &'a CoverageRecord>,
) -> CoverageMap {
    let mut totals = Vec::<(&str, CoverageHits)>::new();
    let mut positions = HashMap::new();
    for record in records {
        for (path, hits) in record {
            let index = *positions
                .entry((path.as_str(), hits.map.as_str()))
                .or_insert_with(|| {
                    let position = totals.len();
                    totals.push((
                        path,
                        CoverageHits {
                            map: hits.map.clone(),
                            b: BTreeMap::new(),
                            f: BTreeMap::new(),
                            s: BTreeMap::new(),
                        },
                    ));
                    position
                });
            let total = &mut totals[index].1;
            for (name, count) in &hits.s {
                total.s.entry(name.clone()).or_default().add(count);
            }
            for (name, count) in &hits.f {
                total.f.entry(name.clone()).or_default().add(count);
            }
            for (name, counts) in &hits.b {
                let current = total.b.entry(name.clone()).or_default();
                current.resize(current.len().max(counts.len()), 0);
                current.add(counts);
            }
        }
    }
    let mut files = CoverageMap::new();
    for (file, hits) in totals {
        let Some(template) = templates.get(&hits.map) else {
            continue;
        };
        let file = resolve_path(root, file);
        let data = expand_coverage_hits(template, &hits);
        files
            .entry(file.clone())
            .and_modify(|coverage| merge_file(&mut coverage.data, &data))
            .or_insert_with(|| FileCoverage { path: file, data });
    }
    files
}
