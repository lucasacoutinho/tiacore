#![forbid(unsafe_code)]

pub mod cargo;
pub mod go;
pub mod gradle;
pub mod k6;
pub mod maestro;
mod output;
mod package_state;

use std::{
    collections::{BTreeMap, HashSet},
    ffi::{OsStr, OsString},
    fs,
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};
use tiacore_core::canonical::{dedup_sorted_utf16, sort_utf16};
use tiacore_engine::{
    baseline::{
        fingerprint::{hash_bytes, hash_file, UNAVAILABLE_HASH},
        LiveBaselines,
    },
    glob::GlobMatcher,
    host_path::{project_file, relative_path, resolve_path, strip_verbatim},
    plan::protocol::{
        create_impact_plan, normalize_protocol_path, ExecutionPolicy, ImpactPlanInput,
        UnknownChange,
    },
    scheduling::{aggregate_status, execute_suites, SuiteExecution},
    verification_snapshot::{
        verification_target, write_protocol_verification_snapshot, ProtocolSnapshotInput,
        VerificationTarget, TIA_VERIFICATION_DIRECTORY_ENV, TIA_VERIFICATION_PHASE_ENV,
    },
};
use tiacore_wire::{
    ports::BaselineBackend,
    protocol::{
        TiaImpactGraph, TiaImpactPlan, TiaInvalidator, TiaSuiteDescriptor, TIA_PROTOCOL_VERSION,
    },
    runtime_graph::{Baseline, BaselineSource},
    verification::TiaSuiteOutcome,
    TiaError,
};

/// Common inputs for the three file-based external runners.
#[derive(Clone, Debug)]
pub struct RunOptions {
    pub root: PathBuf,
    pub project: String,
    pub command: Option<OsString>,
    pub command_arguments: Option<Vec<OsString>>,
    pub environment: BTreeMap<OsString, OsString>,
    pub environment_fingerprint: String,
    pub fingerprint: Option<String>,
    /// None uses LiveBaselines. Some (including an empty list) is authoritative.
    pub changes: Option<Vec<String>>,
    /// Optional prior graph for explicit changes.
    pub graph: Option<TiaImpactGraph>,
    /// Defaults to `.tia/<runner>/state.json` (automatic) or `graph.json` (explicit).
    pub graph_path: Option<PathBuf>,
    pub force_full: bool,
    pub ignore_changes: Vec<String>,
    pub on_unknown_change: UnknownChange,
    pub invalidators: Vec<TiaInvalidator>,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            root: ".".into(),
            project: "default".into(),
            command: None,
            command_arguments: None,
            environment: BTreeMap::new(),
            environment_fingerprint: String::new(),
            fingerprint: None,
            changes: None,
            graph: None,
            graph_path: None,
            force_full: false,
            ignore_changes: Vec::new(),
            on_unknown_change: UnknownChange::Full,
            invalidators: Vec::new(),
        }
    }
}

impl RunOptions {
    fn root(&self) -> Result<String, TiaError> {
        let path = fs::canonicalize(&self.root).map_err(io_error)?;
        Ok(strip_verbatim(path_text(&path)?))
    }

    fn variable(&self, key: &str) -> Option<String> {
        self.environment
            .get(OsStr::new(key))
            .cloned()
            .or_else(|| std::env::var_os(key))
            .map(|value| value.to_string_lossy().into_owned())
    }

    fn new_graph(
        &self,
        catalog: &[impl Serialize],
        suites: Vec<TiaSuiteDescriptor>,
        mut invalidators: Vec<TiaInvalidator>,
    ) -> TiaImpactGraph {
        invalidators.extend(self.invalidators.iter().cloned());
        TiaImpactGraph {
            complete: true,
            environment_fingerprint: self.environment_fingerprint.clone(),
            fingerprint: self.fingerprint.clone().unwrap_or_else(|| {
                // Each discovery returns suites in UTF-16 id order. Keep the v2 field order too.
                hash_bytes(serde_json::to_vec(catalog).expect("suite descriptors serialize"))
            }),
            invalidators: Some(invalidators),
            known_sources: Some(Vec::new()),
            observations: Vec::new(),
            protocol_version: TIA_PROTOCOL_VERSION,
            suites,
        }
    }
}

fn io_error(error: impl std::fmt::Display) -> TiaError {
    TiaError::Io {
        message: error.to_string(),
    }
}

fn path_text(path: &Path) -> Result<&str, TiaError> {
    path.to_str()
        .ok_or_else(|| TiaError::Invalid(format!("non-UTF-8 path: {}", path.display())))
}

fn project_path(root: &str, file: &str) -> Result<String, TiaError> {
    normalize_protocol_path(&relative_path(root, file).unwrap_or_else(|| file.into()))
}

fn sorted(mut files: Vec<String>) -> Vec<String> {
    sort_utf16(&mut files);
    dedup_sorted_utf16(&mut files);
    files
}

/// Discovery must see even ignored sources. Do not descend through directory links.
fn files_under(root: &str, recursive: bool, skip_dirs: &[&str]) -> Result<Vec<String>, TiaError> {
    let mut files = Vec::new();
    let mut pending = vec![PathBuf::from(root)];
    while let Some(directory) = pending.pop() {
        let entries = match fs::read_dir(&directory) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            result => result.map_err(io_error)?,
        };
        for entry in entries {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name();
            let name = path_text(Path::new(&name))?;
            if name.starts_with('.') {
                continue;
            }
            let kind = entry.file_type().map_err(io_error)?;
            if kind.is_dir() && recursive && !skip_dirs.contains(&name) {
                pending.push(entry.path());
            } else if kind.is_file() || kind.is_symlink() && entry.path().is_file() {
                files.push(project_path(root, path_text(&entry.path())?)?);
            }
        }
    }
    Ok(sorted(files))
}

const STATE_LIMIT: u64 = 256 << 20;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct State {
    graph: TiaImpactGraph,
    baseline: Baseline,
    inputs: BTreeMap<String, String>,
    // A restricted run cannot advance the automatic baseline for a wider lane.
    scope: Vec<String>,
}

fn valid_baseline(baseline: &Baseline) -> bool {
    let sha = &baseline.sha;
    match baseline.source {
        Some(BaselineSource::Git) => {
            matches!(sha.len(), 40 | 64) && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
        }
        Some(BaselineSource::Filesystem) => sha.is_empty(),
        None => false,
    }
}

// Git can omit ignored inputs read by any of the external runners.
fn changed_inputs(
    previous: &BTreeMap<String, String>,
    current: &BTreeMap<String, String>,
    changes: &mut Vec<String>,
) {
    changes.extend(
        previous
            .iter()
            .filter(|(file, digest)| current.get(*file) != Some(*digest))
            .map(|(file, _)| file.clone()),
    );
    changes.extend(
        current
            .keys()
            .filter(|file| !previous.contains_key(*file))
            .cloned(),
    );
}

impl State {
    fn compatible(&self, scope: &[String]) -> bool {
        valid_baseline(&self.baseline)
            && self.scope == scope
            && self
                .baseline
                .working_tree
                .keys()
                .chain(self.inputs.keys())
                .all(|file| normalize_protocol_path(file).as_ref() == Ok(file))
    }
}

// Git and the filesystem walker can omit ignored files that the runner still reads.
fn input_digests(
    root: &str,
    graph: &TiaImpactGraph,
    baseline: &Baseline,
) -> BTreeMap<String, String> {
    let mut inputs = BTreeMap::new();
    let files = graph
        .known_sources
        .iter()
        .flatten()
        .chain(graph.observations.iter().map(|edge| &edge.source))
        .chain(graph.suites.iter().map(|suite| &suite.file));
    for file in files {
        if !inputs.contains_key(file) {
            let digest = baseline
                .working_tree
                .get(file)
                .cloned()
                .unwrap_or_else(|| hash_file(Path::new(root).join(file)));
            inputs.insert(file.clone(), digest);
        }
    }
    inputs
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    load_state(path, "impact state").ok().flatten()
}

fn load_state<T: serde::de::DeserializeOwned>(
    path: &Path,
    label: &str,
) -> Result<Option<T>, TiaError> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
    };
    if file.metadata().map_err(io_error)?.len() > STATE_LIMIT {
        return Err(io_error(format!("{label} is too large")));
    }
    serde_json::from_reader(BufReader::new(file.take(STATE_LIMIT + 1)))
        .map(Some)
        .map_err(io_error)
}

fn save(path: &Path, value: &impl Serialize) -> Result<(), TiaError> {
    save_state(path, value, "impact state")
}

fn save_state(path: &Path, value: &impl Serialize, label: &str) -> Result<(), TiaError> {
    let directory = path
        .parent()
        .ok_or_else(|| io_error("missing graph directory"))?;
    fs::create_dir_all(directory).map_err(io_error)?;
    let mut file = tempfile::Builder::new()
        .suffix(".tmp")
        .tempfile_in(directory)
        .map_err(io_error)?;
    {
        let mut writer = BufWriter::new(file.as_file_mut());
        serde_json::to_writer_pretty(&mut writer, value).map_err(io_error)?;
        writer.write_all(b"\n").map_err(io_error)?;
        writer.flush().map_err(io_error)?;
    }
    if file.as_file().metadata().map_err(io_error)?.len() > STATE_LIMIT {
        return Err(io_error(format!("{label} is too large")));
    }
    file.as_file().sync_all().map_err(io_error)?;
    file.persist(path).map_err(io_error)?;
    Ok(())
}

struct Session<'a, Phase = Open> {
    context: RunContext<'a>,
    phase: Phase,
}

struct RunContext<'a> {
    options: &'a RunOptions,
    name: &'static str,
    root: String,
    path: PathBuf,
    target: Option<VerificationTarget>,
    ignored: Vec<String>,
    outputs: GlobMatcher,
}

struct Open {
    before: Option<Baseline>,
}

/// The plan, input digests and graph belong to the same discovery.
struct Planned {
    before: Option<Baseline>,
    graph: TiaImpactGraph,
    plan: TiaImpactPlan,
    inputs: BTreeMap<String, String>,
}

impl<'a> Session<'a, Open> {
    fn open(
        name: &'static str,
        options: &'a RunOptions,
        outputs: &[String],
    ) -> Result<Self, TiaError> {
        let root = options.root()?;
        let env = [TIA_VERIFICATION_DIRECTORY_ENV, TIA_VERIFICATION_PHASE_ENV]
            .into_iter()
            .filter_map(|key| options.variable(key).map(|value| (key.to_owned(), value)))
            .collect();
        let target = verification_target(&env)?;
        let automatic = options.changes.is_none();
        if automatic && options.graph.is_some() {
            return Err(TiaError::Invalid(
                "an explicit graph requires explicit changes".into(),
            ));
        }
        let file = if automatic {
            "state.json"
        } else {
            "graph.json"
        };
        let path = match &options.graph_path {
            Some(path) => PathBuf::from(resolve_path(&root, path_text(path)?)),
            None => Path::new(&root).join(".tia").join(name).join(file),
        };
        let mut ignored = vec![
            ".git".into(),
            ".tia".into(),
            "node_modules".into(),
            "build".into(),
        ];
        for location in [
            Some(path.as_path()),
            target.as_ref().map(|t| t.directory.as_path()),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(file) = project_file(&root, path_text(location)?) {
                ignored.push(file);
            }
        }
        let context = RunContext {
            options,
            name,
            root,
            path,
            target,
            ignored,
            outputs: GlobMatcher::new(outputs),
        };
        let before = if automatic { context.capture() } else { None };
        Ok(Self {
            context,
            phase: Open { before },
        })
    }

    fn plan(
        self,
        graph: TiaImpactGraph,
        allowed: Option<Vec<String>>,
    ) -> Result<Session<'a, Planned>, TiaError> {
        let context = self.context;
        let mut before = self.phase.before;
        let options = context.options;
        let mut inputs = BTreeMap::new();
        let (prior, changes) = if let Some(changes) = &options.changes {
            let prior = options.graph.clone().or_else(|| read_json(&context.path));
            (prior, changes.clone())
        } else {
            let scope = allowed
                .as_ref()
                .cloned()
                .unwrap_or_else(|| graph.suites.iter().map(|s| s.id.clone()).collect());
            if let Some(baseline) = &before {
                inputs = input_digests(&context.root, &graph, baseline);
                if inputs.values().any(|digest| digest == UNAVAILABLE_HASH) {
                    before = None;
                }
            }
            context
                .previous(&scope, &inputs)
                .map(|(graph, changes)| (Some(graph), changes))
                .unwrap_or_default()
        };
        let fresh = options.variable("TIA_FRESH").is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        });
        let prior = prior
            .map(serde_json::to_value)
            .transpose()
            .map_err(io_error)?;
        let plan = create_impact_plan(ImpactPlanInput {
            catalog: &graph.suites,
            changes: &changes,
            current_environment_fingerprint: &graph.environment_fingerprint,
            current_fingerprint: &graph.fingerprint,
            graph: prior.as_ref(),
            policy: &ExecutionPolicy {
                allowed_suites: allowed,
                force_full: options.force_full
                    || fresh
                    || !graph.complete
                    || options.changes.is_none() && before.is_none(),
                ignore_changes: options.ignore_changes.clone(),
                on_unknown_change: options.on_unknown_change,
                ..ExecutionPolicy::default()
            },
        })?;
        Ok(Session {
            context,
            phase: Planned {
                before,
                graph,
                plan,
                inputs,
            },
        })
    }
}

impl RunContext<'_> {
    fn capture(&self) -> Option<Baseline> {
        let mut baseline = LiveBaselines.capture(&self.root, &self.ignored)?;
        baseline
            .working_tree
            .retain(|file, _| !self.outputs.is_match(file));
        Some(baseline)
    }

    fn previous(
        &self,
        scope: &[String],
        inputs: &BTreeMap<String, String>,
    ) -> Option<(TiaImpactGraph, Vec<String>)> {
        let state = read_json::<State>(&self.path).filter(|state| state.compatible(scope))?;
        let mut changes =
            LiveBaselines.changed_since(&self.root, &state.baseline, &self.ignored)?;
        changes.retain(|file| !self.outputs.is_match(file));
        changed_inputs(&state.inputs, inputs, &mut changes);
        Some((state.graph, changes))
    }
}

impl Session<'_, Planned> {
    fn command(&self, default: &OsStr) -> Command {
        let mut command = Command::new(self.context.options.command.as_deref().unwrap_or(default));
        command
            .current_dir(&self.context.root)
            .envs(&self.context.options.environment);
        command
    }

    fn finish(
        self,
        status: i32,
        outcomes: BTreeMap<String, TiaSuiteOutcome>,
        promote: bool,
    ) -> Result<TiaImpactPlan, TiaError> {
        let context = self.context;
        let Planned {
            before,
            mut graph,
            plan,
            inputs,
        } = self.phase;
        if context.target.is_none() && (status != 0 || !promote) {
            return Ok(plan);
        }
        let unchanged = context.options.changes.is_some()
            || before.as_ref().is_some_and(|before| {
                context.capture().as_ref() == Some(before)
                    && inputs == input_digests(&context.root, &graph, before)
            });
        if let Some(target) = &context.target {
            graph.complete &= unchanged;
            let path = path_text(&context.path)?;
            let runner = format!(
                "{}:{}",
                context.name,
                relative_path(&context.root, path).unwrap_or_else(|| path.into())
            );
            write_protocol_verification_snapshot(ProtocolSnapshotInput {
                executed: &plan.selected,
                graph: &graph,
                outcomes: &outcomes,
                plan: &plan,
                runner: &runner,
                success: status == 0,
                target: Some(target),
            })?;
        } else if unchanged {
            if let Some(baseline) = before {
                let scope = sorted(plan.selected.iter().chain(&plan.cached).cloned().collect());
                save(
                    &context.path,
                    &State {
                        graph,
                        baseline,
                        inputs,
                        scope,
                    },
                )?;
            } else {
                save(&context.path, &graph)?;
            }
        }
        Ok(plan)
    }

    fn execute(self, argument: &str, max_concurrency: usize) -> Result<SuitesResult, TiaError> {
        let selected: HashSet<_> = self.phase.plan.selected.iter().collect();
        let suites: Vec<_> = self
            .phase
            .graph
            .suites
            .iter()
            .filter(|s| selected.contains(&s.id))
            .cloned()
            .collect();
        let executions = execute_suites(&suites, max_concurrency, |suite| {
            let mut command = self.command(OsStr::new(self.context.name));
            match &self.context.options.command_arguments {
                Some(args) => command.args(args),
                None => command.arg(argument),
            };
            let status = command
                .arg(Path::new(&self.context.root).join(&suite.file))
                .status()
                .map_err(io_error)?;
            Ok(status.code().unwrap_or(1))
        })?;
        let status = aggregate_status(&executions);
        let outcomes = executions
            .iter()
            .map(|item| {
                let outcome = if item.status == 0 {
                    TiaSuiteOutcome::Passed
                } else {
                    TiaSuiteOutcome::Failed
                };
                (item.suite_id.clone(), outcome)
            })
            .collect();
        let plan = self.finish(status, outcomes, true)?;
        Ok(SuitesResult {
            executions,
            plan,
            status,
            success: status == 0,
        })
    }
}

#[derive(Debug)]
pub struct SuitesResult {
    pub executions: Vec<SuiteExecution>,
    pub plan: TiaImpactPlan,
    pub status: i32,
    pub success: bool,
}
