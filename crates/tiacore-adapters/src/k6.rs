//! k6 profile discovery and fail-closed local module analysis.

mod imports;

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;
use tiacore_engine::host_path::resolve_path;
use tiacore_wire::{
    protocol::{
        EdgeConfidence, EdgeKind, TiaDependencyObservation, TiaImpactGraph, TiaImpactPlan,
        TiaSuiteDescriptor,
    },
    TiaError,
};

use crate::{
    files_under, io_error, path_text, project_path, sorted, RunOptions, Session, SuitesResult,
};

const ADAPTER: &str = "k6";
const EXTENSIONS: &[&str] = &["js", "mjs", "ts"];

#[derive(Clone, Debug)]
pub struct Options {
    pub common: RunOptions,
    pub profiles: PathBuf,
    pub allowed_profiles: Option<Vec<String>>,
    pub max_concurrency: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            common: RunOptions::default(),
            profiles: "k6/profiles".into(),
            allowed_profiles: None,
            max_concurrency: 1,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suite {
    pub adapter: &'static str,
    pub file: String,
    pub id: String,
    pub profile: String,
    pub project: String,
    pub resource_locks: Vec<String>,
}

pub fn discover(options: &Options) -> Result<Vec<Suite>, TiaError> {
    let root = options.common.root()?;
    let project = &options.common.project;
    let directory = resolve_path(&root, path_text(&options.profiles)?);
    let mut suites = Vec::new();
    for name in files_under(&directory, false, &[])? {
        let Some((profile, extension)) = name.rsplit_once('.') else {
            continue;
        };
        if !EXTENSIONS.contains(&extension) {
            continue;
        }
        let file = project_path(&root, &resolve_path(&directory, &name))?;
        suites.push(Suite {
            adapter: ADAPTER,
            id: format!("{ADAPTER}:{project}:{file}"),
            file,
            profile: profile.into(),
            project: project.clone(),
            resource_locks: vec!["performance-host".into()],
        });
    }
    Ok(suites)
}

fn allowed(suites: &[Suite], profiles: Option<&[String]>) -> Result<Option<Vec<String>>, TiaError> {
    let Some(profiles) = profiles else {
        return Ok(None);
    };
    let mut counts: HashMap<_, usize> = profiles.iter().map(|name| (name, 0)).collect();
    let mut ids = Vec::new();
    for suite in suites {
        if let Some(count) = counts.get_mut(&suite.profile) {
            *count += 1;
            ids.push(suite.id.clone());
        }
    }
    if counts.values().any(|&count| count != 1) {
        return Err(TiaError::Invalid(
            "k6 policy names an unknown or duplicate profile".into(),
        ));
    }
    Ok(Some(ids))
}

fn local_imports(root: &str, file: &str) -> Result<Option<Vec<String>>, TiaError> {
    let path = Path::new(root).join(file);
    let source = match fs::read_to_string(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => return Ok(None),
        result => result.map_err(io_error)?,
    };
    let Some(specifiers) = imports::specifiers(source.trim_start_matches('\u{feff}')) else {
        return Ok(None);
    };
    let parent = path_text(path.parent().unwrap())?;
    let mut files = Vec::new();
    for name in specifiers.iter().filter(|name| name.starts_with('.')) {
        let mut candidate = resolve_path(parent, name);
        if Path::new(&candidate).extension().is_none() {
            let Some(path) = EXTENSIONS
                .iter()
                .map(|ext| format!("{candidate}.{ext}"))
                .find(|path| Path::new(path).is_file())
            else {
                continue;
            };
            candidate = path;
        }
        if Path::new(&candidate).is_file() {
            files.push(project_path(root, &candidate)?);
        }
    }
    Ok(Some(files))
}

fn scan(
    root: &str,
    options: &Options,
    suites: &[Suite],
) -> Result<(TiaImpactGraph, Option<String>), TiaError> {
    let descriptors = suites
        .iter()
        .map(|s| TiaSuiteDescriptor {
            adapter: ADAPTER.into(),
            depends_on: None,
            file: s.file.clone(),
            id: s.id.clone(),
            project: s.project.clone(),
            resource_locks: Some(s.resource_locks.clone()),
            tags: None,
        })
        .collect();
    let mut graph = options.common.new_graph(suites, descriptors, Vec::new());
    let mut cache = HashMap::new();
    let mut failure = None;
    'suite: for suite in suites {
        let mut visited = HashSet::new();
        let mut pending = vec![suite.file.clone()];
        while let Some(file) = pending.pop() {
            if !visited.insert(file.clone()) {
                continue;
            }
            let imports = match cache.entry(file.clone()) {
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(local_imports(root, &file)?)
                }
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            };
            let Some(imports) = imports else {
                graph.complete = false;
                failure.get_or_insert_with(|| {
                    format!("k6 import analysis failed for {file}: Parse error")
                });
                continue 'suite;
            };
            pending.extend(imports.iter().cloned());
        }
        for source in sorted(visited.into_iter().collect()) {
            graph.observations.push(TiaDependencyObservation {
                confidence: EdgeConfidence::Exact,
                kind: if source == suite.file {
                    EdgeKind::Configuration
                } else {
                    EdgeKind::Import
                },
                source,
                suite_id: suite.id.clone(),
            });
        }
    }
    Ok((graph, failure))
}

/// Standalone recording rejects partial scans. Execution instead falls back to full.
pub fn create_graph(options: &Options) -> Result<TiaImpactGraph, TiaError> {
    let (graph, failure) = scan(&options.common.root()?, options, &discover(options)?)?;
    match failure {
        Some(reason) => Err(TiaError::Invalid(reason)),
        None => Ok(graph),
    }
}

fn prepare(
    options: &Options,
    session: &mut Session<'_>,
) -> Result<(TiaImpactGraph, TiaImpactPlan), TiaError> {
    let suites = discover(options)?;
    let allowed = allowed(&suites, options.allowed_profiles.as_deref())?;
    let (graph, failure) = scan(&session.root, options, &suites)?;
    let mut plan = session.plan(&graph, allowed)?;
    if let Some(reason) = failure {
        plan.reasons = plan
            .selected
            .iter()
            .map(|id| (id.clone(), vec![reason.clone()]))
            .collect();
        plan.reason = reason;
    }
    Ok((graph, plan))
}

pub fn plan(options: &Options) -> Result<TiaImpactPlan, TiaError> {
    let mut session = Session::open(ADAPTER, &options.common, &[])?;
    Ok(prepare(options, &mut session)?.1)
}

pub fn run(options: &Options) -> Result<SuitesResult, TiaError> {
    let mut session = Session::open(ADAPTER, &options.common, &[])?;
    let (graph, plan) = prepare(options, &mut session)?;
    session.execute(graph, plan, "run", options.max_concurrency)
}
