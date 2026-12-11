use ephyra::gens;
use serde_json::json;
use tiacore_store::{
    coverage::empty_graph,
    merge::merge_partitioned_fragments,
    reconcile::merge_concurrent_graphs,
    segments::{
        assemble_graph, bucket_for, manifest_body, parse_manifest, parse_segment, serialize_graph,
        SegmentRecords, SEGMENT_DOMAINS,
    },
};
use tiacore_wire::runtime_graph::{parse_runtime_graph, RuntimePartition, TiaRuntimeGraph};

use crate::wire::runtime::{put_records, runtime_graphs, template, UPDATED_AT};

fn without_unused_maps(mut graph: TiaRuntimeGraph) -> TiaRuntimeGraph {
    let mut maps = std::mem::take(&mut graph.coverage_maps);
    maps.retain(|id, _| {
        [&graph.collection_coverage, &graph.test_coverage]
            .into_iter()
            .flat_map(|family| family.values().flatten())
            .any(|(_, hits)| hits.map == *id)
    });
    graph.coverage_maps = maps;
    graph
}

#[ephyra::test(config = crate::coverage_for("tiacore_store"))]
fn segmented_graph_roundtrips_with_exact_records_and_pruned_maps(
    #[ephyra(gen = runtime_graphs())] mut graph: TiaRuntimeGraph,
    multi_bucket: bool,
) {
    if multi_bucket {
        let first = "baseline/\u{10000}.ts";
        let second = "baseline/\u{e000}.ts";
        assert_ne!(bucket_for(first), bucket_for(second));
        graph
            .baseline
            .working_tree
            .insert(first.into(), "left".into());
        graph
            .baseline
            .working_tree
            .insert(second.into(), "right".into());
        graph
            .coverage_maps
            .insert("unreferenced-fixture".into(), template("fixture", 1));
    }

    let mut segments = Vec::new();
    let manifest = serialize_graph(&graph, |segment| {
        segments.push(segment);
        Ok(())
    })
    .unwrap();
    let parsed = parse_manifest(manifest_body(&manifest).unwrap()).unwrap();
    assert_eq!(parsed.generation(), manifest.generation());

    let records: SegmentRecords = SEGMENT_DOMAINS.map(|domain| {
        let references = parsed.references(domain).unwrap();
        assert_eq!(
            references.len(),
            segments
                .iter()
                .filter(|segment| segment.domain == domain)
                .count()
        );
        references
            .iter()
            .map(|reference| {
                let segment = segments
                    .iter()
                    .find(|segment| {
                        segment.domain == domain && segment.reference.bucket == reference.bucket
                    })
                    .unwrap();
                assert_eq!(&segment.reference, reference);
                parse_segment(&segment.body, domain, reference).unwrap()
            })
            .collect()
    });
    if multi_bucket {
        assert!(parsed.references("workingTree").unwrap().len() >= 2);
    }

    let assembled = assemble_graph(&parsed, records).unwrap();
    assert_eq!(
        parse_runtime_graph(&json!(assembled)).as_ref(),
        Some(&assembled)
    );
    assert_eq!(assembled, without_unused_maps(graph));
}

#[ephyra::test(config = crate::coverage_for("tiacore_store"))]
fn concurrent_disjoint_updates_preserve_both_writers(
    #[ephyra(gen = runtime_graphs())] mut base: TiaRuntimeGraph,
    count: i16,
) {
    let count = i64::from(count);
    put_records(&mut base, "left", count);
    put_records(&mut base, "right", count);

    let mut left = base.clone();
    put_records(&mut left, "left", count + 1);
    left.edges.remove("test/left.test.ts");
    left.updated_at.push('\u{e000}');

    let mut right = base.clone();
    put_records(&mut right, "right", count + 2);
    right.results.remove("test-right");
    right.updated_at.push('\u{10000}');

    let mut expected = base.clone();
    put_records(&mut expected, "left", count + 1);
    put_records(&mut expected, "right", count + 2);
    expected.edges.remove("test/left.test.ts");
    expected.results.remove("test-right");
    expected.updated_at.clone_from(&left.updated_at);
    let expected = without_unused_maps(expected);
    for (current, proposed) in [(&left, &right), (&right, &left)] {
        assert_eq!(
            merge_concurrent_graphs(Some(&base), current, proposed),
            Some(expected.clone())
        );
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_store"))]
fn concurrent_identical_updates_and_duration_differences_merge(
    #[ephyra(gen = runtime_graphs())] mut base: TiaRuntimeGraph,
    duration: i16,
) {
    put_records(&mut base, "fixture", 1);
    let mut left = base.clone();
    put_records(&mut left, "fixture", 2);
    let expected = without_unused_maps(left.clone());
    assert_eq!(
        merge_concurrent_graphs(Some(&base), &left, &left),
        Some(expected)
    );

    let mut right = left.clone();
    right.results.get_mut("test-fixture").unwrap().duration = Some(f64::from(duration) + 0.5);
    for (current, proposed) in [(&left, &right), (&right, &left)] {
        assert_eq!(
            merge_concurrent_graphs(Some(&base), current, proposed),
            Some(without_unused_maps(proposed.clone()))
        );
    }

    // With the same result in the common base, timing alone is not a new result.
    let mut current = base.clone();
    let mut proposed = base.clone();
    current.results.get_mut("test-fixture").unwrap().duration = None;
    proposed.results.get_mut("test-fixture").unwrap().duration = Some(f64::from(duration) + 0.5);
    assert_eq!(
        merge_concurrent_graphs(Some(&base), &current, &proposed),
        Some(without_unused_maps(current))
    );
}

type ChangeRecord = fn(&mut TiaRuntimeGraph, i64);

const CHANGE_KEYED_FAMILIES: [(&str, ChangeRecord); 6] = [
    ("collectionCoverage", |graph, count| {
        graph
            .collection_coverage
            .get_mut("test/fixture.test.ts")
            .unwrap()
            .get_mut("src/fixture-1.ts")
            .unwrap()
            .s
            .insert("1".into(), count);
    }),
    ("collectionFiles", |graph, count| {
        graph
            .collection_files
            .get_mut("test/fixture.test.ts")
            .unwrap()
            .push(count.to_string());
    }),
    ("edges", |graph, count| {
        graph
            .edges
            .get_mut("test/fixture.test.ts")
            .unwrap()
            .push(count.to_string());
    }),
    ("results", |graph, count| {
        graph.results.get_mut("test-fixture").unwrap().full_name = count.to_string();
    }),
    ("testCoverage", |graph, count| {
        graph
            .test_coverage
            .get_mut("test-fixture")
            .unwrap()
            .get_mut("src/fixture-1.ts")
            .unwrap()
            .s
            .insert("1".into(), count);
    }),
    ("testEdges", |graph, count| {
        graph
            .test_edges
            .get_mut("test-fixture")
            .unwrap()
            .files
            .push(count.to_string());
    }),
];

#[ephyra::test(config = crate::coverage_for("tiacore_store"))]
fn concurrent_conflicting_record_updates_fail_closed(
    #[ephyra(gen = runtime_graphs())] mut base: TiaRuntimeGraph,
    count: u16,
) {
    put_records(&mut base, "fixture", 1);
    for (family, edit) in CHANGE_KEYED_FAMILIES {
        let mut left = base.clone();
        let mut right = base.clone();
        edit(&mut left, i64::from(count) + 2);
        edit(&mut right, i64::from(count) + 3);
        assert!(
            merge_concurrent_graphs(Some(&base), &left, &right).is_none(),
            "{family}"
        );
    }
}

#[ephyra::test(gen = runtime_graphs(), config = crate::coverage_for("tiacore_store"))]
fn concurrent_identity_mismatches_fail_closed(base: TiaRuntimeGraph) {
    let edits: [fn(&mut TiaRuntimeGraph); 6] = [
        |graph| graph.schema ^= 1,
        |graph| graph.fingerprint.push('!'),
        |graph| graph.complete = !graph.complete,
        |graph| graph.coverage_complete = !graph.coverage_complete,
        |graph| graph.baseline.sha.push('!'),
        |graph| {
            graph.partition = match graph.partition {
                Some(_) => None,
                None => Some(RuntimePartition {
                    group: None,
                    index: 1,
                    total: 1,
                }),
            };
        },
    ];
    for edit in edits {
        let mut proposed = base.clone();
        edit(&mut proposed);
        assert!(merge_concurrent_graphs(Some(&base), &base, &proposed).is_none());
    }
}

fn shard_graphs(
    total: usize,
    count: i64,
    complete_coverage: bool,
) -> (Vec<TiaRuntimeGraph>, TiaRuntimeGraph) {
    let header = TiaRuntimeGraph {
        fingerprint: format!("partitions-{count}"),
        updated_at: UPDATED_AT.into(),
        ..empty_graph()
    };
    let mut expected = TiaRuntimeGraph {
        complete: true,
        coverage_complete: complete_coverage,
        ..header.clone()
    };
    let fragments = (1..=total)
        .map(|index| {
            let mut shard = TiaRuntimeGraph {
                coverage_complete: complete_coverage || index > 1,
                partition: Some(RuntimePartition {
                    group: Some("shards".into()),
                    index: index as i64,
                    total: total as i64,
                }),
                ..header.clone()
            };
            let key = format!("shard-{index}");
            put_records(&mut shard, &key, count);
            put_records(&mut expected, &key, count);
            shard
        })
        .collect();
    (fragments, expected)
}

#[ephyra::test(config = crate::coverage_for("tiacore_store"))]
fn partition_merge_preserves_the_union_across_permutations(
    #[ephyra(gen = gens::vec(gens::int::<u64>(..)).len(2..=7))] priorities: Vec<u64>,
    count: i16,
    complete_coverage: bool,
) {
    let (fragments, expected) = shard_graphs(priorities.len(), i64::from(count), complete_coverage);
    let mut order: Vec<_> = (0..fragments.len()).collect();
    order.sort_by_key(|&index| priorities[index]);
    let mut permuted: Vec<_> = order
        .iter()
        .map(|&index| fragments[index].clone())
        .collect();
    permuted.push(fragments[order[0]].clone());

    let forward = merge_partitioned_fragments(&fragments).unwrap().unwrap();
    assert_eq!(forward.graph, expected);
    assert_eq!(forward.used, (0..fragments.len()).collect::<Vec<_>>());

    let merged = merge_partitioned_fragments(&permuted).unwrap().unwrap();
    assert_eq!(merged.graph, expected);
    let mut expected_used = vec![0; fragments.len()];
    for (position, index) in order.iter().copied().enumerate() {
        expected_used[index] = position;
    }
    expected_used[order[0]] = fragments.len();
    assert_eq!(merged.used, expected_used);
}

#[ephyra::test(config = crate::coverage_for("tiacore_store"))]
fn partition_merge_rejects_missing_and_conflicting_shards(
    #[ephyra(gen = gens::int(2usize..=7))] total: usize,
    missing: u8,
    count: i16,
) {
    let count = i64::from(count);
    let (fragments, _) = shard_graphs(total, count, true);
    let index = usize::from(missing) % total;
    let mut incomplete = fragments.clone();
    let mut duplicate = incomplete.remove(index);
    assert!(merge_partitioned_fragments(&incomplete).unwrap().is_none());

    put_records(&mut duplicate, &format!("shard-{}", index + 1), count + 1);
    let mut conflicting = fragments.clone();
    conflicting.push(duplicate);
    assert!(merge_partitioned_fragments(&conflicting).unwrap().is_none());

    let mut overlapping = fragments;
    put_records(&mut overlapping[1], "shard-1", count + 1);
    assert!(merge_partitioned_fragments(&overlapping).unwrap().is_none());
}
