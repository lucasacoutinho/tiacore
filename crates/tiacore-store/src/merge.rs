use std::collections::BTreeMap;

use tiacore_core::canonical::cmp_utf16;
use tiacore_wire::{
    runtime_graph::{CachedTestResult, TiaRuntimeGraph},
    TiaError,
};

use crate::{
    coverage::{empty_graph, prune_coverage_maps},
    segments::graph_generation,
};

fn merge_records<T: Clone>(
    expected: Option<&BTreeMap<String, T>>,
    current: &mut BTreeMap<String, T>,
    proposed: &BTreeMap<String, T>,
    equivalent: impl Fn(Option<&T>, Option<&T>) -> bool,
) -> bool {
    for (key, ours) in proposed {
        let before = expected.and_then(|base| base.get(key));
        if equivalent(Some(ours), before) {
            continue;
        }
        let theirs = current.get(key);
        if !equivalent(theirs, before) && !equivalent(Some(ours), theirs) {
            return false;
        }
        current.insert(key.clone(), ours.clone());
    }
    for (key, before) in expected.into_iter().flatten() {
        if proposed.contains_key(key) {
            continue;
        }
        if let Some(theirs) = current.get(key)
            && !equivalent(Some(theirs), Some(before))
        {
            return false;
        }
        current.remove(key);
    }
    true
}

fn exact<T: PartialEq>(left: Option<&T>, right: Option<&T>) -> bool {
    left == right
}

/// Applies changes to keyed families. On conflict, earlier changes may already be applied.
pub fn merge_families(
    expected: Option<&TiaRuntimeGraph>,
    current: &mut TiaRuntimeGraph,
    proposed: &TiaRuntimeGraph,
) -> bool {
    merge_families_with(expected, current, proposed, exact)
}

pub(crate) fn merge_families_with(
    expected: Option<&TiaRuntimeGraph>,
    current: &mut TiaRuntimeGraph,
    proposed: &TiaRuntimeGraph,
    same_result: impl Fn(Option<&CachedTestResult>, Option<&CachedTestResult>) -> bool,
) -> bool {
    macro_rules! merge {
        ($field:ident, $same:expr) => {
            merge_records(
                expected.map(|graph| &graph.$field),
                &mut current.$field,
                &proposed.$field,
                $same,
            )
        };
    }
    merge!(collection_coverage, exact)
        && merge!(collection_files, exact)
        && merge!(edges, exact)
        && merge!(results, same_result)
        && merge!(test_coverage, exact)
        && merge!(test_edges, exact)
}

#[derive(Debug, PartialEq)]
pub struct PartitionMerge {
    pub graph: TiaRuntimeGraph,
    /// Input positions by partition index. The last identical duplicate wins.
    pub used: Vec<usize>,
}

pub fn merge_partitioned_fragments(
    fragments: &[TiaRuntimeGraph],
) -> Result<Option<PartitionMerge>, TiaError> {
    let Some(first) = fragments.first() else {
        return Ok(None);
    };
    let Some(identity) = &first.partition else {
        return Ok(None);
    };
    let Ok(total) = usize::try_from(identity.total) else {
        return Ok(None);
    };
    if total == 0 {
        return Ok(None);
    }

    let mut slots = BTreeMap::<i64, (usize, &TiaRuntimeGraph)>::new();
    for (position, fragment) in fragments.iter().enumerate() {
        let Some(partition) = &fragment.partition else {
            continue;
        };
        if partition.total != identity.total
            || partition.group != identity.group
            || !(1..=identity.total).contains(&partition.index)
            || fragment.complete
            || fragment.fingerprint != first.fingerprint
            || fragment.baseline != first.baseline
        {
            continue;
        }
        if let Some((_, previous)) = slots.insert(partition.index, (position, fragment))
            && graph_generation(previous)? != graph_generation(fragment)?
        {
            return Ok(None);
        }
    }
    if slots.len() != total {
        return Ok(None);
    }

    let mut merged = TiaRuntimeGraph {
        baseline: first.baseline.clone(),
        fingerprint: first.fingerprint.clone(),
        schema: first.schema,
        complete: true,
        coverage_complete: true,
        ..empty_graph()
    };
    let mut used = Vec::with_capacity(total);
    for (position, fragment) in slots.into_values() {
        if !merge_families(None, &mut merged, fragment) {
            return Ok(None);
        }
        merged.coverage_maps.extend(fragment.coverage_maps.clone());
        merged.coverage_complete &= fragment.coverage_complete;
        if cmp_utf16(&fragment.updated_at, &merged.updated_at).is_gt() {
            merged.updated_at.clone_from(&fragment.updated_at);
        }
        used.push(position);
    }
    prune_coverage_maps(&mut merged);
    Ok(Some(PartitionMerge {
        graph: merged,
        used,
    }))
}

pub fn merge_partitioned_graphs(
    fragments: &[TiaRuntimeGraph],
) -> Result<Option<TiaRuntimeGraph>, TiaError> {
    Ok(merge_partitioned_fragments(fragments)?.map(|merge| merge.graph))
}
