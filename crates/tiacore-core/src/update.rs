use crate::indexed::append;
use vstd::prelude::*;

verus! {

broadcast use vstd::seq_lib::lemma_seq_concat_contains_all_elements;

#[derive(Debug, Eq, PartialEq)]
pub struct TestEdge {
    pub id: usize,
    pub deps: Vec<usize>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct FileEvidence {
    pub collection: Vec<usize>,
    pub tests: Vec<TestEdge>,
}

pub open spec fn covered(evidence: &FileEvidence) -> bool {
    forall |i: int, path: usize| #![trigger evidence.tests@[i], evidence.collection@.contains(path)]
        0 <= i < evidence.tests@.len() && evidence.collection@.contains(path)
        ==> evidence.tests@[i].deps@.contains(path)
}

pub open spec fn has_test(tests: Seq<TestEdge>, id: usize) -> bool {
    exists |i: int| 0 <= i < tests.len() && (#[trigger] tests[i]).id == id
}

fn find_test(tests: &[TestEdge], id: usize) -> (index: Option<usize>)
    ensures
        match index {
            Some(i) => i < tests@.len() && tests@[i as int].id == id
                && (forall |j: int| 0 <= j < i ==> (#[trigger] tests@[j]).id != id),
            None => !has_test(tests@, id),
        },
{
    let mut i = 0;
    while i < tests.len()
        invariant
            i <= tests@.len(),
            forall |j: int| 0 <= j < i ==> (#[trigger] tests@[j]).id != id,
        decreases tests.len() - i,
    {
        if tests[i].id == id {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn edge_with_collection(edge: &TestEdge, collection: &[usize]) -> (result: TestEdge)
    ensures result.id == edge.id, result.deps@ == edge.deps@ + collection@
{
    let mut deps = Vec::new();
    append(&mut deps, &edge.deps);
    append(&mut deps, collection);
    assert(Seq::<usize>::empty() + edge.deps@ =~= edge.deps@);
    TestEdge { id: edge.id, deps }
}

pub fn update_full(observed: Vec<usize>, executed: &[TestEdge]) -> (result: FileEvidence)
    ensures
        result.collection@ == observed@,
        covered(&result),
        result.tests@.len() == executed@.len(),
        forall |i: int| 0 <= i < executed@.len() ==>
            (#[trigger] result.tests@[i]).id == executed@[i].id
                && result.tests@[i].deps@ == executed@[i].deps@ + observed@,
{
    let mut tests = Vec::new();
    let mut i = 0;
    while i < executed.len()
        invariant
            i <= executed@.len(),
            tests@.len() == i,
            forall |j: int| 0 <= j < i ==> (#[trigger] tests@[j]).id == executed@[j].id
                && tests@[j].deps@ == executed@[j].deps@ + observed@,
        decreases executed.len() - i,
    {
        tests.push(edge_with_collection(&executed[i], &observed));
        i += 1;
    }
    let result = FileEvidence { collection: observed, tests };
    assert forall |i: int, path: usize| #![trigger result.tests@[i], result.collection@.contains(path)]
        0 <= i < result.tests@.len() && result.collection@.contains(path)
        implies result.tests@[i].deps@.contains(path) by {
        assert(result.tests@[i].deps@ == executed@[i].deps@ + result.collection@);
    }
    assert(covered(&result));
    result
}

pub open spec fn partial_replayed_keeps(
    previous: &FileEvidence, executed: Seq<TestEdge>, result: &FileEvidence,
) -> bool {
    forall |i: int| 0 <= i < previous.tests@.len()
        && !has_test(executed, (#[trigger] previous.tests@[i]).id) ==>
        result.tests@[i].id == previous.tests@[i].id
        && result.tests@[i].deps@ == previous.tests@[i].deps@ + result.collection@
}

pub open spec fn replaces_edge(
    previous: Seq<TestEdge>, executed: Seq<TestEdge>, collection: Seq<usize>, tests: Seq<TestEdge>,
    i: int,
) -> bool {
    &&& tests[i].id == previous[i].id
    &&& if has_test(executed, previous[i].id) {
        exists |j: int| 0 <= j < executed.len()
            && (#[trigger] executed[j]).id == previous[i].id
            && (forall |k: int| 0 <= k < j ==> (#[trigger] executed[k]).id != previous[i].id)
            && tests[i].deps@ == executed[j].deps@ + collection
    } else {
        tests[i].deps@ == previous[i].deps@ + collection
    }
}

pub open spec fn added_tests(previous: Seq<TestEdge>) -> spec_fn(TestEdge) -> bool {
    |edge: TestEdge| !has_test(previous, edge.id)
}

pub fn update_partial(
    previous: &FileEvidence, observed: &[usize], executed: &[TestEdge],
) -> (result: FileEvidence)
    ensures
        covered(&result),
        result.collection@ == previous.collection@ + observed@,
        forall |path: usize| previous.collection@.contains(path) || observed@.contains(path)
            ==> result.collection@.contains(path),
        result.tests@.len() == previous.tests@.len()
            + executed@.filter(added_tests(previous.tests@)).len(),
        forall |i: int| 0 <= i < executed@.filter(added_tests(previous.tests@)).len() ==> {
            let edge = #[trigger] result.tests@[previous.tests@.len() + i];
            let observed_edge = executed@.filter(added_tests(previous.tests@))[i];
            edge.id == observed_edge.id && edge.deps@ == observed_edge.deps@ + result.collection@
        },
        partial_replayed_keeps(previous, executed@, &result),
        result.tests@.len() >= previous.tests@.len(),
        forall |i: int| 0 <= i < previous.tests@.len() ==>
            #[trigger] replaces_edge(previous.tests@, executed@, result.collection@, result.tests@, i),
{
    let mut collection = Vec::new();
    append(&mut collection, &previous.collection);
    assert(collection@ =~= previous.collection@);
    append(&mut collection, observed);

    let mut tests = Vec::new();
    let mut i = 0;
    while i < previous.tests.len()
        invariant
            i <= previous.tests@.len(),
            tests@.len() == i,
            forall |j: int| 0 <= j < i ==>
                #[trigger] replaces_edge(previous.tests@, executed@, collection@, tests@, j),
            forall |j: int, path: usize| #![trigger tests@[j], collection@.contains(path)]
                0 <= j < i && collection@.contains(path) ==> tests@[j].deps@.contains(path),
        decreases previous.tests.len() - i,
    {
        let old_edge = &previous.tests[i];
        let replacement = find_test(executed, old_edge.id);
        let edge = match replacement {
            Some(j) => &executed[j],
            None => old_edge,
        };
        let ghost before = tests@;
        tests.push(edge_with_collection(edge, &collection));
        proof {
            assert forall |j: int, path: usize| #![trigger tests@[j], collection@.contains(path)]
                0 <= j <= i && collection@.contains(path) implies tests@[j].deps@.contains(path) by {
                if j == i {
                    assert(tests@[j].deps@ == edge.deps@ + collection@);
                } else {
                    assert(before[j].deps@.contains(path));
                }
            }
            if let Some(j) = replacement {
                assert(executed@[j as int].id == old_edge.id);
            }
            assert forall |j: int| 0 <= j <= i implies
                #[trigger] replaces_edge(previous.tests@, executed@, collection@, tests@, j) by {
                if j < i {
                    assert(replaces_edge(previous.tests@, executed@, collection@, before, j));
                }
            }
        }
        i += 1;
    }

    let ghost retained = tests@;
    i = 0;
    while i < executed.len()
        invariant
            i <= executed@.len(),
            retained.len() == previous.tests@.len(),
            tests@.take(retained.len() as int) =~= retained,
            tests@.len() == retained.len() + executed@.take(i as int).filter(added_tests(previous.tests@)).len(),
            forall |j: int| 0 <= j < executed@.take(i as int).filter(added_tests(previous.tests@)).len() ==> {
                let edge = #[trigger] tests@[retained.len() + j];
                let observed_edge = executed@.take(i as int).filter(added_tests(previous.tests@))[j];
                edge.id == observed_edge.id && edge.deps@ == observed_edge.deps@ + collection@
            },
            forall |j: int, path: usize| #![trigger tests@[j], collection@.contains(path)]
                0 <= j < tests@.len() && collection@.contains(path) ==> tests@[j].deps@.contains(path),
        decreases executed.len() - i,
    {
        let ghost before = tests@;
        let edge = &executed[i];
        let is_new = find_test(&previous.tests, edge.id).is_none();
        if is_new {
            tests.push(edge_with_collection(edge, &collection));
            assert forall |j: int, path: usize| #![trigger tests@[j], collection@.contains(path)]
                0 <= j < tests@.len() && collection@.contains(path)
                implies tests@[j].deps@.contains(path) by {
                if j == before.len() {
                    assert(tests@[j].deps@ == edge.deps@ + collection@);
                } else {
                    assert(before[j].deps@.contains(path));
                }
            }
        }
        proof {
            let predicate = added_tests(previous.tests@);
            let prefix = executed@.take(i as int);
            let earlier = prefix.filter(predicate);
            let later = executed@.take(i as int + 1).filter(predicate);
            assert(executed@.take(i as int + 1) =~= prefix.push(*edge));
            prefix.lemma_filter_push(*edge, predicate);
            assert(later == if is_new { earlier.push(*edge) } else { earlier });
            assert forall |j: int| 0 <= j < later.len() implies {
                let added = #[trigger] tests@[retained.len() + j];
                added.id == later[j].id && added.deps@ == later[j].deps@ + collection@
            } by {
                if j < earlier.len() {
                    assert(before[retained.len() + j].id == earlier[j].id);
                }
            }
        }
        i += 1;
    }
    assert(executed@.take(i as int) =~= executed@);
    let result = FileEvidence { collection, tests };
    proof {
        assert forall |i: int| 0 <= i < previous.tests@.len() implies
            #[trigger] replaces_edge(previous.tests@, executed@, result.collection@, result.tests@, i)
        by {
            assert(replaces_edge(previous.tests@, executed@, result.collection@, retained, i));
        }
        assert forall |path: usize| previous.collection@.contains(path) || observed@.contains(path)
            implies result.collection@.contains(path) by {
            assert(result.collection@ == previous.collection@ + observed@);
        }
        assert forall |i: int| 0 <= i < previous.tests@.len()
            && !has_test(executed@, (#[trigger] previous.tests@[i]).id) implies
            result.tests@[i].id == previous.tests@[i].id
            && result.tests@[i].deps@ == previous.tests@[i].deps@ + result.collection@
        by {
            assert(replaces_edge(previous.tests@, executed@, result.collection@, result.tests@, i));
        }
        assert(partial_replayed_keeps(previous, executed@, &result));
        assert(covered(&result));
    }
    result
}

} // verus!

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(id: usize, deps: &[usize]) -> TestEdge {
        TestEdge {
            id,
            deps: deps.to_vec(),
        }
    }

    #[test]
    fn full_replaces_and_partial_preserves_collection_and_replayed_edges() {
        let previous = update_full(vec![1], &[edge(0, &[2]), edge(1, &[3])]);
        assert_eq!(previous.tests, [edge(0, &[2, 1]), edge(1, &[3, 1])]);
        let partial = update_partial(&previous, &[4], &[edge(1, &[5]), edge(2, &[6])]);
        assert_eq!(partial.collection, [1, 4]);
        assert_eq!(
            partial.tests,
            [
                edge(0, &[2, 1, 1, 4]),
                edge(1, &[5, 1, 4]),
                edge(2, &[6, 1, 4]),
            ]
        );
    }
}
