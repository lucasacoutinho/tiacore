//! Class-level impact analysis and JUnit report attribution for Gradle.

mod reports;
mod sources;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::Path,
    time::SystemTime,
};

use serde::Serialize;
use tiacore_core::canonical::cmp_utf16;
use tiacore_engine::{glob::GlobMatcher, plan::protocol::normalize_protocol_path};
use tiacore_wire::{
    protocol::{TiaImpactGraph, TiaImpactPlan, TiaInvalidator, TiaSuiteDescriptor},
    verification::TiaSuiteOutcome,
    TiaError,
};

use crate::{files_under, io_error, sorted, Planned, RunOptions, Session};

pub use reports::{parse_junit_report, read_junit_reports, CaseStatus, JUnitCase};

const ADAPTER: &str = "gradle-junit";
const INVALIDATORS: &[(&str, &str)] = &[
    ("**/*.gradle", "Gradle build configuration changed"),
    ("**/*.gradle.kts", "Gradle build configuration changed"),
    ("**/gradle.properties", "Gradle properties changed"),
    ("**/settings.gradle", "Gradle settings changed"),
    ("**/settings.gradle.kts", "Gradle settings changed"),
    (
        "**/gradle/*.versions.toml",
        "Gradle version catalog changed",
    ),
    ("**/buildSrc/**", "Gradle build logic changed"),
];

#[derive(Clone, Debug)]
pub struct Options {
    pub common: RunOptions,
    /// Project-relative globs or directory roots.
    pub tests: Vec<String>,
    pub sources: Vec<String>,
    pub task: String,
    pub reports: Vec<String>,
    pub require_reports: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            common: RunOptions::default(),
            tests: vec![
                "**/src/test/**/*.{java,kt}".into(),
                "**/src/androidTest/**/*.{java,kt}".into(),
            ],
            sources: vec![
                "**/src/main/**/*.{java,kt}".into(),
                "**/src/testFixtures/**/*.{java,kt}".into(),
            ],
            task: "test".into(),
            reports: vec!["**/build/test-results/**/*.xml".into()],
            require_reports: true,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suite {
    pub adapter: &'static str,
    pub class_name: String,
    pub file: String,
    pub id: String,
    pub project: String,
}

#[derive(Debug)]
pub struct RunResult {
    pub cases: Vec<JUnitCase>,
    pub plan: TiaImpactPlan,
    pub status: i32,
    pub success: bool,
}

fn matcher(root: &Path, patterns: &[String]) -> GlobMatcher {
    let patterns: Vec<_> = patterns
        .iter()
        .map(|pattern| {
            if root.join(pattern).is_dir() {
                format!("{}/**/*.{{java,kt}}", pattern.trim_end_matches('/'))
            } else {
                pattern.clone()
            }
        })
        .collect();
    GlobMatcher::new(&patterns)
}

fn tests(root: &str, options: &Options, files: &[String]) -> Result<Vec<Suite>, TiaError> {
    let project = &options.common.project;
    let matcher = matcher(Path::new(root), &options.tests);
    let mut suites = Vec::new();
    for file in files.iter().filter(|file| matcher.is_match(file)) {
        let text = fs::read_to_string(Path::new(root).join(file)).map_err(io_error)?;
        suites.push(Suite {
            adapter: ADAPTER,
            class_name: sources::class_name(file, &text),
            id: format!("{ADAPTER}:{project}:{file}"),
            project: project.clone(),
            file: file.clone(),
        });
    }
    Ok(suites)
}

pub fn discover(options: &Options) -> Result<Vec<Suite>, TiaError> {
    let root = options.common.root()?;
    tests(
        &root,
        options,
        &files_under(&root, true, &["build", "node_modules"])?,
    )
}

fn catalog(options: &Options, suites: &[Suite]) -> TiaImpactGraph {
    let descriptors = suites
        .iter()
        .map(|suite| TiaSuiteDescriptor {
            adapter: ADAPTER.into(),
            depends_on: None,
            file: suite.file.clone(),
            id: suite.id.clone(),
            project: suite.project.clone(),
            resource_locks: None,
            tags: None,
        })
        .collect();
    let invalidators = INVALIDATORS
        .iter()
        .map(|&(pattern, reason)| TiaInvalidator {
            pattern: pattern.into(),
            reason: reason.into(),
        })
        .collect();
    let mut ordered: Vec<_> = suites.iter().collect();
    ordered.sort_by(|a, b| cmp_utf16(&a.id, &b.id));
    options
        .common
        .new_graph(&ordered, descriptors, invalidators)
}

/// Link the supplied catalog. Test paths are literal, even when they contain glob characters.
pub fn create_graph(options: &Options, suites: &[Suite]) -> Result<TiaImpactGraph, TiaError> {
    let root = options.common.root()?;
    let mut graph = catalog(options, suites);
    let matcher = matcher(Path::new(&root), &options.sources);
    let mut paths = files_under(&root, true, &["build", "buildSrc", "node_modules"])?;
    paths.retain(|path| matcher.is_match(path));
    for suite in suites {
        paths.push(normalize_protocol_path(&suite.file)?);
    }
    let paths = sorted(paths);
    let mut files = HashMap::new();
    for file in &paths {
        match fs::read_to_string(Path::new(&root).join(file)) {
            Ok(text) => {
                files.insert(file.clone(), text);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    graph.known_sources = Some(paths);
    sources::link(&mut graph, &files, suites);
    Ok(graph)
}

fn session(options: &Options) -> Result<Session<'_>, TiaError> {
    let mut outputs = options.reports.clone();
    outputs.extend(["**/build/**".into(), "**/.gradle/**".into()]);
    Session::open("gradle", &options.common, &outputs)
}

fn planning_graph(options: &Options, suites: &[Suite]) -> Result<TiaImpactGraph, TiaError> {
    if options.common.changes.is_some() {
        // Explicit planning only needs the test catalog, even when sources are unavailable.
        Ok(catalog(options, suites))
    } else {
        create_graph(options, suites)
    }
}

pub fn plan(options: &Options) -> Result<TiaImpactPlan, TiaError> {
    Ok(session(options)?
        .plan(planning_graph(options, &discover(options)?)?, None)?
        .phase
        .plan)
}

fn execute(
    planned: &Session<'_, Planned>,
    options: &Options,
    chosen: &[&Suite],
) -> Result<(i32, reports::Report), TiaError> {
    let session = &planned.context;
    let root = Path::new(&session.root);
    let wrapper = root.join(if cfg!(windows) {
        "gradlew.bat"
    } else {
        "gradlew"
    });
    let mut command = planned.command(wrapper.as_os_str());
    command
        .args(options.common.command_arguments.iter().flatten())
        .arg(&options.task);
    for suite in chosen {
        command.arg("--tests").arg(&suite.class_name);
    }

    // Use the filesystem's clock and timestamp precision, even on coarse filesystems.
    let marker = session.path.parent().and_then(|directory| {
        fs::create_dir_all(directory).ok()?;
        tempfile::Builder::new()
            .prefix("gradle-run-")
            .tempfile_in(directory)
            .ok()
    });
    let started = marker
        .as_ref()
        .and_then(|file| file.as_file().metadata().ok()?.modified().ok())
        .unwrap_or_else(SystemTime::now);
    let status = command.status().map_err(io_error)?.code().unwrap_or(1);
    let read = || reports::read(root, &options.reports, Some(started));
    let report = if status == 0 {
        read()?
    } else if session.target.is_some() {
        read().unwrap_or_default()
    } else {
        reports::Report::default()
    };
    Ok((status, report))
}

pub fn run(options: &Options) -> Result<RunResult, TiaError> {
    let session = session(options)?;
    let suites = discover(options)?;
    let graph = planning_graph(options, &suites)?;
    let mut planned = session.plan(graph, None)?;
    let selected: HashSet<_> = planned.phase.plan.selected.iter().collect();
    let chosen: Vec<_> = suites.iter().filter(|s| selected.contains(&s.id)).collect();
    let (exit, report) = if chosen.is_empty() {
        (0, reports::Report::default())
    } else {
        execute(&planned, options, &chosen)?
    };
    let by_class = reports::outcomes(&report.cases);
    let outcomes: BTreeMap<_, _> = chosen
        .iter()
        .map(|suite| {
            let outcome = by_class
                .get(suite.class_name.as_str())
                .copied()
                .unwrap_or(TiaSuiteOutcome::Unknown);
            (suite.id.clone(), outcome)
        })
        .collect();
    let missing = outcomes.values().any(|o| *o == TiaSuiteOutcome::Unknown);
    let status = if exit == 0 && (report.failed || options.require_reports && missing) {
        1
    } else {
        exit
    };
    let promote = status == 0 && !missing && !chosen.is_empty();
    let plan = if promote || planned.context.target.is_some() {
        if options.common.changes.is_some() {
            planned.phase.graph = create_graph(options, &suites)?;
        }
        planned.finish(status, outcomes, promote)?
    } else {
        planned.phase.plan
    };
    Ok(RunResult {
        cases: if exit == 0 { report.cases } else { Vec::new() },
        plan,
        status,
        success: status == 0,
    })
}
