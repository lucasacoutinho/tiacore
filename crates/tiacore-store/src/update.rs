use std::{
    collections::{BTreeMap, HashSet},
    path::{self, Component, Path, PathBuf},
};

use tiacore_core::canonical::{dedup_sorted_utf16, sort_utf16};
use tiacore_wire::runtime_graph::{
    Baseline, CachedTestResult, Counters, CoverageRecord, CoverageTemplate, RuntimePartition,
    TestEdgeRecord, TiaRuntimeGraph, GRAPH_SCHEMA_VERSION,
};

use crate::coverage::prune_coverage_maps;

#[derive(Clone, Debug)]
pub struct GraphHeader {
    pub baseline: Baseline,
    pub complete: bool,
    pub coverage_complete: bool,
    pub fingerprint: String,
    pub partition: Option<RuntimePartition>,
    pub updated_at: String,
}

pub struct GraphUpdateInput<'a> {
    pub collection_coverage: Option<BTreeMap<String, CoverageRecord>>,
    pub collection_files: Option<BTreeMap<String, Vec<String>>>,
    pub coverage_maps: BTreeMap<String, CoverageTemplate>,
    pub executed_files: Vec<String>,
    pub fallback_edges: BTreeMap<String, Vec<String>>,
    pub fully_executed_files: Vec<String>,
    pub header: GraphHeader,
    pub present_files: Vec<String>,
    pub previous: Option<&'a TiaRuntimeGraph>,
    pub results: BTreeMap<String, CachedTestResult>,
    pub root: &'a Path,
    pub test_coverage: BTreeMap<String, CoverageRecord>,
    pub test_edges: BTreeMap<String, TestEdgeRecord>,
}

impl<'a> GraphUpdateInput<'a> {
    pub fn new(root: &'a Path, header: GraphHeader) -> Self {
        Self {
            collection_coverage: None,
            collection_files: None,
            coverage_maps: BTreeMap::new(),
            executed_files: Vec::new(),
            fallback_edges: BTreeMap::new(),
            fully_executed_files: Vec::new(),
            header,
            present_files: Vec::new(),
            previous: None,
            results: BTreeMap::new(),
            root,
            test_coverage: BTreeMap::new(),
            test_edges: BTreeMap::new(),
        }
    }
}

pub fn empty_graph() -> TiaRuntimeGraph {
    TiaRuntimeGraph {
        baseline: Baseline {
            sha: String::new(),
            source: None,
            working_tree: BTreeMap::new(),
        },
        collection_coverage: BTreeMap::new(),
        collection_files: BTreeMap::new(),
        complete: false,
        coverage_complete: false,
        coverage_maps: BTreeMap::new(),
        edges: BTreeMap::new(),
        fingerprint: String::new(),
        partition: None,
        results: BTreeMap::new(),
        schema: GRAPH_SCHEMA_VERSION,
        test_coverage: BTreeMap::new(),
        test_edges: BTreeMap::new(),
        updated_at: String::new(),
    }
}

fn delete_file_records(graph: &mut TiaRuntimeGraph, files: &HashSet<&str>) {
    if files.is_empty() {
        return;
    }
    let ids: HashSet<_> = graph
        .results
        .iter()
        .filter(|(_, result)| files.contains(result.file.as_str()))
        .map(|(id, _)| id.clone())
        .chain(
            graph
                .test_edges
                .iter()
                .filter(|(_, edge)| files.contains(edge.file.as_str()))
                .map(|(id, _)| id.clone()),
        )
        .collect();
    for id in ids {
        graph.results.remove(&id);
        graph.test_edges.remove(&id);
        graph.test_coverage.remove(&id);
    }
}

fn sort_unique(paths: &mut Vec<String>) {
    sort_utf16(paths);
    dedup_sorted_utf16(paths);
}

fn max_counters(previous: &mut Counters, observed: Counters) {
    for (key, count) in observed {
        let before = previous.entry(key).or_default();
        *before = count.max(*before);
    }
}

fn merge_collection_coverage(previous: &mut CoverageRecord, observed: CoverageRecord) {
    for (path, hits) in observed {
        if let Some(old) = previous.get_mut(&path)
            && old.map == hits.map
        {
            for (id, mut counts) in hits.b {
                let before = old.b.entry(id).or_default();
                for (index, count) in counts.iter_mut().enumerate() {
                    *count = (*count).max(before.get(index).copied().unwrap_or(0));
                }
                *before = counts;
            }
            max_counters(&mut old.f, hits.f);
            max_counters(&mut old.s, hits.s);
        } else {
            previous.insert(path, hits);
        }
    }
}

fn update_collection(
    graph: &mut TiaRuntimeGraph,
    input: &mut GraphUpdateInput<'_>,
    file: &str,
    full: bool,
    ids: &[String],
) {
    if let Some(observed) = &mut input.collection_coverage {
        let coverage = observed.remove(file).unwrap_or_default();
        let previous = graph
            .collection_coverage
            .entry(file.to_owned())
            .or_default();
        if full {
            *previous = coverage;
        } else {
            merge_collection_coverage(previous, coverage);
        }
    }
    let Some(observed) = &mut input.collection_files else {
        return;
    };
    let mut collection = observed.remove(file).unwrap_or_default();
    if !full && let Some(previous) = graph.collection_files.get(file) {
        collection.extend_from_slice(previous);
    }
    sort_unique(&mut collection);
    if collection.is_empty() {
        graph.collection_files.remove(file);
        return;
    }
    for id in ids {
        let edge = graph
            .test_edges
            .get_mut(id)
            .expect("ids come from the test edges");
        edge.files.extend_from_slice(&collection);
        sort_unique(&mut edge.files);
    }
    graph.collection_files.insert(file.to_owned(), collection);
}

fn observe_files(graph: &mut TiaRuntimeGraph, input: &mut GraphUpdateInput<'_>) {
    let executed: HashSet<_> = std::mem::take(&mut input.executed_files)
        .into_iter()
        .collect();
    if executed.is_empty() {
        return;
    }
    let full: HashSet<_> = std::mem::take(&mut input.fully_executed_files)
        .into_iter()
        .collect();
    let mut ids_by_file = BTreeMap::<String, Vec<String>>::new();
    for (id, edge) in &graph.test_edges {
        if executed.contains(&edge.file) {
            ids_by_file
                .entry(edge.file.clone())
                .or_default()
                .push(id.clone());
        }
    }

    for file in executed {
        let ids = ids_by_file.get(&file).map_or(&[][..], Vec::as_slice);
        update_collection(graph, input, &file, full.contains(&file), ids);
        let mut dependencies: Vec<_> = ids
            .iter()
            .flat_map(|id| graph.test_edges[id].files.iter().cloned())
            .collect();
        if dependencies.is_empty() {
            dependencies = input
                .fallback_edges
                .remove(&file)
                .or_else(|| graph.edges.remove(&file))
                .unwrap_or_else(|| vec![file.clone()]);
        } else {
            dependencies.push(file.clone());
            sort_unique(&mut dependencies);
        }
        graph.edges.insert(file, dependencies);
    }
}

fn file_present(root: &Path, file: &str) -> bool {
    let Ok(absolute) = path::absolute(root.join(file)) else {
        return false;
    };
    let mut resolved = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => (),
            component => resolved.push(component),
        }
    }
    resolved.try_exists().unwrap_or(false)
}

/// Folds one run's evidence into a new graph and stamps every header field.
pub fn update_runtime_graph(mut input: GraphUpdateInput<'_>) -> TiaRuntimeGraph {
    let mut graph = input.previous.cloned().unwrap_or_else(empty_graph);
    let full = input
        .fully_executed_files
        .iter()
        .map(String::as_str)
        .collect();
    delete_file_records(&mut graph, &full);

    graph.results.append(&mut input.results);
    graph.test_edges.append(&mut input.test_edges);
    graph.coverage_maps.append(&mut input.coverage_maps);
    graph.test_coverage.append(&mut input.test_coverage);
    observe_files(&mut graph, &mut input);

    let known: HashSet<_> = input.present_files.iter().map(String::as_str).collect();
    let mut missing = Vec::new();
    graph.edges.retain(|file, _| {
        let present = known.contains(file.as_str()) || file_present(input.root, file);
        if !present {
            missing.push(file.clone());
        }
        present
    });
    let missing: HashSet<_> = missing.iter().map(String::as_str).collect();
    graph
        .collection_coverage
        .retain(|file, _| !missing.contains(file.as_str()));
    graph
        .collection_files
        .retain(|file, _| !missing.contains(file.as_str()));
    delete_file_records(&mut graph, &missing);
    prune_coverage_maps(&mut graph);

    let header = input.header;
    graph.baseline = header.baseline;
    graph.complete = header.complete;
    graph.coverage_complete = header.coverage_complete;
    graph.fingerprint = header.fingerprint;
    graph.partition = header.partition;
    graph.schema = GRAPH_SCHEMA_VERSION;
    graph.updated_at = header.updated_at;
    graph
}
