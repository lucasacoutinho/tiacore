use tiacore_wire::{
    runtime_graph::BaselineSource,
    verification::{RunMode, RunPlanBaselineOrigin, RunPlanDecision, TiaReplayRunEvent},
};

pub fn format_run_plan_details(plan: &TiaReplayRunEvent, maximum_decisions: usize) -> Vec<String> {
    let baseline = &plan.baseline;
    let description = match baseline.origin {
        RunPlanBaselineOrigin::None => "none".into(),
        origin => {
            let origin = if origin == RunPlanBaselineOrigin::Local {
                "local"
            } else {
                "artifact"
            };
            let source = match baseline.source {
                Some(BaselineSource::Git) => " git",
                Some(BaselineSource::Filesystem) => " filesystem",
                None => "",
            };
            let mut description = format!("{origin}{source} graph");
            if let Some(sha) = &baseline.sha {
                description.push_str(&format!(" at {}", sha.chars().take(12).collect::<String>()));
            }
            if let Some(provider) = &baseline.provider {
                description.push_str(&format!(" from {provider}"));
            }
            description
        }
    };
    let mut lines = vec![format!(
        "TIA baseline: {description} ({}).",
        baseline.reason
    )];
    if plan.mode != RunMode::Replay {
        return lines;
    }
    for decision in plan.decisions.iter().take(maximum_decisions) {
        let (label, reasons) = match decision {
            RunPlanDecision::Run { reasons } => ("full run".into(), reasons),
            RunPlanDecision::TestCase { file, id, reasons } => (format!("{file}#{id}"), reasons),
            RunPlanDecision::TestFile { file, reasons } => (file.clone(), reasons),
        };
        lines.push(format!("TIA selected {label}: {}.", reasons.join("; ")));
    }
    let omitted = plan.decisions.len().saturating_sub(maximum_decisions);
    if omitted > 0 {
        lines.push(format!(
            "TIA selection: {} omitted.",
            crate::plural(omitted, "additional decision")
        ));
    }
    lines
}
