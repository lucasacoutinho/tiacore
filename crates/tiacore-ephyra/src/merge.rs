use ephyra::{any, gens, Gen};
use ephyra_macros::Arbitrary;
use tiacore_core::merge::{merge_frags, Fragment, Merged};

#[derive(Clone, Debug, Arbitrary)]
struct Partition {
    #[ephyra(gen = gens::vec(any::<usize>()).len(0..=6))]
    values: Vec<usize>,
    shuffle_key: u16,
    coverage_complete: bool,
}

#[ephyra::generator]
fn has_multiple_slots(partitions: &[Partition]) -> bool {
    partitions.len() >= 2
}

#[ephyra::generator(has_multiple_slots, metrics = |value, size| partition_metrics(value, size))]
fn partitions() -> impl Gen<Value = Vec<Partition>> {
    gens::vec(any::<Partition>()).len(2..)
}

fn partition_metrics(partitions: &[Partition], _: usize) -> Vec<(&'static str, f64)> {
    // Count the slots, records and slots missing complete coverage.
    vec![
        ("slots", partitions.len() as f64),
        (
            "records",
            partitions.iter().map(|p| p.values.len()).sum::<usize>() as f64,
        ),
        (
            "coverage-incomplete slots",
            partitions.iter().filter(|p| !p.coverage_complete).count() as f64,
        ),
    ]
}

fn fragments(partitions: &[Partition]) -> Vec<Fragment> {
    let mut keys = 0..;
    partitions
        .iter()
        .enumerate()
        .map(|(index, partition)| Fragment {
            index: index + 1,
            total: partitions.len(),
            group: 5,
            fingerprint: 17,
            baseline: 23,
            complete: false,
            generation: index,
            coverage_complete: partition.coverage_complete,
            edges: keys
                .by_ref()
                .zip(partition.values.iter().copied())
                .collect(),
        })
        .collect()
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"), gen = partitions())]
fn compatible_merge_is_permutation_invariant(partitions: Vec<Partition>) {
    let mut fragments = fragments(&partitions);
    let expected = Merged {
        complete: true,
        coverage_complete: fragments.iter().all(|part| part.coverage_complete),
        edges: fragments
            .iter()
            .flat_map(|part| part.edges.iter().copied())
            .collect(),
    };
    let check = |fragments: &[Fragment]| {
        let mut merged = merge_frags(fragments).expect("every compatible slot is present");
        // Edge vectors preserve insertion order. Compare canonicalized records.
        merged.edges.sort_unstable();
        assert_eq!(merged, expected);
    };
    check(&fragments);
    fragments.reverse();
    check(&fragments);
    fragments.sort_unstable_by_key(|part| (partitions[part.index - 1].shuffle_key, part.index));
    check(&fragments);
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"))]
fn incompatible_records_or_missing_slots_reject_merge(
    #[ephyra(gen = partitions())] partitions: Vec<Partition>,
    slot: usize,
    value: usize,
) {
    let mut fragments = fragments(&partitions);
    let first = slot % fragments.len();
    let other = (first + 1) % fragments.len();
    fragments[first].edges.push((usize::MAX, value));
    fragments[other].edges.push((usize::MAX, value));
    assert!(merge_frags(&fragments).is_some());
    fragments[other].edges.last_mut().unwrap().1 ^= 1;
    assert_eq!(merge_frags(&fragments), None);
    fragments[other].edges.pop();
    assert!(merge_frags(&fragments).is_some());
    fragments.remove(first);
    assert_eq!(merge_frags(&fragments), None);
}
