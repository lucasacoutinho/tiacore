use vstd::prelude::*;

verus! {

broadcast use {vstd::seq_lib::group_seq_properties, Seq::lemma_push_to_set_commute};

/// Keys and canonical record values are interned separately.
pub type Record = (usize, usize);

pub open spec fn functional(records: Seq<Record>) -> bool {
    forall |key: usize, a: usize, b: usize|
        records.contains((key, a)) && records.contains((key, b)) ==> a == b
}

fn find_record(records: &[Record], key: usize) -> (value: Option<usize>)
    ensures
        match value {
            Some(value) => records@.contains((key, value)),
            None => forall |value: usize| !records@.contains((key, value)),
        },
{
    let mut i = 0;
    while i < records.len()
        invariant
            i <= records@.len(),
            forall |j: int| 0 <= j < i ==> (#[trigger] records@[j]).0 != key,
        decreases records.len() - i,
    {
        let (candidate, value) = records[i];
        if candidate == key {
            assert(records@[i as int] == (key, value));
            return Some(value);
        }
        i += 1;
    }
    assert forall |value: usize| !records@.contains((key, value)) by {
        if records@.contains((key, value)) {
            let j = choose |j: int| 0 <= j < records@.len() && records@[j] == (key, value);
            assert(records@[j].0 == key);
        }
    }
    None
}

pub fn merge_records(records: &[Record]) -> (merged: Option<Vec<Record>>)
    ensures
        match merged {
            Some(output) => functional(output@) && output@.no_duplicates()
                && output@.to_set() =~= records@.to_set(),
            None => !functional(records@),
        },
{
    let mut merged = Vec::new();
    let mut i = 0;
    while i < records.len()
        invariant
            i <= records@.len(),
            merged@.no_duplicates(),
            functional(merged@),
            forall |pair: Record| (#[trigger] merged@.contains(pair)) == records@.take(i as int).contains(pair),
        decreases records.len() - i,
    {
        let (key, value) = records[i];
        let ghost before = merged@;
        let ghost prefix = records@.take(i as int);
        assert(records@.take(i as int + 1) =~= prefix.push((key, value)));
        match find_record(&merged, key) {
            Some(previous) => {
                if previous != value {
                    assert(prefix.contains((key, previous)));
                    assert(records@.contains((key, previous)));
                    assert(records@.contains((key, value)));
                    return None;
                }
            },
            None => {
                merged.push((key, value));
                proof { crate::indexed::push_unique(before, (key, value)); }
                assert forall |k: usize, a: usize, b: usize|
                    merged@.contains((k, a)) && merged@.contains((k, b)) implies a == b by {
                    if k == key {
                        assert(!before.contains((k, a)) && !before.contains((k, b)));
                    } else {
                        assert(before.contains((k, a)) && before.contains((k, b)));
                    }
                }
            },
        }
        i += 1;
    }
    assert(records@.take(i as int) =~= records@);
    assert(merged@.to_set() =~= records@.to_set());
    Some(merged)
}

#[derive(Debug)]
pub struct Fragment {
    pub index: usize,
    pub total: usize,
    pub group: usize,
    pub fingerprint: usize,
    pub baseline: usize,
    pub complete: bool,
    pub generation: usize,
    pub coverage_complete: bool,
    pub edges: Vec<Record>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Merged {
    pub complete: bool,
    pub coverage_complete: bool,
    pub edges: Vec<Record>,
}

pub open spec fn accepts(first: &Fragment, candidate: &Fragment) -> bool {
    candidate.total == first.total && candidate.group == first.group && !candidate.complete
        && candidate.fingerprint == first.fingerprint && candidate.baseline == first.baseline
        && 1 <= candidate.index <= first.total
}

fn accepts_fragment(first: &Fragment, candidate: &Fragment) -> (accepted: bool)
    ensures accepted == accepts(first, candidate)
{
    candidate.total == first.total && candidate.group == first.group && !candidate.complete
        && candidate.fingerprint == first.fingerprint && candidate.baseline == first.baseline
        && 1 <= candidate.index && candidate.index <= first.total
}

pub open spec fn admitted(fragments: Seq<Fragment>, i: int) -> bool {
    0 <= i < fragments.len() && accepts(&fragments[0], &fragments[i])
}

pub open spec fn slot_exists(fragments: Seq<Fragment>, slot: usize) -> bool {
    exists |i: int| #[trigger] admitted(fragments, i) && fragments[i].index == slot
}

pub open spec fn unambiguous(fragments: Seq<Fragment>, slot: usize) -> bool {
    forall |i: int, j: int| #![trigger admitted(fragments, i), admitted(fragments, j)]
        admitted(fragments, i) && admitted(fragments, j)
            && fragments[i].index == slot && fragments[j].index == slot
        ==> fragments[i].generation == fragments[j].generation
}

fn check_slot(fragments: &[Fragment], slot: usize) -> (valid: bool)
    requires fragments@.len() > 0
    ensures valid == (slot_exists(fragments@, slot) && unambiguous(fragments@, slot))
{
    let mut found: Option<usize> = None;
    let mut i = 0;
    while i < fragments.len()
        invariant
            fragments@.len() > 0, i <= fragments@.len(),
            found is Some ==> (found->0) < i && admitted(fragments@, (found->0) as int)
                && fragments@[(found->0) as int].index == slot,
            forall |j: int| #[trigger] admitted(fragments@, j)
                && j < i && fragments@[j].index == slot
                ==> found is Some && fragments@[j].generation == fragments@[(found->0) as int].generation,
        decreases fragments.len() - i,
    {
        let candidate = &fragments[i];
        if accepts_fragment(&fragments[0], candidate) && candidate.index == slot {
            assert(admitted(fragments@, i as int));
            if let Some(previous) = found {
                if fragments[previous].generation != candidate.generation {
                    assert(!unambiguous(fragments@, slot));
                    return false;
                }
            } else {
                found = Some(i);
            }
        }
        i += 1;
    }
    found.is_some()
}

pub open spec fn input_edges(fragments: Seq<Fragment>, end: int, pair: Record) -> bool {
    exists |i: int| #[trigger] admitted(fragments, i)
        && i < end && fragments[i].edges@.contains(pair)
}

fn collect_edges(fragments: &[Fragment]) -> (result: (Vec<Record>, bool))
    requires fragments@.len() > 0
    ensures
        forall |pair: Record| (#[trigger] result.0@.contains(pair))
            == input_edges(fragments@, fragments@.len() as int, pair),
        result.1 == (forall |i: int| #[trigger] admitted(fragments@, i)
            ==> fragments@[i].coverage_complete),
{
    let mut records = Vec::new();
    let mut coverage_complete = true;
    let mut i = 0;
    while i < fragments.len()
        invariant
            fragments@.len() > 0,
            i <= fragments@.len(),
            forall |pair: Record| (#[trigger] records@.contains(pair))
                == input_edges(fragments@, i as int, pair),
            coverage_complete == (forall |j: int| #[trigger] admitted(fragments@, j)
                && j < i ==> fragments@[j].coverage_complete),
        decreases fragments.len() - i,
    {
        let fragment = &fragments[i];
        let ghost previous = records@;
        let ghost before_coverage = coverage_complete;
        let accepted = accepts_fragment(&fragments[0], fragment);
        assert(accepted == admitted(fragments@, i as int));
        if accepted {
            coverage_complete = coverage_complete && fragment.coverage_complete;
            let mut j = 0;
            while j < fragment.edges.len()
                invariant
                    j <= fragment.edges@.len(),
                    records@ == previous + fragment.edges@.take(j as int),
                decreases fragment.edges.len() - j,
            {
                records.push(fragment.edges[j]);
                assert(fragment.edges@.take(j as int).push(fragment.edges@[j as int])
                    =~= fragment.edges@.take(j as int + 1));
                j += 1;
            }
            assert(fragment.edges@.take(j as int) =~= fragment.edges@);
        }
        proof {
            assert(coverage_complete == (before_coverage && (!admitted(fragments@, i as int)
                || fragments@[i as int].coverage_complete)));
            assert(coverage_complete == (forall |j: int| #[trigger] admitted(fragments@, j)
                && j <= i ==> fragments@[j].coverage_complete));
            assert forall |pair: Record| (#[trigger] records@.contains(pair))
                == input_edges(fragments@, i as int + 1, pair) by {
                assert(records@.contains(pair) == (previous.contains(pair)
                    || (admitted(fragments@, i as int) && fragment.edges@.contains(pair))));
                assert(previous.contains(pair) == input_edges(fragments@, i as int, pair));
                if input_edges(fragments@, i as int + 1, pair) {
                    let j = choose |j: int| admitted(fragments@, j)
                        && j <= i && fragments@[j].edges@.contains(pair);
                    if j < i {
                        assert(input_edges(fragments@, i as int, pair));
                    }
                } else if input_edges(fragments@, i as int, pair) {
                    let j = choose |j: int| admitted(fragments@, j)
                        && j < i && fragments@[j].edges@.contains(pair);
                    assert(admitted(fragments@, j));
                } else if admitted(fragments@, i as int) && fragment.edges@.contains(pair) {
                    assert(input_edges(fragments@, i as int + 1, pair));
                }
            }
        }
        i += 1;
    }
    (records, coverage_complete)
}

pub open spec fn merge_contract(fragments: Seq<Fragment>, result: &Option<Merged>) -> bool {
    match result {
        Some(merged) => {
            &&& fragments.len() > 0 && merged.complete
            &&& forall |slot: usize| 1 <= slot <= fragments[0].total ==>
                #[trigger] slot_exists(fragments, slot) && unambiguous(fragments, slot)
            &&& merged.coverage_complete == (forall |i: int| #[trigger] admitted(fragments, i)
                ==> fragments[i].coverage_complete)
            &&& functional(merged.edges@)
            &&& forall |pair: Record| (#[trigger] merged.edges@.contains(pair))
                == input_edges(fragments, fragments.len() as int, pair)
        },
        None => fragments.len() == 0
            || (exists |slot: usize| 1 <= slot <= fragments[0].total
                && (!#[trigger] slot_exists(fragments, slot) || !unambiguous(fragments, slot)))
            || (exists |k: usize, a: usize, b: usize| a != b
                && #[trigger] input_edges(fragments, fragments.len() as int, (k, a))
                && #[trigger] input_edges(fragments, fragments.len() as int, (k, b))),
    }
}

pub proof fn merge_complete(fragments: Seq<Fragment>, result: &Option<Merged>, slot: usize)
    requires
        merge_contract(fragments, result), result is Some,
        1 <= slot <= fragments[0].total,
    ensures
        fragments.len() > 0, result->0.complete,
        slot_exists(fragments, slot), unambiguous(fragments, slot),
{}

pub proof fn merge_missing(fragments: Seq<Fragment>, result: &Option<Merged>, slot: usize)
    requires
        merge_contract(fragments, result), fragments.len() > 0,
        1 <= slot <= fragments[0].total, !slot_exists(fragments, slot),
    ensures result is None
{
    if result is Some {
        merge_complete(fragments, result, slot);
    }
}

/// A required slot cannot be filled by fragments that fail admission.
pub proof fn merge_incompatible_slot(fragments: Seq<Fragment>, result: &Option<Merged>, slot: usize)
    requires
        merge_contract(fragments, result), fragments.len() > 0,
        1 <= slot <= fragments[0].total,
        forall |i: int| 0 <= i < fragments.len() && (#[trigger] fragments[i]).index == slot
            ==> !accepts(&fragments[0], &fragments[i]),
    ensures result is None
{
    if slot_exists(fragments, slot) {
        let i = choose |i: int| admitted(fragments, i) && fragments[i].index == slot;
        assert(!accepts(&fragments[0], &fragments[i]));
    }
    merge_missing(fragments, result, slot);
}

pub proof fn merge_generation_conflict(
    fragments: Seq<Fragment>, result: &Option<Merged>, i: int, j: int,
)
    requires
        merge_contract(fragments, result), admitted(fragments, i), admitted(fragments, j),
        fragments[i].index == fragments[j].index,
        fragments[i].generation != fragments[j].generation,
    ensures result is None
{
    if result is Some {
        let slot = fragments[i].index;
        merge_complete(fragments, result, slot);
        assert(!unambiguous(fragments, slot));
    }
}

pub proof fn merge_record_conflict(
    fragments: Seq<Fragment>, result: &Option<Merged>, key: usize, a: usize, b: usize,
)
    requires
        merge_contract(fragments, result), a != b,
        input_edges(fragments, fragments.len() as int, (key, a)),
        input_edges(fragments, fragments.len() as int, (key, b)),
    ensures result is None
{
    if let Some(merged) = result {
        assert(merged.edges@.contains((key, a)));
        assert(merged.edges@.contains((key, b)));
        assert(!functional(merged.edges@));
    }
}

pub fn merge_frags(fragments: &[Fragment]) -> (result: Option<Merged>)
    ensures merge_contract(fragments@, &result)
{
    if fragments.is_empty() {
        return None;
    }
    let mut checked = 0;
    while checked < fragments[0].total
        invariant
            fragments@.len() > 0,
            checked <= fragments@[0].total,
            forall |slot: usize| 1 <= slot <= checked ==>
                #[trigger] slot_exists(fragments@, slot) && unambiguous(fragments@, slot),
        decreases fragments[0].total - checked,
    {
        checked += 1;
        if !check_slot(fragments, checked) {
            assert(!slot_exists(fragments@, checked) || !unambiguous(fragments@, checked));
            assert(exists |slot: usize| 1 <= slot <= fragments@[0].total
                && (!#[trigger] slot_exists(fragments@, slot) || !unambiguous(fragments@, slot)));
            return None;
        }
    }
    let (records, coverage_complete) = collect_edges(fragments);
    match merge_records(&records) {
        Some(edges) => {
            assert forall |pair: Record| (#[trigger] edges@.contains(pair))
                == input_edges(fragments@, fragments@.len() as int, pair) by {
                assert(records@.contains(pair) == input_edges(fragments@, fragments@.len() as int, pair));
                assert(edges@.to_set().contains(pair) == records@.to_set().contains(pair));
            }
            Some(Merged { complete: true, coverage_complete, edges })
        },
        None => {
            proof {
                let (k, a, b) = choose |k: usize, a: usize, b: usize|
                    a != b && records@.contains((k, a)) && records@.contains((k, b));
                assert(input_edges(fragments@, fragments@.len() as int, (k, a)));
                assert(input_edges(fragments@, fragments@.len() as int, (k, b)));
            }
            None
        },
    }
}

} // verus!

#[cfg(test)]
mod tests {
    use super::*;

    fn fragment(index: usize, generation: usize, edges: Vec<Record>) -> Fragment {
        Fragment {
            index,
            total: 2,
            group: 1,
            fingerprint: 2,
            baseline: 3,
            complete: false,
            generation,
            coverage_complete: index == 1,
            edges,
        }
    }

    #[test]
    fn merges_agreeing_records_and_fails_closed() {
        assert_eq!(
            merge_records(&[(2, 4), (1, 3), (2, 4)]),
            Some(vec![(2, 4), (1, 3)])
        );
        assert_eq!(merge_records(&[(2, 4), (2, 5)]), None);
        let first = fragment(1, 5, vec![(0, 7)]);
        let second = fragment(2, 8, vec![(1, 3)]);
        assert_eq!(
            merge_frags(&[first, second]),
            Some(Merged {
                complete: true,
                coverage_complete: false,
                edges: vec![(0, 7), (1, 3)],
            })
        );
        assert_eq!(merge_frags(&[fragment(1, 5, vec![])]), None);
        assert_eq!(
            merge_frags(&[
                fragment(1, 5, vec![]),
                fragment(2, 8, vec![]),
                fragment(2, 9, vec![]),
            ]),
            None
        );
    }
}
