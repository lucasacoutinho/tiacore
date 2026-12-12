use std::collections::VecDeque;
use std::ops::ControlFlow;

use ephyra::{Gen, GenExt, Source};
use tiacore_core::cycle::indexed_cycle;

type Graph = Vec<Vec<usize>>;

#[ephyra::generator(metrics = |value, size| graph_metrics(value, size))]
fn graphs() -> impl Gen<Value = Graph> {
    (|source: &mut Source| -> Graph {
        let count = source.int(0..=source.size().min(48));
        let forward_only = source.bool();
        (0..count)
            .map(|from| {
                let first = if forward_only { from + 1 } else { 0 };
                let edges = source.int(0..=(count - first).min(8));
                // count itself is a reference to a missing suite.
                (0..edges).map(|_| source.int(first..=count)).collect()
            })
            .collect()
    })
    .with_shrink(|graph, visit| {
        // Each candidate removes a vertex or a single edge.
        if !graph.is_empty() {
            visit(graph[..graph.len() - 1].to_vec())?;
        }
        for (from, edges) in graph.iter().enumerate() {
            if !edges.is_empty() {
                let mut smaller = graph.clone();
                smaller[from].pop();
                visit(smaller)?;
            }
        }
        ControlFlow::Continue(())
    })
    .with_mutate(|graph, source| {
        let mut graph = graph.clone();
        let count = graph.len();
        if count == 0 || (count < 48 && source.bool_with(0.15)) {
            graph.push(Vec::new());
        } else {
            let edges = &mut graph[source.index(count)];
            if !edges.is_empty() && source.bool() {
                let at = source.index(edges.len());
                edges.remove(at);
            } else {
                edges.push(source.int(0..=count));
            }
        }
        graph
    })
}

fn graph_metrics(graph: &[Vec<usize>], _: usize) -> Vec<(&'static str, f64)> {
    // Raw graph size, including loops and edges to missing vertices.
    vec![
        ("vertices", graph.len() as f64),
        ("edges", graph.iter().map(Vec::len).sum::<usize>() as f64),
        (
            "self loops",
            graph
                .iter()
                .enumerate()
                .filter(|(id, edges)| edges.contains(id))
                .count() as f64,
        ),
    ]
}

fn reaches_itself(graph: &Graph, root: usize) -> bool {
    // Start at the outgoing neighbors so the witness requires a nonempty walk.
    let mut pending = VecDeque::from(graph[root].clone());
    let mut seen = vec![false; graph.len()];
    while let Some(node) = pending.pop_front() {
        if node == root {
            return true;
        }
        if let Some(visited) = seen.get_mut(node)
            && !*visited
        {
            *visited = true;
            pending.extend(&graph[node]);
        }
    }
    false
}

fn is_dag(graph: &Graph) -> bool {
    let mut indegree = vec![0; graph.len()];
    for &to in graph.iter().flatten() {
        if let Some(degree) = indegree.get_mut(to) {
            *degree += 1;
        }
    }
    let mut ready: VecDeque<_> = (0..graph.len())
        .filter(|&node| indegree[node] == 0)
        .collect();
    let mut removed = 0;
    while let Some(node) = ready.pop_front() {
        removed += 1;
        for &to in &graph[node] {
            if let Some(degree) = indegree.get_mut(to) {
                *degree -= 1;
                if *degree == 0 {
                    ready.push_back(to);
                }
            }
        }
    }
    removed == graph.len()
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"), gen = graphs())]
fn cycle_results_have_independent_graph_witnesses(graph: Graph) {
    let cycle = indexed_cycle(&graph);
    ephyra::classify(cycle.is_some(), "cycle found");
    match cycle {
        Some(node) => assert!(node < graph.len() && reaches_itself(&graph, node)),
        None => assert!(is_dag(&graph)),
    }
}
