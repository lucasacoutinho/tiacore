use std::collections::HashSet;

use tiacore_wire::runtime_graph::{CoverageTemplate, TiaRuntimeGraph};

use crate::json::same_object_order;

pub use crate::update::empty_graph;

pub fn referenced_coverage_maps(graph: &TiaRuntimeGraph) -> HashSet<&str> {
    [&graph.collection_coverage, &graph.test_coverage]
        .into_iter()
        .flat_map(|table| table.values())
        .flat_map(|record| record.values())
        .map(|hits| hits.map.as_str())
        .collect()
}

pub fn prune_coverage_maps(graph: &mut TiaRuntimeGraph) {
    let mut maps = std::mem::take(&mut graph.coverage_maps);
    let referenced = referenced_coverage_maps(graph);
    maps.retain(|id, _| referenced.contains(id.as_str()));
    graph.coverage_maps = maps;
}

pub fn clone_graph(graph: &TiaRuntimeGraph) -> TiaRuntimeGraph {
    graph.clone()
}

pub(crate) fn same_template(left: &CoverageTemplate, right: &CoverageTemplate) -> bool {
    left.b == right.b
        && left.f == right.f
        && left.s == right.s
        && same_object_order(&left.branch_map, &right.branch_map)
        && same_object_order(&left.fn_map, &right.fn_map)
        && same_object_order(&left.statement_map, &right.statement_map)
}
