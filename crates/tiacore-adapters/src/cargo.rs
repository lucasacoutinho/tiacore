//! Package-level test impact analysis for Cargo workspaces.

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
    baseline::{
        fingerprint::{hash_bytes, hash_file},
        LiveBaselines,
    },
    host_path::strip_verbatim,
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
    TiaError,
};

use arguments::Arguments;
use discovery::{discover, Catalog};
use state::{state_path, State};

const ADAPTER_ID: &str = "cargo-test";
const PACKAGE_ID_PREFIX: &str = "cargo-package:";
const FRESH_ENV: &str = "TIA_FRESH";
const CONTROL: &[&str] = &[
    FRESH_ENV,
    TIA_VERIFICATION_DIRECTORY_ENV,
    TIA_VERIFICATION_PHASE_ENV,
];
const PHASE_ENV: &[&str] = &["TIA_VERIFICATION_SNAPSHOT_PATH", "TIA_CACHE_DIR"];
const VOLATILE: &[&str] = &["PWD", "OLDPWD", "SHLVL", "_", "CARGO_TERM_COLOR"];

#[derive(Clone, Debug)]
pub struct CargoOptions {
    pub root: PathBuf,
    pub cache_directory: PathBuf,
    pub cargo_binary: OsString,
    pub project: Option<String>,
    pub packages: Vec<String>,
    pub test_arguments: Vec<String>,
    pub environment: BTreeMap<OsString, OsString>,
    pub environment_allowlist: Vec<String>,
    pub environment_fingerprint_suffix: String,
    pub force_full: bool,
    pub ignore_changes: Vec<String>,
    pub on_unknown_change: UnknownChange,
    pub json_plan: bool,
}

impl Default for CargoOptions {
    fn default() -> Self {
        Self {
            root: ".".into(),
            cache_directory: ".tia/cargo".into(),
            cargo_binary: "cargo".into(),
            project: None,
            packages: Vec::new(),
            test_arguments: Vec::new(),
            environment: BTreeMap::new(),
            environment_allowlist: Vec::new(),
            environment_fingerprint_suffix: String::new(),
            force_full: false,
            ignore_changes: Vec::new(),
            on_unknown_change: UnknownChange::Full,
            json_plan: false,
        }
    }
}

pub type Options = CargoOptions;
/// The exit code of cargo test, zero on a skipped run, or an adapter error.
pub type CargoResult = Result<i32, TiaError>;

struct Project<'a> {
    options: &'a CargoOptions,
    root: PathBuf,
    root_text: String,
    environment: BTreeMap<OsString, OsString>,
}

impl Project<'_> {
    fn command(&self, executable: &OsStr) -> Command {
        let mut command = Command::new(executable);
        command
            .current_dir(&self.root)
            .env_clear()
            .envs(&self.environment);
        command
    }

    fn cargo(&self) -> Command {
        self.command(&self.options.cargo_binary)
    }

    fn output(
        &self,
        command: &mut Command,
        name: &str,
        stderr: &mut dyn Write,
    ) -> Result<Vec<u8>, TiaError> {
        let output = command
            .output()
            .map_err(|error| io_error(format!("execute {name}: {error}")))?;
        stderr.write_all(&output.stderr).map_err(io_error)?;
        stderr.flush().map_err(io_error)?;
        if !output.status.success() {
            return Err(io_error(format!("{name} exited with {}", output.status)));
        }
        Ok(output.stdout)
    }

    fn verification(&self) -> Result<Option<VerificationTarget>, TiaError> {
        let environment = [TIA_VERIFICATION_DIRECTORY_ENV, TIA_VERIFICATION_PHASE_ENV]
            .into_iter()
            .filter_map(|name| {
                let value = self.environment.get(OsStr::new(name))?;
                Some((name.into(), value.to_string_lossy().into_owned()))
            })
            .collect();
        verification_target(&environment)
    }

    fn fingerprint(&self, verifying: bool, stderr: &mut dyn Write) -> Result<String, TiaError> {
        let rustc = self
            .environment
            .get(OsStr::new("RUSTC"))
            .map_or(OsStr::new("rustc"), OsString::as_os_str);
        let compiler = self.output(self.command(rustc).arg("-Vv"), "rustc -Vv", stderr)?;
        let cargo = self.output(self.cargo().arg("-V"), "cargo -V", stderr)?;
        let options = self.options;
        let mut allowlist = options.environment_allowlist.clone();
        allowlist.retain(|key| !key.is_empty());
        sort_utf16(&mut allowlist);
        dedup_sorted_utf16(&mut allowlist);
        let allowlist = (!options.environment_allowlist.is_empty()).then_some(allowlist);
        let selected: Vec<_> = self
            .environment
            .iter()
            .filter(|(key, _)| {
                let matches =
                    |names: &[&str]| names.iter().any(|name| key.as_os_str() == OsStr::new(name));
                !(matches(CONTROL) || verifying && matches(PHASE_ENV))
                    && allowlist.as_ref().map_or_else(
                        || !matches(VOLATILE),
                        |names| names.iter().any(|name| key.as_os_str() == OsStr::new(name)),
                    )
            })
            .map(|(key, value)| (key.as_encoded_bytes(), value.as_encoded_bytes()))
            .collect();
        Ok(hash_bytes(
            serde_json::to_vec(&(
                compiler,
                cargo,
                allowlist,
                selected,
                &options.test_arguments,
                &options.environment_fingerprint_suffix,
                options.cargo_binary.as_encoded_bytes(),
            ))
            .map_err(io_error)?,
        ))
    }

    fn test(
        &self,
        workspace: bool,
        packages: &[String],
        targets: &results::Targets,
        stdout: &mut dyn Write,
        stderr: &mut dyn Write,
    ) -> Result<(i32, results::Outcomes), TiaError> {
        let mut command = self.cargo();
        command.arg("test");
        if workspace {
            command.arg("--workspace");
        } else {
            for package in packages {
                command.arg("-p").arg(package);
            }
        }
        command.args(&self.options.test_arguments);
        results::execute(command, stdout, stderr, targets)
            .map_err(|error| io_error(format!("execute cargo test: {error}")))
    }
}

fn io_error(error: impl std::fmt::Display) -> TiaError {
    TiaError::Io {
        message: error.to_string(),
    }
}

fn path_text(path: &Path) -> Result<&str, TiaError> {
    path.to_str().ok_or_else(|| {
        TiaError::Invalid(format!(
            "Cargo project path must be UTF-8: {}",
            path.display()
        ))
    })
}

fn canonical_path(path: &Path) -> Result<PathBuf, TiaError> {
    let real = fs::canonicalize(path)
        .map_err(|error| io_error(format!("resolve {}: {error}", path.display())))?;
    host_path(&real)
}

fn host_path(path: &Path) -> Result<PathBuf, TiaError> {
    Ok(strip_verbatim(path_text(path)?).into())
}

fn relative_path(root: &Path, path: &Path) -> Result<String, TiaError> {
    normalize_protocol_path(path_text(path.strip_prefix(root).map_err(io_error)?)?)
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
        write!(stdout, "tiacore-cargo: {mode}: {}", plan.reason).map_err(io_error)?;
        if !packages.is_empty() {
            write!(stdout, " ({} Cargo packages)", packages.len()).map_err(io_error)?;
        }
    }
    writeln!(stdout).map_err(io_error)?;
    stdout.flush().map_err(io_error)
}

fn plan(
    project: &Project<'_>,
    current: &Catalog,
    previous: Option<State>,
    force_full: bool,
    lock_before_metadata: &str,
) -> Result<TiaImpactPlan, TiaError> {
    let options = project.options;
    let mut changes = Vec::new();
    let prior = previous.and_then(|mut state| {
        changes =
            LiveBaselines.changed_since(&project.root_text, &state.baseline, &current.ignored)?;
        // Cargo can read Git-ignored sources and assets. Metadata itself can
        // recreate a deleted or edited lockfile before baseline capture.
        if state
            .inputs
            .get("Cargo.lock")
            .is_none_or(|digest| digest != lock_before_metadata)
        {
            changes.push("Cargo.lock".into());
        }
        changes.extend(
            state
                .inputs
                .iter()
                .filter(|(path, digest)| current.inputs.get(*path) != Some(*digest))
                .map(|(path, _)| path.clone()),
        );
        changes.extend(
            current
                .inputs
                .keys()
                .filter(|path| !state.inputs.contains_key(*path))
                .cloned(),
        );
        // Old observations cover deletions. Newly created files already have
        // precise owners in this discovery, so add their observations too.
        state.graph.observations.extend(
            current
                .graph
                .observations
                .iter()
                .filter(|edge| !state.inputs.contains_key(&edge.source))
                .cloned(),
        );
        Some(state.graph)
    });
    let graph = prior
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(io_error)?;
    let allowed_suites = if options.packages.is_empty() {
        None
    } else {
        Some(
            options
                .packages
                .iter()
                .map(|name| {
                    current
                        .targets
                        .package_id(name)
                        .map(str::to_owned)
                        .ok_or_else(|| {
                            TiaError::Invalid(format!(
                                "unknown or ambiguous Cargo workspace package: {name}"
                            ))
                        })
                })
                .collect::<Result<Vec<_>, _>>()?,
        )
    };
    let fresh = project
        .environment
        .get(OsStr::new(FRESH_ENV))
        .is_some_and(|value| {
            matches!(
                value.to_string_lossy().trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        });
    create_impact_plan(ImpactPlanInput {
        catalog: &current.graph.suites,
        changes: &changes,
        current_environment_fingerprint: &current.graph.environment_fingerprint,
        current_fingerprint: &current.graph.fingerprint,
        graph: graph.as_ref(),
        policy: &ExecutionPolicy {
            allowed_suites,
            force_full: options.force_full || fresh || force_full || !current.graph.complete,
            ignore_changes: options.ignore_changes.clone(),
            on_unknown_change: options.on_unknown_change,
            ..ExecutionPolicy::default()
        },
    })
}

/// Run in the process environment, with options.environment applied last.
pub fn run_cargo(
    options: impl std::borrow::Borrow<CargoOptions>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> CargoResult {
    run(
        options.borrow(),
        &std::env::vars_os().collect(),
        stdout,
        stderr,
    )
}

/// Run with a caller-supplied environment, including isolated verification phases.
pub fn run(
    options: &CargoOptions,
    environment: &BTreeMap<OsString, OsString>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> CargoResult {
    let root = canonical_path(&options.root)?;
    let project = Project {
        options,
        root_text: path_text(&root)?.into(),
        root,
        environment: environment
            .iter()
            .chain(&options.environment)
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    };
    let target = project.verification()?;
    let cache = state_path(&project.root, &options.cache_directory)?;
    let arguments = Arguments::parse(&options.test_arguments);
    let fingerprint = project.fingerprint(target.is_some(), stderr)?;
    let lockfile = project.root.join("Cargo.lock");
    let lock = hash_file(&lockfile);
    let discover = |stderr: &mut dyn Write| {
        discover(
            &project,
            &arguments,
            &cache,
            target.as_ref(),
            &fingerprint,
            stderr,
        )
    };
    let current = match discover(stderr) {
        Ok(current) => current,
        Err(error @ TiaError::Invalid(_)) => return Err(error),
        Err(error) => {
            writeln!(
                stderr,
                "tiacore-cargo: discovery failed, running cargo test without state: {error}"
            )
            .map_err(io_error)?;
            let mut plan = create_impact_plan(ImpactPlanInput {
                catalog: &[],
                changes: &[],
                current_environment_fingerprint: &fingerprint,
                current_fingerprint: "",
                graph: None,
                policy: &ExecutionPolicy::default(),
            })?;
            plan.reason = "Cargo workspace discovery failed".into();
            write_plan(&plan, &options.packages, options.json_plan, stdout)?;
            return project
                .test(
                    options.packages.is_empty(),
                    &options.packages,
                    &results::Targets::default(),
                    stdout,
                    stderr,
                )
                .map(|(status, _)| status);
        }
    };
    // On a cold workspace, metadata can generate Cargo.lock for the first time.
    let before = LiveBaselines.capture(&project.root_text, &current.ignored);
    let previous = match State::read(&cache) {
        Ok(state) => state,
        Err(error) => {
            writeln!(
                stderr,
                "tiacore-cargo: ignoring incompatible state: {error}"
            )
            .map_err(io_error)?;
            None
        }
    };
    let plan = plan(
        &project,
        &current,
        previous,
        arguments.partial || before.is_none(),
        &lock,
    )?;
    let packages: Vec<_> = plan
        .selected
        .iter()
        .map(|id| {
            id.strip_prefix(PACKAGE_ID_PREFIX)
                .expect("Cargo suite has a package ID")
                .to_owned()
        })
        .collect();
    write_plan(&plan, &packages, options.json_plan, stdout)?;
    let workspace = plan.mode == TiaImpactPlanMode::Full && options.packages.is_empty();
    let (status, outcomes) = if packages.is_empty() {
        (0, results::Outcomes::default())
    } else {
        project.test(workspace, &packages, &current.targets, stdout, stderr)?
    };

    let mut graph = current.graph;
    let full_scope = options.packages.is_empty() && !arguments.partial;
    if !packages.is_empty() && (target.is_some() || status == 0 && full_scope && graph.complete) {
        // Check even a Git-ignored lockfile before metadata can rewrite it.
        let unchanged = before.as_ref().is_some_and(|before| {
            current.inputs["Cargo.lock"] == hash_file(&lockfile)
                && LiveBaselines
                    .capture(&project.root_text, &current.ignored)
                    .as_ref()
                    == Some(before)
        });
        let stable = if unchanged {
            match discover(stderr) {
                Ok(after) => after.inputs == current.inputs && after.graph == graph,
                Err(error) => {
                    writeln!(stderr, "tiacore-cargo: cannot refresh Cargo graph: {error}")
                        .map_err(io_error)?;
                    false
                }
            }
        } else {
            false
        };
        graph.complete &= stable;
        if status == 0 && !stable {
            writeln!(stderr, "tiacore-cargo: project files changed during cargo test or could not be captured, results were not promoted").map_err(io_error)?;
        }
        if status == 0 && graph.complete && full_scope && target.is_none() {
            // A test can replace an ignored cache directory with a symlink.
            let cache = state_path(&project.root, &options.cache_directory)?;
            State::save(
                &cache,
                graph,
                before.expect("stable baseline"),
                current.inputs,
            )
            .map_err(|error| io_error(format!("promote Cargo impact state: {error}")))?;
            return Ok(status);
        }
    }

    if let Some(target) = &target {
        graph.complete &= !arguments.partial;
        let state_id = relative_path(&project.root, &cache)
            .unwrap_or_else(|_| cache.to_string_lossy().replace('\\', "/"));
        let suite_outcomes = plan
            .selected
            .iter()
            .map(|id| (id.clone(), outcomes.get(id, status == 0, arguments.partial)))
            .collect();
        if let Err(error) = write_protocol_verification_snapshot(ProtocolSnapshotInput {
            executed: &plan.selected,
            graph: &graph,
            outcomes: &suite_outcomes,
            plan: &plan,
            runner: &format!("{ADAPTER_ID}:{state_id}"),
            success: status == 0,
            target: Some(target),
        }) {
            if status == 0 {
                return Err(io_error(format!("write verification snapshot: {error}")));
            }
            writeln!(
                stderr,
                "tiacore-cargo: verification snapshot was not written: {error}"
            )
            .map_err(io_error)?;
        }
    }
    Ok(status)
}
