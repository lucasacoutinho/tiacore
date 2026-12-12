use crate::indexed::Interner;
use vstd::prelude::*;

verus! {

broadcast use {vstd::seq_lib::group_seq_properties, Seq::lemma_push_to_set_commute};

#[derive(Clone, Copy)]
enum State {
    Unseen,
    Visiting,
    Finished,
}

pub open spec fn edge(graph: Seq<Vec<usize>>, from: usize, to: usize) -> bool {
    from < graph.len() && graph[from as int]@.contains(to)
}

pub open spec fn walk(graph: Seq<Vec<usize>>, path: Seq<usize>) -> bool {
    forall |i: int| 0 <= i && i + 1 < path.len() ==> #[trigger] edge(graph, path[i], path[i + 1])
}

pub open spec fn cycle_through(graph: Seq<Vec<usize>>, entry: usize) -> bool {
    exists |path: Seq<usize>| path.len() > 0 && path[0] == entry && walk(graph, path)
        && edge(graph, path.last(), entry)
}

spec fn sum(progress: Seq<nat>) -> nat
    decreases progress.len()
{
    if progress.len() == 0 { 0 } else { sum(progress.drop_last()) + progress.last() }
}

proof fn advanced_one(before: Seq<nat>, after: Seq<nat>, at: int)
    requires 0 <= at < before.len(), after == before.update(at, before[at] + 1)
    ensures sum(after) == sum(before) + 1
    decreases before.len()
{
    if at + 1 < before.len() {
        assert(after.drop_last() =~= before.drop_last().update(at, before[at] + 1));
        advanced_one(before.drop_last(), after.drop_last(), at);
    } else {
        assert(after.drop_last() =~= before.drop_last());
    }
}

proof fn apply_work(before: Seq<nat>, after: Seq<nat>, at: int)
    requires 0 <= at < before.len(), before[at] > 0, after == before.update(at, (before[at] - 1) as nat)
    ensures sum(after) < sum(before)
{
    assert(after.update(at, after[at] + 1) =~= before);
    advanced_one(after, before, at);
}

spec fn marks(
    graph: Seq<Vec<usize>>, states: Seq<State>, cursors: Seq<usize>, stack: Seq<usize>,
    remaining: Seq<nat>,
) -> bool {
    &&& states.len() == graph.len() == cursors.len() == remaining.len()
    &&& forall |i: int| 0 <= i < graph.len() ==> (#[trigger] cursors[i]) <= graph[i]@.len()
        && remaining[i] == graph[i]@.len() - cursors[i] + if states[i] is Finished { 0int } else { 1int }
    &&& forall |node: usize| stack.contains(node) ==> node < graph.len()
    &&& forall |node: usize| node < graph.len() ==> (#[trigger] states[node as int] is Visiting)
        == stack.contains(node)
    &&& stack.no_duplicates()
    &&& walk(graph, stack)
}

proof fn back_edge(graph: Seq<Vec<usize>>, stack: Seq<usize>, target: usize)
    requires walk(graph, stack), stack.contains(target), edge(graph, stack.last(), target)
    ensures cycle_through(graph, target)
{
    let start = choose |i: int| 0 <= i < stack.len() && stack[i] == target;
    let path = stack.skip(start);
    assert(path.len() > 0 && path[0] == target);
    assert(path.last() == stack.last());
    assert forall |i: int| 0 <= i && i + 1 < path.len() implies
        #[trigger] edge(graph, path[i], path[i + 1]) by {
        assert(edge(graph, stack[start + i], stack[start + i + 1]));
    }
    assert(walk(graph, path) && edge(graph, path.last(), target));
    assert(cycle_through(graph, target));
}

/// Returns the entry of the first DFS back edge. Out-of-range neighbors are skipped.
pub fn indexed_cycle(graph: &[Vec<usize>]) -> (cycle: Option<usize>)
    ensures cycle is Some ==> cycle_through(graph@, cycle->0)
{
    let mut states = Vec::new();
    let mut cursors = Vec::new();
    let mut stack = Vec::<usize>::new();
    let ghost mut remaining = Seq::<nat>::empty();
    let mut root = 0;
    while root < graph.len()
        invariant
            root <= graph@.len(), states@.len() == root, cursors@.len() == root,
            remaining.len() == root,
            forall |i: int| 0 <= i < root ==> (#[trigger] states@[i]) is Unseen
                && cursors@[i] == 0 && remaining[i] == graph@[i]@.len() + 1,
        decreases graph.len() - root,
    {
        states.push(State::Unseen);
        cursors.push(0usize);
        proof { remaining = remaining.push(graph@[root as int]@.len() + 1); }
        root += 1;
    }
    root = 0;
    while root < graph.len()
        invariant
            root <= graph@.len(),
            stack@.len() == 0,
            marks(graph@, states@, cursors@, stack@, remaining),
        decreases graph.len() - root,
    {
        if matches!(states[root], State::Unseen) {
            let ghost old_states = states@;
            let ghost old_stack = stack@;
            states[root] = State::Visiting;
            stack.push(root);
            assert(states@ =~= old_states.update(root as int, State::Visiting));
            assert(old_stack =~= Seq::<usize>::empty());
            assert(stack@ =~= seq![root]);
            assert forall |node: usize| node < graph@.len() implies
                (#[trigger] states@[node as int] is Visiting) == stack@.contains(node)
            by {
                assert(!old_stack.contains(node));
            }
            while !stack.is_empty()
                invariant marks(graph@, states@, cursors@, stack@, remaining),
                decreases sum(remaining),
            {
                let ghost before_work = remaining;
                let ghost before_stack = stack@;
                let ghost before_states = states@;
                let ghost before_cursors = cursors@;
                let node = stack[stack.len() - 1];
                assert(stack@.contains(node));
                assert(states@[node as int] is Visiting);
                let next = cursors[node];
                if next == graph[node].len() {
                    stack.pop();
                    states[node] = State::Finished;
                    assert(stack@ =~= before_stack.drop_last());
                    proof { crate::indexed::unique_last(before_stack); }
                    assert(!stack@.contains(node));
                    assert(states@ =~= before_states.update(node as int, State::Finished));
                } else {
                    let dependency = graph[node][next];
                    assert(edge(graph@, node, dependency));
                    cursors[node] = next + 1;
                    if dependency < graph.len() {
                        match states[dependency] {
                            State::Visiting => {
                                proof { back_edge(graph@, before_stack, dependency); }
                                return Some(dependency);
                            },
                            State::Unseen => {
                                assert(!before_stack.contains(dependency));
                                states[dependency] = State::Visiting;
                                stack.push(dependency);
                                proof { crate::indexed::push_unique(before_stack, dependency); }
                                assert(states@ =~= before_states.update(dependency as int, State::Visiting));
                                assert(walk(graph@, stack@));
                            },
                            State::Finished => {},
                        }
                    }
                }
                proof {
                    assert(before_work[node as int] > 0);
                    remaining = before_work.update(node as int, (before_work[node as int] - 1) as nat);
                    apply_work(before_work, remaining, node as int);
                    assert forall |i: int| 0 <= i < graph@.len() implies
                        (#[trigger] cursors@[i]) <= graph@[i]@.len() && remaining[i] ==
                            graph@[i]@.len() - cursors@[i] + if states@[i] is Finished { 0int } else { 1int }
                    by {
                        assert(before_cursors[i] <= graph@[i]@.len());
                        assert(before_work[i] == graph@[i]@.len() - before_cursors[i]
                            + if before_states[i] is Finished { 0int } else { 1int });
                    }
                    assert forall |v: usize| v < graph@.len() implies
                        (#[trigger] states@[v as int] is Visiting) == stack@.contains(v) by {
                        assert((before_states[v as int] is Visiting) == before_stack.contains(v));
                    }
                    assert(stack@.no_duplicates());
                    assert forall |v: usize| stack@.contains(v) implies v < graph@.len() by {
                        if before_stack.contains(v) {
                            assert(v < graph@.len());
                        }
                    }
                    assert forall |i: int| 0 <= i && i + 1 < stack@.len() implies
                        #[trigger] edge(graph@, stack@[i], stack@[i + 1])
                    by {
                        if i + 1 < before_stack.len() {
                            assert(edge(graph@, before_stack[i], before_stack[i + 1]));
                        }
                    }
                    assert(marks(graph@, states@, cursors@, stack@, remaining));
                }
            }
        }
        root += 1;
    }
    None
}

} // verus!

/// Accepts suites in traversal order, with each dependency list also in traversal order.
pub fn find_suite_cycle<S: AsRef<str>, D: AsRef<str>>(suites: &[(S, Vec<D>)]) -> Option<&str> {
    let mut ids = Interner::default();
    for (id, _) in suites {
        ids.id(id.as_ref());
    }
    let mut adjacency = vec![Vec::new(); ids.names.len()];
    for (name, dependencies) in suites {
        let id = ids.id(name.as_ref());
        adjacency[id] = dependencies
            .iter()
            .map(|dep| ids.id(dep.as_ref()))
            .collect();
    }
    adjacency.resize_with(ids.names.len(), Vec::new);
    indexed_cycle(&adjacency).map(|entry| ids.names[entry])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_first_depth_first_back_edge_and_ignores_missing_suites() {
        let mut suites = vec![
            ("a", vec!["missing", "b", "c"]),
            ("b", vec!["d"]),
            ("c", vec!["c"]),
            ("d", vec!["b"]),
        ];
        assert_eq!(find_suite_cycle(&suites), Some("b"));
        suites[3].1.clear();
        assert_eq!(find_suite_cycle(&suites), Some("c"));
        suites[2].1.clear();
        assert_eq!(find_suite_cycle(&suites), None);
    }

    #[test]
    fn handles_a_long_chain_iteratively() {
        let mut graph: Vec<_> = (1..10_000).map(|next| vec![next]).collect();
        graph.push(vec![9_000]);
        assert_eq!(indexed_cycle(&graph), Some(9_000));
    }
}
