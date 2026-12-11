//! Maestro flow discovery, transitive dependencies and device-locked execution.

mod flows;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
};

use serde::Serialize;
use tiacore_core::canonical::cmp_utf16;
use tiacore_engine::host_path::resolve_path;
use tiacore_wire::{
    protocol::{
        EdgeConfidence, EdgeKind, TiaDependencyObservation, TiaImpactGraph, TiaImpactPlan,
        TiaInvalidator, TiaSuiteDescriptor,
    },
    TiaError,
};

use crate::{path_text, project_path, sorted, RunOptions, Session, SuitesResult};
use flows::Flow;

const ADAPTER: &str = "maestro";

#[derive(Clone, Debug)]
pub struct Options {
    pub common: RunOptions,
    pub flows: PathBuf,
    pub include_tags: Vec<String>,
    pub exclude_tags: Vec<String>,
    pub max_concurrency: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            common: RunOptions::default(),
            flows: "e2e".into(),
            include_tags: Vec::new(),
            exclude_tags: Vec::new(),
            max_concurrency: 1,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suite {
    pub adapter: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    pub file: String,
    pub id: String,
    pub name: String,
    pub project: String,
    pub resource_locks: Vec<String>,
    pub tags: Vec<String>,
    pub depends_on: Vec<String>,
}

fn suites(flows: &HashMap<String, Flow>, project: &str) -> Vec<Suite> {
    let id = |file: &str| format!("{ADAPTER}:{project}:{file}");
    let mut suites = Vec::new();
    for (file, flow) in flows.iter().filter(|(_, flow)| flow.included) {
        // An excluded helper can lead back into the included suite catalog.
        let mut seen = HashSet::new();
        let mut pending: Vec<_> = flow.runs.iter().collect();
        let mut depends_on = Vec::new();
        while let Some(target) = pending.pop() {
            if !seen.insert(target) {
                continue;
            }
            if let Some(dependency) = flows.get(target) {
                if dependency.included {
                    depends_on.push(id(target));
                } else {
                    pending.extend(&dependency.runs);
                }
            }
        }
        suites.push(Suite {
            adapter: ADAPTER,
            app_id: flow.app_id.clone(),
            file: file.clone(),
            id: id(file),
            name: flow.name.clone(),
            project: project.into(),
            resource_locks: vec!["maestro-device".into()],
            tags: flow.tags.clone(),
            depends_on: sorted(depends_on),
        });
    }
    suites.sort_by(|a, b| cmp_utf16(&a.id, &b.id));
    suites
}

fn observations(suites: &[Suite], flows: &HashMap<String, Flow>) -> Vec<TiaDependencyObservation> {
    let by_id: HashMap<_, _> = suites.iter().map(|s| (&s.id, s)).collect();
    // A variable could refer to any asset. Leave all such changes unknown in this case.
    let follow_assets = !flows.values().any(|flow| flow.variable_uses);
    let mut edges = Vec::new();
    let mut fixtures = Vec::new();
    for suite in suites {
        let edge = |source: &str, kind| TiaDependencyObservation {
            confidence: EdgeConfidence::Exact,
            kind,
            source: source.into(),
            suite_id: suite.id.clone(),
        };
        edges.push(edge(&suite.file, EdgeKind::Configuration));
        let mut included = HashSet::from([&suite.file]);
        let mut queue = VecDeque::from([suite]);
        while let Some(current) = queue.pop_front() {
            for id in &current.depends_on {
                let dependency = by_id[id];
                if included.insert(&dependency.file) {
                    edges.push(edge(&dependency.file, EdgeKind::Fixture));
                    queue.push_back(dependency);
                }
            }
        }
        let mut seen = HashSet::new();
        let mut used = HashSet::new();
        let mut pending = vec![&suite.file];
        while let Some(file) = pending.pop() {
            if !seen.insert(file) {
                continue;
            }
            let Some(flow) = flows.get(file) else {
                continue;
            };
            if !flow.included {
                used.insert(file);
            }
            if follow_assets {
                used.extend(&flow.uses);
            }
            pending.extend(&flow.runs);
        }
        for source in sorted(
            used.difference(&included)
                .map(|file| (*file).clone())
                .collect(),
        ) {
            fixtures.push(edge(&source, EdgeKind::Fixture));
        }
    }
    edges.extend(fixtures);
    edges
}

pub fn discover(options: &Options) -> Result<Vec<Suite>, TiaError> {
    let root = options.common.root()?;
    let directory = resolve_path(&root, path_text(&options.flows)?);
    Ok(suites(
        &flows::read(&root, &directory, options)?,
        &options.common.project,
    ))
}

pub fn create_graph(options: &Options) -> Result<TiaImpactGraph, TiaError> {
    let root = options.common.root()?;
    let directory = resolve_path(&root, path_text(&options.flows)?);
    let flows = flows::read(&root, &directory, options)?;
    let suites = suites(&flows, &options.common.project);
    let descriptors = suites
        .iter()
        .map(|s| TiaSuiteDescriptor {
            adapter: ADAPTER.into(),
            depends_on: Some(s.depends_on.clone()),
            file: s.file.clone(),
            id: s.id.clone(),
            project: s.project.clone(),
            resource_locks: Some(s.resource_locks.clone()),
            tags: Some(s.tags.clone()),
        })
        .collect();
    let mut invalidators = Vec::new();
    for name in ["config.yaml", "config.yml"] {
        invalidators.push(TiaInvalidator {
            pattern: project_path(&root, &resolve_path(&directory, name))?,
            reason: "Maestro workspace configuration changed".into(),
        });
    }
    let mut graph = options.common.new_graph(&suites, descriptors, invalidators);
    graph.observations = observations(&suites, &flows);
    Ok(graph)
}

pub fn plan(options: &Options) -> Result<TiaImpactPlan, TiaError> {
    Session::open(ADAPTER, &options.common, &[])?.plan(&create_graph(options)?, None)
}

pub fn run(options: &Options) -> Result<SuitesResult, TiaError> {
    let mut session = Session::open(ADAPTER, &options.common, &[])?;
    let graph = create_graph(options)?;
    let plan = session.plan(&graph, None)?;
    session.execute(graph, plan, "test", options.max_concurrency)
}
