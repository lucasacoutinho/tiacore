use std::{sync::Barrier, thread};

use tempfile::tempdir;
use tiacore_store::{
    coverage::empty_graph,
    lock::{LockOptions, StateLock},
    merge::{merge_partitioned_fragments, merge_partitioned_graphs},
    partitions::{aggregate_local_partitions, partition_cache_dir},
    state_files::NO_GRAPH,
    FileGraphStore, MemoryGraphStore,
};
use tiacore_wire::{
    ports::{GraphCommit, GraphCommitResult, GraphStore, StoredGraph},
    runtime_graph::{CachedTestResult, CachedTestState, RuntimePartition, TiaRuntimeGraph},
};

fn result(id: &str) -> CachedTestResult {
    CachedTestResult {
        duration: None,
        file: format!("test/{id}.ts"),
        full_name: id.to_owned(),
        id: id.to_owned(),
        state: CachedTestState::Passed,
    }
}

fn base() -> TiaRuntimeGraph {
    let mut graph = empty_graph();
    graph.baseline.sha = "old".into();
    graph.fingerprint = "fp".into();
    for id in ["a", "b"] {
        graph.results.insert(id.into(), result(id));
    }
    graph
}

fn offer(expected: &StoredGraph, graph: TiaRuntimeGraph) -> GraphCommit {
    GraphCommit {
        expected: expected.graph.clone(),
        expected_digest: expected.digest.clone(),
        graph,
        lock_timeout_ms: None,
        stale_lock_ms: None,
    }
}

fn changed(base: &StoredGraph, edit: impl FnOnce(&mut TiaRuntimeGraph)) -> TiaRuntimeGraph {
    let mut graph = base.graph.clone().unwrap();
    edit(&mut graph);
    graph
}

fn check_concurrent(store: &(dyn GraphStore + Sync), cache: &str) {
    assert!(matches!(
        store.commit(cache, offer(&NO_GRAPH, base())).unwrap(),
        GraphCommitResult::Committed { .. }
    ));
    let expected = store.read(cache);
    let barrier = Barrier::new(4);
    let commits = thread::scope(|scope| {
        let mut tasks = Vec::new();
        for index in 1..=4 {
            let proposal = changed(&expected, |g| {
                let id = format!("new-{index}");
                g.results.insert(id.clone(), result(&id));
                g.updated_at = format!("updated-{index}");
            });
            let commit = offer(&expected, proposal);
            let barrier = &barrier;
            tasks.push(scope.spawn(move || {
                barrier.wait();
                store.commit(cache, commit).unwrap()
            }));
        }
        tasks
            .into_iter()
            .map(|task| task.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        commits
            .iter()
            .filter(|commit| matches!(commit, GraphCommitResult::Committed { .. }))
            .count(),
        1
    );
    assert_eq!(
        commits
            .iter()
            .filter(|commit| matches!(commit, GraphCommitResult::Merged { .. }))
            .count(),
        3
    );
    let held = store.read(cache).graph.unwrap();
    assert_eq!(held.results.len(), 6);
    assert_eq!(held.updated_at, "updated-4");
}

fn check_reconciliation(store: &dyn GraphStore, cache: &str) {
    store.commit(cache, offer(&NO_GRAPH, base())).unwrap();
    let expected = store.read(cache);
    let first = changed(&expected, |graph| {
        let entry = graph.results.get_mut("a").unwrap();
        entry.state = CachedTestState::Failed;
        entry.duration = Some(5.0);
        graph.updated_at = "2".into();
    });
    store.commit(cache, offer(&expected, first)).unwrap();

    let conflicting = changed(&expected, |graph| {
        graph.results.get_mut("a").unwrap().state = CachedTestState::Skipped;
    });
    let conflict = store.commit(cache, offer(&expected, conflicting)).unwrap();
    assert_eq!(
        conflict,
        GraphCommitResult::Conflict {
            graph: store.read(cache).graph
        }
    );

    let agreeing = changed(&expected, |graph| {
        let entry = graph.results.get_mut("a").unwrap();
        entry.state = CachedTestState::Failed;
        entry.duration = Some(9.0);
        graph.results.remove("b");
        graph.updated_at = "1".into();
    });
    let GraphCommitResult::Merged { graph } =
        store.commit(cache, offer(&expected, agreeing)).unwrap()
    else {
        panic!("both writers agreed on the result state");
    };
    assert!(!graph.results.contains_key("b"));
    assert_eq!(graph.results["a"].duration, Some(9.0));
    assert_eq!(graph.updated_at, "2");

    let timed = changed(&expected, |graph| {
        graph.results.get_mut("a").unwrap().duration = Some(99.0);
    });
    let GraphCommitResult::Merged { graph } = store.commit(cache, offer(&expected, timed)).unwrap()
    else {
        panic!("duration alone cannot conflict");
    };
    assert_eq!(graph.results["a"].duration, Some(9.0));

    let mut forged = offer(&expected, base());
    forged.expected.as_mut().unwrap().fingerprint = "forged".into();
    assert_eq!(
        store.commit(cache, forged).unwrap(),
        GraphCommitResult::Conflict {
            graph: Some(graph.clone())
        }
    );

    let mismatched = changed(&expected, |graph| graph.baseline.sha = "different".into());
    assert_eq!(
        store.commit(cache, offer(&expected, mismatched)).unwrap(),
        GraphCommitResult::Conflict { graph: Some(graph) }
    );

    store.purge(cache).unwrap();
    assert_eq!(
        store.commit(cache, offer(&expected, base())).unwrap(),
        GraphCommitResult::Conflict { graph: None }
    );
    assert_eq!(store.read(cache), NO_GRAPH);
}

#[test]
fn both_stores_serialize_concurrent_disjoint_commits() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<FileGraphStore>();
    assert_send_sync::<MemoryGraphStore>();

    let dir = tempdir().unwrap();
    check_concurrent(&FileGraphStore::new(), dir.path().to_str().unwrap());
    check_concurrent(&MemoryGraphStore::new(), "transactions");
}

#[test]
fn both_stores_follow_the_three_way_commit_contract() {
    let dir = tempdir().unwrap();
    check_reconciliation(&FileGraphStore::new(), dir.path().to_str().unwrap());
    check_reconciliation(&MemoryGraphStore::new(), "transactions");
}

#[test]
fn file_store_timeout_reports_conflict_without_changing_state() {
    let dir = tempdir().unwrap();
    let cache = dir.path().to_str().unwrap();
    let store = FileGraphStore::new();
    store.commit(cache, offer(&NO_GRAPH, base())).unwrap();
    let expected = store.read(cache);
    let _held = StateLock::acquire(cache, LockOptions::default())
        .unwrap()
        .unwrap();
    let mut waiting = offer(
        &expected,
        changed(&expected, |graph| graph.fingerprint = "next".into()),
    );
    waiting.lock_timeout_ms = Some(20);
    assert_eq!(
        store.commit(cache, waiting).unwrap(),
        GraphCommitResult::Conflict {
            graph: expected.graph.clone()
        }
    );
    assert_eq!(store.read(cache), expected);
}

#[test]
fn both_stores_treat_stale_schemas_as_misses() {
    let dir = tempdir().unwrap();
    for (store, cache) in [
        (
            &FileGraphStore::new() as &dyn GraphStore,
            dir.path().to_str().unwrap(),
        ),
        (&MemoryGraphStore::new() as &dyn GraphStore, "stale"),
    ] {
        let graph = TiaRuntimeGraph {
            schema: 6,
            ..base()
        };
        store.commit(cache, offer(&NO_GRAPH, graph)).unwrap();
        assert_eq!(store.read(cache), NO_GRAPH);
        assert!(matches!(
            store.commit(cache, offer(&NO_GRAPH, base())).unwrap(),
            GraphCommitResult::Committed { .. }
        ));
    }
}

fn fragment(index: i64) -> TiaRuntimeGraph {
    let id = format!("case-{index}");
    let mut graph = TiaRuntimeGraph {
        partition: Some(RuntimePartition {
            group: Some("shards".into()),
            index,
            total: 2,
        }),
        coverage_complete: index == 1,
        updated_at: format!("2026-01-0{index}"),
        ..empty_graph()
    };
    graph.results.insert(id.clone(), result(&id));
    graph
}

#[test]
fn partition_merge_orders_slots_and_uses_the_last_identical_duplicate() {
    let one = fragment(1);
    let two = fragment(2);
    let merged = merge_partitioned_fragments(&[two.clone(), one.clone(), two])
        .unwrap()
        .unwrap();
    assert_eq!(merged.used, [1, 2]);
    assert!(merged.graph.complete);
    assert!(!merged.graph.coverage_complete);
    assert!(merged.graph.partition.is_none());
    assert_eq!(merged.graph.updated_at, "2026-01-02");
    assert_eq!(
        merged
            .graph
            .results
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["case-1", "case-2"]
    );
}

#[test]
fn partition_merge_rejects_missing_incompatible_and_conflicting_slots() {
    let one = fragment(1);
    let two = fragment(2);
    let mut wrong_baseline = two.clone();
    wrong_baseline.baseline.sha = "other".into();
    let wrong_fingerprint = TiaRuntimeGraph {
        fingerprint: "other".into(),
        ..two.clone()
    };
    let mut wrong_group = two.clone();
    wrong_group.partition.as_mut().unwrap().group = None;
    let invalid_index = fragment(3);
    let complete = TiaRuntimeGraph {
        complete: true,
        ..two.clone()
    };
    for incompatible in [
        wrong_baseline,
        wrong_fingerprint,
        wrong_group,
        invalid_index,
        complete,
    ] {
        assert_eq!(
            merge_partitioned_graphs(&[one.clone(), incompatible.clone()]).unwrap(),
            None
        );
        assert!(
            merge_partitioned_graphs(&[one.clone(), incompatible, two.clone()])
                .unwrap()
                .is_some()
        );
    }

    assert_eq!(merge_partitioned_graphs(&[]).unwrap(), None);
    assert_eq!(
        merge_partitioned_graphs(std::slice::from_ref(&one)).unwrap(),
        None
    );
    let duplicate = TiaRuntimeGraph {
        updated_at: "different".into(),
        ..one.clone()
    };
    assert_eq!(
        merge_partitioned_graphs(&[one.clone(), duplicate, two.clone()]).unwrap(),
        None
    );
    let mut overlapping = two;
    overlapping
        .results
        .insert("case-1".into(), result("different"));
    assert_eq!(merge_partitioned_graphs(&[one, overlapping]).unwrap(), None);
}

fn check_aggregation(store: &dyn GraphStore, cache: &str) {
    let first = fragment(1);
    let second = fragment(2);
    let partition = first.partition.clone().unwrap();
    let dir = partition_cache_dir(cache, &partition);
    store
        .commit(dir.to_str().unwrap(), offer(&NO_GRAPH, first))
        .unwrap();
    assert_eq!(
        aggregate_local_partitions(store, cache, &partition).unwrap(),
        None
    );
    assert_eq!(store.read(cache), NO_GRAPH);
    let dir = partition_cache_dir(cache, second.partition.as_ref().unwrap());
    store
        .commit(dir.to_str().unwrap(), offer(&NO_GRAPH, second))
        .unwrap();
    let promoted = aggregate_local_partitions(store, cache, &partition)
        .unwrap()
        .unwrap();
    assert!(promoted.complete);
    assert_eq!(promoted.results.len(), 2);
    assert_eq!(store.read(cache).graph, Some(promoted));
}

#[test]
fn aggregates_local_partitions_only_when_all_slots_are_present() {
    let dir = tempdir().unwrap();
    check_aggregation(&FileGraphStore::new(), dir.path().to_str().unwrap());
    check_aggregation(&MemoryGraphStore::new(), "aggregate");
}
