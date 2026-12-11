use tiacore_core::canonical::cmp_utf16;
use tiacore_wire::runtime_graph::{CachedTestResult, TiaRuntimeGraph};

use crate::{
    coverage::{clone_graph, prune_coverage_maps},
    merge::merge_families_with,
};

fn same_result(left: Option<&CachedTestResult>, right: Option<&CachedTestResult>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => {
            left.file == right.file
                && left.full_name == right.full_name
                && left.id == right.id
                && left.state == right.state
        }
        (None, None) => true,
        _ => false,
    }
}

pub fn merge_concurrent_graphs(
    expected: Option<&TiaRuntimeGraph>,
    current: &TiaRuntimeGraph,
    proposed: &TiaRuntimeGraph,
) -> Option<TiaRuntimeGraph> {
    if current.schema != proposed.schema
        || current.fingerprint != proposed.fingerprint
        || current.complete != proposed.complete
        || current.coverage_complete != proposed.coverage_complete
        || current.baseline != proposed.baseline
        || current.partition != proposed.partition
    {
        return None;
    }

    let mut merged = clone_graph(current);
    if !merge_families_with(expected, &mut merged, proposed, same_result) {
        return None;
    }
    merged.coverage_maps.extend(proposed.coverage_maps.clone());
    prune_coverage_maps(&mut merged);
    if cmp_utf16(&proposed.updated_at, &current.updated_at).is_gt() {
        merged.updated_at.clone_from(&proposed.updated_at);
    }
    Some(merged)
}
