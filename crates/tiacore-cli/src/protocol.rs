use serde_json::{json, Value};
use tiacore_core::canonical::sort_utf16;
use tiacore_engine::plan::protocol::{
    merge_impact_graphs, plan_validated_graph, ExecutionPolicy, ImpactPlanInput,
};
use tiacore_wire::{
    canonical::{canonical_graph, canonical_json_value},
    protocol::{
        decode_impact_graph_for_plan, parse_impact_graph, TiaImpactGraph, TiaSuiteDescriptor,
    },
    TiaError,
};

use crate::{
    dispatch::{Action, Invocation},
    io::invalid,
    CliIo,
};

pub(crate) fn run(args: &Invocation, io: &mut CliIo<'_>) -> Result<(), TiaError> {
    let output = args.get("output");
    match args.action() {
        Action::Plan => plan(args, io),
        Action::Merge => {
            let graphs = args
                .all("graph")
                .iter()
                .map(|path| io.read_json(path))
                .collect::<Result<Vec<_>, _>>()?;
            io.emit_json(&merge_impact_graphs(&graphs)?, output)
        }
        action => {
            let graph = parse_impact_graph(&io.read_json(args.get("graph").unwrap())?)?;
            let result = match action {
                Action::Canonicalize => canonical_json_value(&json!(canonical_graph(graph))),
                Action::Inspect => inspect(&graph),
                _ => validation(&graph),
            };
            io.emit_json(&result, output)
        }
    }
}

fn validation(graph: &TiaImpactGraph) -> Value {
    json!({ "ok": true, "protocolVersion": graph.protocol_version, "suites": graph.suites.len() })
}

fn inspect(graph: &TiaImpactGraph) -> Value {
    let mut adapters: Vec<_> = graph
        .suites
        .iter()
        .map(|suite| suite.adapter.clone())
        .collect();
    sort_utf16(&mut adapters);
    adapters.dedup();
    json!({
        "adapters": adapters, "complete": graph.complete,
        "environmentFingerprint": graph.environment_fingerprint,
        "fingerprint": graph.fingerprint, "observations": graph.observations.len(),
        "protocolVersion": graph.protocol_version, "suites": graph.suites.len(),
    })
}

fn policy(value: Value) -> Result<ExecutionPolicy, TiaError> {
    let Some(fields) = value.as_object() else {
        return Err(invalid("TIA execution policy Expected object"));
    };
    for (key, expected, accepts) in [
        (
            "allowedSuites",
            "an array of strings",
            strings as fn(&Value) -> bool,
        ),
        ("expectedEnvironmentFingerprint", "string", Value::is_string),
        ("expectedFingerprint", "string", Value::is_string),
        ("forceFull", "boolean", Value::is_boolean),
        ("ignoreChanges", "an array of strings", strings),
        ("onUnknownChange", "\"full\" | \"ignore\"", unknown_change),
    ] {
        if fields.get(key).is_some_and(|value| !accepts(value)) {
            return Err(invalid(format!(
                "TIA execution policy {key} Expected {expected}"
            )));
        }
    }
    serde_json::from_value(value).map_err(|error| invalid(format!("TIA execution policy {error}")))
}

fn strings(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(Value::is_string))
}

fn unknown_change(value: &Value) -> bool {
    matches!(value.as_str(), Some("full" | "ignore"))
}

fn plan(args: &Invocation, io: &mut CliIo<'_>) -> Result<(), TiaError> {
    let mut execution_policy = if let Some(path) = args.get("policy") {
        policy(io.read_json(path)?)?
    } else {
        ExecutionPolicy::default()
    };
    execution_policy.force_full |= args.enabled("force-full", false);

    let catalog = io.read_json(args.get("catalog").unwrap())?;
    if !catalog.is_array() {
        return Err(invalid("TIA suite catalog must be an array"));
    }
    let catalog: Vec<TiaSuiteDescriptor> =
        serde_path_to_error::deserialize(catalog).map_err(|error| {
            invalid(format!(
                "TIA suite catalog {} {}",
                error.path(),
                error.inner()
            ))
        })?;
    let changes = io.read_json(args.get("changes").unwrap())?;
    let changes = if changes.is_object() {
        changes["files"].clone()
    } else {
        changes
    };
    let changes: Vec<String> = serde_json::from_value(changes)
        .map_err(|_| invalid("TIA change set must be a string array or an object with files"))?;
    let graph = args
        .get("graph")
        .map(|path| decode_impact_graph_for_plan(&io.read_json(path)?))
        .transpose()?;
    let plan = plan_validated_graph(ImpactPlanInput {
        catalog: &catalog,
        changes: &changes,
        current_environment_fingerprint: args.get("environment-fingerprint").unwrap(),
        current_fingerprint: args.get("fingerprint").unwrap(),
        graph: graph.as_ref(),
        policy: &execution_policy,
    })?;
    io.emit_json(&plan, args.get("output"))
}
