use std::ops::ControlFlow;

use ephyra::{gens, Gen, GenExt, Source};
use serde_json::{json, Value};
use tiacore_wire::{
    canonical::{canonical_graph, canonical_json_string},
    protocol::{
        parse_impact_graph, EdgeConfidence, EdgeKind, TiaDependencyObservation, TiaImpactGraph,
        TiaInvalidator, TiaSuiteDescriptor, TIA_PROTOCOL_VERSION,
    },
};

pub(crate) mod runtime;

pub(crate) fn unicode_text(source: &mut Source) -> String {
    let length = source.int(0..=source.size().min(16));
    (0..length)
        .map(|_| match source.int(0..=3) {
            0 => char::from_u32(source.int(0xe000..=0xffff)).unwrap(),
            1 => char::from_u32(source.int(0x10000..=0x10ffff)).unwrap(),
            _ => source.draw(&gens::char()),
        })
        .collect()
}

fn finite_number(source: &mut Source) -> f64 {
    // Choose the sign and mantissa independently of a finite IEEE-754 exponent.
    let fraction_and_sign = source.int::<u64>(..) & 0x800f_ffff_ffff_ffff;
    f64::from_bits(fraction_and_sign | (source.int(0..=2046u64) << 52))
}

fn json_node(source: &mut Source, depth: usize) -> Value {
    let largest_kind = if depth == 0 { 6 } else { 8 };
    match source.int(0..=largest_kind) {
        0 => Value::Null,
        1 => Value::Bool(source.bool()),
        2 => Value::from(source.int::<i64>(..)),
        3 => Value::from(source.int::<u64>(..)),
        4 => Value::from(finite_number(source)),
        5 | 6 => Value::String(unicode_text(source)),
        7 => Value::Array(
            (0..source.int(0..=4))
                .map(|_| json_node(source, depth - 1))
                .collect(),
        ),
        _ => Value::Object(
            (0..source.int(0..=4))
                .map(|_| (unicode_text(source), json_node(source, depth - 1)))
                .collect(),
        ),
    }
}

fn json_shape(value: &Value) -> (usize, usize, usize) {
    // Counts all nodes and object members, and reports maximum nesting depth.
    let accumulate = |(nodes, members, depth): (usize, usize, usize), child: &Value| {
        let (child_nodes, child_members, child_depth) = json_shape(child);
        (
            nodes + child_nodes,
            members + child_members,
            depth.max(1 + child_depth),
        )
    };
    match value {
        Value::Object(items) => items.values().fold((1, items.len(), 1), accumulate),
        Value::Array(items) => items.iter().fold((1, 0, 1), accumulate),
        _ => (1, 0, 0),
    }
}

fn json_metrics(value: &Value, _: usize) -> Vec<(&'static str, f64)> {
    let (nodes, members, depth) = json_shape(value);
    vec![
        ("nodes", nodes as f64),
        ("object members", members as f64),
        ("depth", depth as f64),
    ]
}

#[ephyra::generator(metrics = json_metrics)]
fn json_values() -> impl Gen<Value = Value> {
    (|source: &mut Source| json_node(source, (1 + source.size() / 3).min(4)))
        .with_shrink(|value, visit| {
            // Dropping a member or replacing a container by a child reduces node count.
            match value {
                Value::Array(items) if !items.is_empty() => {
                    visit(Value::Array(items[..items.len() - 1].to_vec()))?;
                    for child in items {
                        visit(child.clone())?;
                    }
                }
                Value::Object(items) if !items.is_empty() => {
                    let mut smaller = items.clone();
                    smaller.shift_remove(items.keys().next_back().unwrap());
                    visit(Value::Object(smaller))?;
                    for child in items.values() {
                        visit(child.clone())?;
                    }
                }
                Value::Null => {}
                _ => visit(Value::Null)?,
            }
            ControlFlow::Continue(())
        })
        .with_mutate(|value, source| {
            // Replacing a child with a leaf keeps the current depth bound.
            let mut value = value.clone();
            match &mut value {
                Value::Array(items) if !items.is_empty() => {
                    let index = source.index(items.len());
                    items[index] = json_node(source, 0);
                }
                Value::Object(items) if !items.is_empty() => {
                    let index = source.index(items.len());
                    *items.values_mut().nth(index).unwrap() = json_node(source, 0);
                }
                _ => return json_node(source, (1 + source.size() / 3).min(4)),
            }
            value
        })
}

fn reversed_objects(value: &Value) -> Value {
    match value {
        Value::Object(items) => Value::Object(
            items
                .iter()
                .rev()
                .map(|(key, child)| (key.clone(), reversed_objects(child)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(reversed_objects).collect()),
        _ => value.clone(),
    }
}

fn assert_canonical_json(original: &Value, decoded: &Value) {
    match original {
        Value::Object(items) => {
            let decoded = decoded.as_object().unwrap();
            let mut keys: Vec<_> = items.keys().collect();
            keys.sort_by_key(|key| key.encode_utf16().collect::<Vec<_>>());
            assert_eq!(decoded.keys().collect::<Vec<_>>(), keys);
            for (key, child) in items {
                assert_canonical_json(child, &decoded[key]);
            }
        }
        Value::Array(items) => {
            let decoded = decoded.as_array().unwrap();
            assert_eq!(items.len(), decoded.len());
            for (child, parsed) in items.iter().zip(decoded) {
                assert_canonical_json(child, parsed);
            }
        }
        Value::Number(number) => assert_eq!(decoded.as_f64(), number.as_f64()),
        _ => assert_eq!(decoded, original),
    }
}

#[ephyra::test(gen = json_values(), config = crate::coverage_for("tiacore_wire"))]
fn canonical_json_has_exact_utf16_order_and_is_idempotent(value: Value) {
    // These siblings distinguish UTF-16 from scalar order and ordinal from numeric order.
    let value = json!({ "\u{e000}": value, "\u{10000}": true, "2": false, "10": null });
    let canonical = canonical_json_string(&value);
    assert_eq!(canonical_json_string(&reversed_objects(&value)), canonical);
    let parsed = serde_json::from_str(&canonical).unwrap();
    assert_canonical_json(&value, &parsed);
    assert_eq!(canonical_json_string(&parsed), canonical);
}

fn suite(id: String, index: usize) -> TiaSuiteDescriptor {
    TiaSuiteDescriptor {
        adapter: "vitest".into(),
        depends_on: None,
        file: format!("test/{index}.test.ts"),
        id,
        project: "project".into(),
        resource_locks: None,
        tags: None,
    }
}

const EDGE_KINDS: [EdgeKind; 10] = [
    EdgeKind::Capability,
    EdgeKind::Configuration,
    EdgeKind::Conservative,
    EdgeKind::Database,
    EdgeKind::Executed,
    EdgeKind::Fixture,
    EdgeKind::Import,
    EdgeKind::Lazy,
    EdgeKind::Route,
    EdgeKind::View,
];

const CONFIDENCES: [EdgeConfidence; 4] = [
    EdgeConfidence::Conservative,
    EdgeConfidence::Exact,
    EdgeConfidence::Inferred,
    EdgeConfidence::Observed,
];

fn generate_impact_graph(source: &mut Source) -> TiaImpactGraph {
    let count = source.int(0..=source.size().min(20));
    let mut suites: Vec<TiaSuiteDescriptor> = Vec::with_capacity(count);
    let mut observations = Vec::new();
    for index in 0..count {
        let mut next = suite(format!("suite-{}-{index}", unicode_text(source)), index);
        // Every edge points to an earlier suite. Collections may arrive in any order.
        if source.bool() {
            next.depends_on = Some(
                suites
                    .iter()
                    .rev()
                    .filter(|_| source.bool_with(0.35))
                    .map(|suite| suite.id.clone())
                    .collect(),
            );
        }
        next.tags = source.bool().then(|| vec!["z".into(), "a".into()]);
        next.resource_locks = source.bool().then(|| vec!["db".into(), "cache".into()]);
        for edge in 0..source.int(0..=3) {
            observations.push(TiaDependencyObservation {
                confidence: *source.pick(&CONFIDENCES),
                kind: *source.pick(&EDGE_KINDS),
                source: format!("src/{edge}.ts"),
                suite_id: next.id.clone(),
            });
        }
        suites.push(next);
    }
    if source.bool() {
        suites.reverse();
    }
    TiaImpactGraph {
        complete: source.bool(),
        environment_fingerprint: unicode_text(source),
        fingerprint: format!("fp-{}", unicode_text(source)),
        invalidators: source.bool().then(|| {
            (0..source.int(0..=4))
                .rev()
                .map(|index| TiaInvalidator {
                    pattern: format!("config-{index}.*"),
                    reason: format!("reason-{}", unicode_text(source)),
                })
                .collect()
        }),
        known_sources: source.bool().then(|| {
            (0..source.int(0..=count))
                .rev()
                .map(|index| format!("src/{index}.ts"))
                .collect()
        }),
        observations,
        protocol_version: TIA_PROTOCOL_VERSION,
        suites,
    }
}

fn remove_suite(graph: &mut TiaImpactGraph, index: usize) {
    let id = graph.suites.remove(index).id;
    graph.observations.retain(|edge| edge.suite_id != id);
    for dependencies in graph
        .suites
        .iter_mut()
        .filter_map(|suite| suite.depends_on.as_mut())
    {
        dependencies.retain(|dependency| *dependency != id);
    }
}

#[ephyra::generator]
fn valid_impact_graph(graph: &TiaImpactGraph) -> bool {
    parse_impact_graph(&json!(graph)).is_ok()
}

fn impact_metrics(graph: &TiaImpactGraph, _: usize) -> Vec<(&'static str, f64)> {
    // Counts size and connectivity before canonicalization.
    let dependencies: usize = graph
        .suites
        .iter()
        .map(|suite| suite.depends_on.as_ref().map_or(0, Vec::len))
        .sum();
    vec![
        ("suites", graph.suites.len() as f64),
        ("dependencies", dependencies as f64),
        ("observations", graph.observations.len() as f64),
    ]
}

#[ephyra::generator(valid_impact_graph, metrics = impact_metrics)]
fn impact_graphs() -> impl Gen<Value = TiaImpactGraph> {
    generate_impact_graph
        .with_shrink(|graph, visit| {
            // Each step removes a suite (and incident edges) or an optional list.
            if !graph.suites.is_empty() {
                let mut smaller = graph.clone();
                remove_suite(&mut smaller, graph.suites.len() - 1);
                visit(smaller)?;
            }
            for (index, suite) in graph.suites.iter().enumerate() {
                if suite.depends_on.is_some() {
                    let mut smaller = graph.clone();
                    smaller.suites[index].depends_on = None;
                    visit(smaller)?;
                }
            }
            ControlFlow::Continue(())
        })
        .with_mutate(|graph, source| {
            let mut graph = graph.clone();
            let count = graph.suites.len();
            match source.int(0..=3) {
                0 if count > 0 => remove_suite(&mut graph, source.index(count)),
                1 if count > 1 => graph.suites.swap(source.index(count), source.index(count)),
                2 => return generate_impact_graph(source),
                _ => graph.complete = !graph.complete,
            }
            graph
        })
}

fn impact_contents(graph: &TiaImpactGraph) -> Value {
    // Every array in the impact protocol is an unordered collection. Sort by
    // serialized content to compare membership independently of wire ordering.
    fn sort_collections(value: &mut Value) {
        match value {
            Value::Object(fields) => fields.values_mut().for_each(sort_collections),
            Value::Array(items) => {
                items.iter_mut().for_each(sort_collections);
                items.sort_by_cached_key(Value::to_string);
            }
            _ => {}
        }
    }

    let mut value = json!(graph);
    sort_collections(&mut value);
    value
}

#[ephyra::test(gen = impact_graphs(), config = crate::coverage_for("tiacore_wire"))]
fn impact_graph_roundtrips_in_canonical_order(mut graph: TiaImpactGraph) {
    let expected = canonical_graph(graph.clone());
    assert_eq!(impact_contents(&graph), impact_contents(&expected));
    assert_eq!(canonical_graph(expected.clone()), expected);
    assert_eq!(parse_impact_graph(&json!(graph)).unwrap(), expected);
    graph.suites.reverse();
    graph.observations.reverse();
    if let Some(sources) = &mut graph.known_sources {
        sources.reverse();
    }
    if let Some(invalidators) = &mut graph.invalidators {
        invalidators.reverse();
    }
    for suite in &mut graph.suites {
        for list in [
            &mut suite.depends_on,
            &mut suite.resource_locks,
            &mut suite.tags,
        ]
        .into_iter()
        .flatten()
        {
            list.reverse();
        }
    }
    assert_eq!(parse_impact_graph(&json!(graph)).unwrap(), expected);
    let encoded = serde_json::to_vec(&expected).unwrap();
    assert_eq!(
        parse_impact_graph(&serde_json::from_slice(&encoded).unwrap()).unwrap(),
        expected
    );
}

fn assert_invalid_impact(value: &Value, reason: &str) {
    let error = parse_impact_graph(value).unwrap_err().to_string();
    assert!(error.contains(reason), "expected {reason:?}, got {error:?}");
}

#[ephyra::test(gen = impact_graphs(), config = crate::coverage_for("tiacore_wire"))]
fn impact_graph_rejects_each_invalid_relation(mut graph: TiaImpactGraph) {
    let first = graph.suites.len();
    let second = first + 1;
    graph.suites.extend([
        suite("fixture-first".into(), first),
        suite("fixture-second".into(), second),
    ]);
    graph.suites[second].depends_on = Some(vec!["fixture-first".into()]);
    let valid = json!(graph);
    assert!(parse_impact_graph(&valid).is_ok());

    let mut invalid = valid.clone();
    invalid["suites"][second]["id"] = json!("fixture-first");
    assert_invalid_impact(&invalid, "suites contains duplicate values");

    let mut invalid = valid.clone();
    invalid["suites"][second]["dependsOn"] = json!(["missing"]);
    assert_invalid_impact(&invalid, "depends on unknown suite");

    let mut invalid = valid.clone();
    invalid["observations"].as_array_mut().unwrap().push(
        json!({"confidence":"exact", "kind":"import", "source":"src/a.ts", "suiteId":"missing"}),
    );
    assert_invalid_impact(&invalid, "observation references unknown suite");

    let mut invalid = valid.clone();
    invalid["suites"][first]["dependsOn"] = json!(["fixture-second"]);
    assert_invalid_impact(&invalid, "suite dependency cycle");

    let mut invalid = valid.clone();
    invalid["unexpected"] = json!(true);
    assert_invalid_impact(&invalid, "unknown field `unexpected`");

    let mut invalid = valid;
    invalid["suites"][first]["unexpected"] = json!(true);
    assert_invalid_impact(&invalid, "unknown field `unexpected`");
}
