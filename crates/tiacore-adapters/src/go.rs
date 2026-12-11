//! Package-level test impact analysis for Go.

mod arguments;
mod discovery;
mod results;
mod state;

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

use serde::Serialize;
use tiacore_core::canonical::{dedup_sorted_utf16, sort_utf16};
use tiacore_engine::{
    baseline::{fingerprint::hash_bytes, LiveBaselines},
    plan::protocol::{
        create_impact_plan, normalize_protocol_path, ExecutionPolicy, ImpactPlanInput,
        UnknownChange,
    },
    verification_snapshot::{
        verification_target, write_protocol_verification_snapshot, ProtocolSnapshotInput,
        VerificationTarget, TIA_VERIFICATION_DIRECTORY_ENV, TIA_VERIFICATION_PHASE_ENV,
    },
};
use tiacore_wire::{
    ports::BaselineBackend,
    protocol::{TiaImpactPlan, TiaImpactPlanMode},
    verification::TiaSuiteOutcome,
    TiaError,
};

use arguments::{Arguments, GoEnvironment};
use discovery::{discover, Catalog};
use state::{state_path, State};

const ADAPTER_ID: &str = "go-test";
const PACKAGE_ID_PREFIX: &str = "go-package:";
const FRESH_ENV: &str = "TIA_FRESH";
const VERIFICATION_CONTROL: &[&str] = &[
    FRESH_ENV,
    TIA_VERIFICATION_DIRECTORY_ENV,
    TIA_VERIFICATION_PHASE_ENV,
];
const PHASE_ENV: &[&str] = &["TIA_VERIFICATION_SNAPSHOT_PATH", "TIA_CACHE_DIR"];

#[derive(Clone, Debug)]
pub struct Options {
    pub root: PathBuf,
    pub cache_directory: PathBuf,
    pub go_binary: OsString,
    pub project: Option<String>,
    pub package_patterns: Vec<String>,
    pub test_arguments: Vec<String>,
    pub environment: BTreeMap<OsString, OsString>,
    pub environment_allowlist: Vec<String>,
    pub environment_fingerprint_suffix: String,
    pub force_full: bool,
    pub ignore_changes: Vec<String>,
    pub on_unknown_change: UnknownChange,
    pub json_plan: bool,
    pub inherit_stdin: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            root: ".".into(),
            cache_directory: ".tia/go".into(),
            go_binary: "go".into(),
            project: None,
            package_patterns: Vec::new(),
            test_arguments: Vec::new(),
            environment: BTreeMap::new(),
            environment_allowlist: Vec::new(),
            environment_fingerprint_suffix: String::new(),
            force_full: false,
            ignore_changes: Vec::new(),
            on_unknown_change: UnknownChange::Full,
            json_plan: false,
            inherit_stdin: false,
        }
    }
}

struct Project<'a> {
    options: &'a Options,
    root: PathBuf,
    root_text: String,
    patterns: Vec<String>,
    environment: BTreeMap<OsString, OsString>,
}

impl Project<'_> {
    fn command(&self) -> Command {
        let mut command = Command::new(&self.options.go_binary);
        command
            .current_dir(&self.root)
            .env_clear()
            .envs(&self.environment);
        command
    }

    fn test(
        &self,
        arguments: &Arguments<'_>,
        packages: &[String],
        selected: &[String],
        stdout: &mut dyn Write,
        stderr: &mut dyn Write,
    ) -> Result<(i32, results::Outcomes), TiaError> {
        let known = selected.iter().map(|id| package_name(id)).collect();
        let mut command = self.command();
        command.args(arguments.test_command(self.options, packages));
        results::execute(command, stdout, stderr, &known, self.options.inherit_stdin)
            .map_err(|error| io_error(format!("execute go test: {error}")))
    }

    fn go_environment(
        &self,
        verifying: bool,
        stderr: &mut dyn Write,
    ) -> Result<(GoEnvironment, String), TiaError> {
        let output = self
            .command()
            .args([
                "env",
                "-json",
                "GOOS",
                "GOARCH",
                "CGO_ENABLED",
                "GOVERSION",
                "GOFLAGS",
                "GOWORK",
            ])
            .output()
            .map_err(|error| io_error(format!("read Go environment: {error}")))?;
        stderr.write_all(&output.stderr).map_err(io_error)?;
        stderr.flush().map_err(io_error)?;
        if !output.status.success() {
            return Err(io_error(format!(
                "read Go environment: go env exited with {}",
                output.status
            )));
        }
        let go_env = serde_json::from_slice(&output.stdout)
            .map_err(|error| io_error(format!("decode Go environment: {error}")))?;
        let options = self.options;
        let mut allowlist = options.environment_allowlist.clone();
        allowlist.retain(|name| !name.is_empty());
        sort_utf16(&mut allowlist);
        dedup_sorted_utf16(&mut allowlist);
        let allowlist = (!options.environment_allowlist.is_empty()).then_some(allowlist);
        let selected: Vec<_> = self
            .environment
            .iter()
            .filter(|(key, _)| {
                let excluded =
                    |names: &[&str]| names.iter().any(|name| key.as_os_str() == OsStr::new(name));
                !(excluded(VERIFICATION_CONTROL) || verifying && excluded(PHASE_ENV))
                    && allowlist.as_ref().map_or_else(
                        || !excluded(&["PWD", "OLDPWD", "SHLVL", "_"]),
                        |allow| allow.iter().any(|name| key.as_os_str() == OsStr::new(name)),
                    )
            })
            .map(|(key, value)| (key.as_encoded_bytes(), value.as_encoded_bytes()))
            .collect();
        let fingerprint = hash_bytes(
            serde_json::to_vec(&(
                &output.stdout,
                allowlist,
                selected,
                &options.test_arguments,
                &options.environment_fingerprint_suffix,
                options.go_binary.as_encoded_bytes(),
            ))
            .map_err(io_error)?,
        );
        Ok((go_env, fingerprint))
    }
}

fn io_error(error: impl std::fmt::Display) -> TiaError {
    TiaError::Io {
        message: error.to_string(),
    }
}

fn path_text(path: &Path) -> Result<&str, TiaError> {
    path.to_str().ok_or_else(|| {
        TiaError::Invalid(format!("Go project path must be UTF-8: {}", path.display()))
    })
}

fn relative_path(root: &Path, path: &Path) -> Result<String, TiaError> {
    let relative = path.strip_prefix(root).map_err(io_error)?;
    normalize_protocol_path(path_text(relative)?)
}

fn package_name(id: &str) -> &str {
    id.strip_prefix(PACKAGE_ID_PREFIX)
        .expect("Go suites are named for their package")
}

fn plan_packages(plan: &TiaImpactPlan, patterns: &[String]) -> Vec<String> {
    match plan.mode {
        TiaImpactPlanMode::Full => patterns.to_vec(),
        TiaImpactPlanMode::Selective => plan
            .selected
            .iter()
            .map(|id| package_name(id).to_owned())
            .collect(),
        TiaImpactPlanMode::Skip => Vec::new(),
    }
}

fn write_plan(
    plan: &TiaImpactPlan,
    packages: &[String],
    json: bool,
    stdout: &mut dyn Write,
) -> Result<(), TiaError> {
    #[derive(Serialize)]
    struct PlanLine<'a> {
        plan: &'a TiaImpactPlan,
        packages: &'a [String],
    }

    if json {
        serde_json::to_writer(&mut *stdout, &PlanLine { plan, packages }).map_err(io_error)?;
    } else {
        let mode = match plan.mode {
            TiaImpactPlanMode::Full => "full",
            TiaImpactPlanMode::Selective => "selective",
            TiaImpactPlanMode::Skip => "skip",
        };
        write!(stdout, "tiacore-go: {mode}: {}", plan.reason).map_err(io_error)?;
        if !packages.is_empty() {
            write!(stdout, " ({} Go packages)", packages.len()).map_err(io_error)?;
        }
    }
    writeln!(stdout).map_err(io_error)?;
    stdout.flush().map_err(io_error)
}

fn exclusion_prefixes(
    root: &Path,
    cache: &Path,
    target: Option<&VerificationTarget>,
) -> Vec<String> {
    let mut ignored = [
        ".git",
        ".tia",
        ".worktrees",
        "node_modules",
        "dist",
        "build",
        "coverage",
    ]
    .map(str::to_owned)
    .to_vec();
    let cache_directory = cache.parent().expect("state file has a cache directory");
    for path in [
        Some(cache_directory),
        target.map(|target| target.directory.as_path()),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(relative) = relative_path(root, path) {
            ignored.push(relative);
        }
        if let Ok(real) = fs::canonicalize(path)
            && let Ok(relative) = relative_path(root, &real)
        {
            ignored.push(relative);
        }
    }
    if let Ok(relative) = relative_path(root, cache) {
        ignored.push(relative);
    }
    ignored
}

fn changed_inputs(current: &Catalog, previous: &State, changes: &mut Vec<String>) {
    // Go compiles files listed by go list even when Git ignores them.
    // Keep their digests alongside the engine's repository baseline.
    changes.extend(
        previous
            .inputs
            .iter()
            .filter(|(path, digest)| current.inputs.get(*path) != Some(*digest))
            .map(|(path, _)| path.clone()),
    );
    changes.extend(
        current
            .inputs
            .keys()
            .filter(|path| !previous.inputs.contains_key(*path))
            .cloned(),
    );
}

/// Write the plan before forwarding any test output. Return the go test exit
/// code, or zero when the planner skipped the run.
pub fn run(
    options: &Options,
    environment: &BTreeMap<OsString, OsString>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<i32, TiaError> {
    let verification_env = [TIA_VERIFICATION_DIRECTORY_ENV, TIA_VERIFICATION_PHASE_ENV]
        .into_iter()
        .filter_map(|key| {
            let value = environment.get(OsStr::new(key))?;
            Some((key.to_owned(), value.to_string_lossy().into_owned()))
        })
        .collect();
    let target = verification_target(&verification_env)?;
    let fresh = environment.get(OsStr::new(FRESH_ENV)).is_some_and(|value| {
        matches!(
            value.to_string_lossy().trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    });
    let root = fs::canonicalize(&options.root)
        .map_err(|error| io_error(format!("resolve Go project root: {error}")))?;
    let root_text = tiacore_engine::host_path::strip_verbatim(path_text(&root)?);
    let root = PathBuf::from(&root_text);
    let project = Project {
        options,
        root_text,
        root,
        patterns: if options.package_patterns.is_empty() {
            vec!["./...".into()]
        } else {
            options.package_patterns.clone()
        },
        environment: environment
            .iter()
            .chain(&options.environment)
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    };
    let cache = state_path(&project.root, &options.cache_directory)?;
    let ignored = exclusion_prefixes(&project.root, &cache, target.as_ref());
    let (go_env, environment_fingerprint) = project.go_environment(target.is_some(), stderr)?;
    let arguments = Arguments::new(options, &go_env.flags);
    let baselines = LiveBaselines;
    let before = baselines.capture(&project.root_text, &ignored);
    let discover = |stderr: &mut dyn Write| {
        discover(
            &project,
            &arguments,
            &go_env.workspace,
            &environment_fingerprint,
            stderr,
        )
    };
    let current = match discover(stderr) {
        Ok(catalog) => catalog,
        Err(error) => {
            writeln!(
                stderr,
                "tiacore-go: discovery failed; running the full Go suite: {error}"
            )
            .map_err(io_error)?;
            if options.json_plan {
                let mut plan = create_impact_plan(ImpactPlanInput {
                    catalog: &[],
                    changes: &[],
                    current_environment_fingerprint: &environment_fingerprint,
                    current_fingerprint: "",
                    graph: None,
                    policy: &ExecutionPolicy::default(),
                })?;
                plan.reason = "Go package discovery failed".into();
                write_plan(&plan, &project.patterns, true, stdout)?;
            }
            let (status, _) = project.test(&arguments, &project.patterns, &[], stdout, stderr)?;
            return Ok(status);
        }
    };

    let previous = match State::read(&cache) {
        Ok(state) => state,
        Err(error) => {
            writeln!(stderr, "tiacore-go: ignoring incompatible state: {error}")
                .map_err(io_error)?;
            None
        }
    };
    let prior = previous.as_ref().and_then(|state| {
        let mut changes = baselines.changed_since(&project.root_text, &state.baseline, &ignored)?;
        changed_inputs(&current, state, &mut changes);
        Some((state, changes))
    });
    let graph = prior
        .as_ref()
        .map(|(state, _)| serde_json::to_value(&state.graph))
        .transpose()
        .map_err(io_error)?;
    let full_scope = current.graph.complete && !arguments.partial;
    let plan = create_impact_plan(ImpactPlanInput {
        catalog: &current.graph.suites,
        changes: prior
            .as_ref()
            .map_or(&[], |(_, changes)| changes.as_slice()),
        current_environment_fingerprint: &environment_fingerprint,
        current_fingerprint: &current.graph.fingerprint,
        graph: graph.as_ref(),
        policy: &ExecutionPolicy {
            force_full: options.force_full || fresh || !full_scope || before.is_none(),
            ignore_changes: options.ignore_changes.clone(),
            on_unknown_change: options.on_unknown_change,
            ..ExecutionPolicy::default()
        },
    })?;
    let packages = plan_packages(&plan, &project.patterns);
    write_plan(&plan, &packages, options.json_plan, stdout)?;

    let (status, outcomes) = if plan.mode == TiaImpactPlanMode::Skip {
        (0, results::Outcomes::default())
    } else {
        project.test(&arguments, &packages, &plan.selected, stdout, stderr)?
    };

    let mut promoted = current.graph;
    if plan.mode != TiaImpactPlanMode::Skip && (target.is_some() || status == 0 && full_scope) {
        let after = match discover(stderr) {
            Ok(after) => after,
            Err(error) if status != 0 => {
                writeln!(
                    stderr,
                    "tiacore-go: verification snapshot was not written: {error}"
                )
                .map_err(io_error)?;
                return Ok(status);
            }
            Err(error) => return Err(io_error(format!("refresh successful Go graph: {error}"))),
        };
        let unchanged = before.as_ref().is_some_and(|before| {
            baselines.capture(&project.root_text, &ignored).as_ref() == Some(before)
                && after.inputs == current.inputs
                && after.graph == promoted
        });
        promoted = after.graph;
        promoted.complete &= unchanged && full_scope;
        if status == 0 && !unchanged {
            writeln!(stderr, "tiacore-go: project files changed during go test or could not be captured; successful results were not promoted").map_err(io_error)?;
        }
        // Verification compares against the caller's baseline without writing it.
        if status == 0 && promoted.complete && target.is_none() {
            State::save(
                &cache,
                promoted,
                before.expect("an unchanged baseline exists"),
                after.inputs,
            )
            .map_err(|error| io_error(format!("promote Go impact state: {error}")))?;
            return Ok(status);
        }
    }

    if let Some(target) = &target {
        let state_id = relative_path(&project.root, &cache)
            .unwrap_or_else(|_| cache.to_string_lossy().replace('\\', "/"));
        let runner = format!("{ADAPTER_ID}:{state_id}");
        let suite_outcomes = plan
            .selected
            .iter()
            .map(|id| {
                let outcome = if status == 0 && full_scope {
                    TiaSuiteOutcome::Passed
                } else {
                    outcomes.get(package_name(id))
                };
                (id.clone(), outcome)
            })
            .collect();
        if let Err(error) = write_protocol_verification_snapshot(ProtocolSnapshotInput {
            executed: &plan.selected,
            graph: &promoted,
            outcomes: &suite_outcomes,
            plan: &plan,
            runner: &runner,
            success: status == 0,
            target: Some(target),
        }) {
            if status == 0 {
                return Err(io_error(format!("write verification snapshot: {error}")));
            }
            writeln!(
                stderr,
                "tiacore-go: verification snapshot was not written: {error}"
            )
            .map_err(io_error)?;
        }
    }
    Ok(status)
}
