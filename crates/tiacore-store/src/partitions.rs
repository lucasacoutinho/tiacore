use std::path::{Path, PathBuf};

use serde_json::json;
use tiacore_wire::{
    canonical::sha256_hex,
    ports::{GraphCommit, GraphCommitResult, GraphStore},
    runtime_graph::{Baseline, RuntimePartition, TiaRuntimeGraph},
    TiaError,
};

use crate::{json::stringify, merge::merge_partitioned_graphs};

fn trim_js(value: &str) -> &str {
    value.trim_matches(|ch| {
        matches!(ch,
        '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}'
        | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}'
        | '\u{205f}' | '\u{3000}' | '\u{feff}')
    })
}

pub fn partition_group(
    baseline: Option<&Baseline>,
    fingerprint: &str,
    total: i64,
    requested: Option<&str>,
) -> String {
    if let Some(group) = requested.map(trim_js).filter(|group| !group.is_empty()) {
        return group.to_owned();
    }
    let fields = json!({ "baseline": baseline, "fingerprint": fingerprint, "total": total });
    format!("local-{}", &sha256_hex(&stringify(&fields, false))[..20])
}

pub fn partition_cache_dir(cache_dir: impl AsRef<Path>, partition: &RuntimePartition) -> PathBuf {
    let group = partition.group.as_deref().unwrap_or("ungrouped");
    cache_dir
        .as_ref()
        .join("fragments")
        .join(&sha256_hex(group.as_bytes())[..24])
        .join(format!("{}-of-{}", partition.index, partition.total))
}

pub fn aggregate_local_partitions(
    store: &(impl GraphStore + ?Sized),
    cache_dir: &str,
    partition: &RuntimePartition,
) -> Result<Option<TiaRuntimeGraph>, TiaError> {
    let mut fragments = Vec::new();
    for index in 1..=partition.total {
        let path = partition_cache_dir(
            cache_dir,
            &RuntimePartition {
                index,
                ..partition.clone()
            },
        );
        let Some(directory) = path.to_str() else {
            return Ok(None);
        };
        let Some(graph) = store.read(directory).graph else {
            return Ok(None);
        };
        fragments.push(graph);
    }
    let Some(graph) = merge_partitioned_graphs(&fragments)? else {
        return Ok(None);
    };
    let expected = store.read(cache_dir);
    let result = store.commit(
        cache_dir,
        GraphCommit {
            expected: expected.graph,
            expected_digest: expected.digest,
            graph,
            lock_timeout_ms: None,
            stale_lock_ms: None,
        },
    )?;
    Ok(match result {
        GraphCommitResult::Committed { graph } | GraphCommitResult::Merged { graph } => Some(graph),
        GraphCommitResult::Conflict { .. } => None,
    })
}
