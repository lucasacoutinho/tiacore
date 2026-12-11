use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use tiacore_core::canonical::{cmp_utf16, sort_utf16};
use tiacore_engine::{
    baseline::fingerprint::{hash_bytes, hash_file, UNAVAILABLE_HASH},
    verification_snapshot::VerificationTarget,
};
use tiacore_wire::{
    protocol::{
        EdgeConfidence, EdgeKind, TiaDependencyObservation, TiaImpactGraph, TiaInvalidator,
        TiaSuiteDescriptor, TIA_PROTOCOL_VERSION,
    },
    TiaError,
};

use super::{
    arguments::Arguments, canonical_path, host_path, io_error, relative_path, results::Targets,
    Project, ADAPTER_ID, PACKAGE_ID_PREFIX,
};

const STRUCTURAL: &[(&str, &str)] = &[
    (".cargo/config", "Cargo configuration changed"),
    (".cargo/config.toml", "Cargo configuration changed"),
    ("Cargo.lock", "Cargo dependency resolution changed"),
    ("Cargo.toml", "Cargo workspace structure changed"),
    ("rust-toolchain", "Rust toolchain changed"),
    ("rust-toolchain.toml", "Rust toolchain changed"),
];

const EXCLUDED: &[&str] = &["target", ".git", ".tia", "node_modules"];

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    workspace_members: Vec<String>,
    workspace_root: PathBuf,
    target_directory: PathBuf,
    resolve: Resolution,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    version: String,
    manifest_path: PathBuf,
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    kind: Vec<String>,
    name: String,
    src_path: PathBuf,
    #[serde(default)]
    doctest: bool,
}

impl Target {
    fn testable(&self) -> bool {
        self.doctest
            || self.kind.iter().any(|kind| {
                matches!(
                    kind.as_str(),
                    "lib"
                        | "bin"
                        | "test"
                        | "example"
                        | "doctest"
                        | "proc-macro"
                        | "rlib"
                        | "cdylib"
                        | "dylib"
                        | "staticlib"
                )
            })
    }
}

#[derive(Deserialize)]
struct Resolution {
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: String,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    deps: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    pkg: String,
}

struct Member<'a> {
    package: &'a Package,
    directory: PathBuf,
    suite_id: String,
    files: Vec<String>,
}

pub(super) struct Catalog {
    pub graph: TiaImpactGraph,
    pub inputs: BTreeMap<String, String>,
    pub ignored: Vec<String>,
    pub targets: Targets,
}

fn exclusions(
    project: &Project<'_>,
    cache: &Path,
    verification: Option<&VerificationTarget>,
    target_directory: &Path,
    arguments: &Arguments<'_>,
) -> Vec<String> {
    let mut ignored: Vec<_> = EXCLUDED.iter().map(|dir| (*dir).into()).collect();
    for path in [
        cache.parent(),
        Some(cache),
        verification.map(|target| target.directory.as_path()),
        Some(target_directory),
        arguments.target_dir,
    ]
    .into_iter()
    .flatten()
    {
        let path = project.root.join(path);
        if let Ok(name) = relative_path(&project.root, &path) {
            ignored.push(name);
        }
        if let Ok(real) = canonical_path(&path)
            && let Ok(name) = relative_path(&project.root, &real)
        {
            ignored.push(name);
        }
    }
    ignored
}

fn collect_files(
    root: &Path,
    directory: &Path,
    members: &HashSet<PathBuf>,
    ignored: &mut Vec<String>,
    complete: &mut bool,
) -> Result<Vec<String>, TiaError> {
    let mut pending = vec![directory.to_owned()];
    let mut files = Vec::new();
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let path = entry.path();
            let source = relative_path(root, &path)?;
            if ignored.contains(&source) || members.contains(&path) {
                continue;
            }
            let kind = entry.file_type().map_err(io_error)?;
            if kind.is_dir() {
                if EXCLUDED.iter().any(|name| entry.file_name() == *name) {
                    ignored.push(source);
                } else {
                    pending.push(path);
                }
            } else if kind.is_file() {
                files.push(source);
            } else if kind.is_symlink() {
                // Never descend through a directory link or hash an external file.
                match canonical_path(&path) {
                    Ok(real) if real.starts_with(root) && real.is_file() => {
                        files.push(source);
                        files.push(relative_path(root, &real)?);
                    }
                    Ok(real) if members.contains(&real) => {}
                    _ => *complete = false,
                }
            }
        }
    }
    Ok(files)
}

fn members<'a>(metadata: &'a Metadata, root: &Path) -> Result<Vec<Member<'a>>, TiaError> {
    if canonical_path(&metadata.workspace_root)? != root {
        return Err(TiaError::Invalid(
            "Cargo workspace root must match project root".into(),
        ));
    }
    let workspace: HashSet<_> = metadata.workspace_members.iter().collect();
    let packages: Vec<_> = metadata
        .packages
        .iter()
        .filter(|package| workspace.contains(&package.id))
        .collect();
    if packages.is_empty() || packages.len() != workspace.len() {
        return Err(io_error("cargo metadata returned an incomplete workspace"));
    }
    let mut counts = HashMap::new();
    for package in &packages {
        *counts.entry(&package.name).or_insert(0) += 1;
    }
    let mut members = Vec::new();
    for package in packages {
        let manifest = canonical_path(&package.manifest_path)?;
        let directory = manifest
            .parent()
            .ok_or_else(|| io_error("missing manifest directory"))?;
        if !directory.starts_with(root)
            || manifest.file_name().is_none_or(|name| name != "Cargo.toml")
        {
            return Err(TiaError::Invalid(format!(
                "Cargo workspace member has an invalid or external manifest: {}",
                manifest.display()
            )));
        }
        let mut suite_id = format!("{PACKAGE_ID_PREFIX}{}", package.name);
        if counts[&package.name] > 1 {
            suite_id.push('@');
            suite_id.push_str(&package.version);
        }
        members.push(Member {
            package,
            directory: directory.into(),
            suite_id,
            files: Vec::new(),
        });
    }
    members.sort_by(|a, b| cmp_utf16(&a.suite_id, &b.suite_id));
    Ok(members)
}

// Cargo reports resolved package IDs, including renamed normal, build, and
// dev dependencies. Follow nonmember nodes too, since they can lead back into
// the workspace. Cycles through dev-dependencies are legal.
fn transitive_files<'a>(
    start: &'a str,
    nodes: &HashMap<&str, &'a Node>,
    files: &HashMap<&str, &'a [String]>,
) -> Result<Vec<&'a str>, TiaError> {
    let mut pending = vec![start];
    let mut seen = HashSet::new();
    let mut sources = Vec::new();
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        if let Some(local) = files.get(id) {
            sources.extend(local.iter().map(String::as_str));
        }
        let node = nodes
            .get(id)
            .ok_or_else(|| io_error(format!("missing Cargo resolve node {id}")))?;
        pending.extend(node.dependencies.iter().map(String::as_str));
        pending.extend(node.deps.iter().map(|dep| dep.pkg.as_str()));
    }
    sort_utf16(&mut sources);
    sources.dedup();
    Ok(sources)
}

pub(super) fn discover(
    project: &Project<'_>,
    arguments: &Arguments<'_>,
    cache: &Path,
    verification: Option<&VerificationTarget>,
    environment_fingerprint: &str,
    stderr: &mut dyn Write,
) -> Result<Catalog, TiaError> {
    let data = project.output(
        project
            .cargo()
            .args(["metadata", "--format-version", "1"])
            .args(&arguments.metadata),
        "cargo metadata",
        stderr,
    )?;
    let metadata: Metadata = serde_json::from_slice(&data)
        .map_err(|error| io_error(format!("decode cargo metadata: {error}")))?;
    let root = &project.root;
    let mut members = members(&metadata, root)?;
    let mut ignored = exclusions(
        project,
        cache,
        verification,
        &host_path(&metadata.target_directory)?,
        arguments,
    );
    let mut complete = true;
    let directories: HashSet<_> = members
        .iter()
        .map(|member| member.directory.clone())
        .collect();
    let mut inputs = BTreeMap::new();
    let mut targets = Targets::default();
    for member in &mut members {
        member.files = collect_files(
            root,
            &member.directory,
            &directories,
            &mut ignored,
            &mut complete,
        )?;
        let package = member.package;
        let id = &member.suite_id;
        targets.package(id, &package.name, &package.version);
        for target in &package.targets {
            // An explicit target path can live outside its package directory.
            let path = canonical_path(&target.src_path)?;
            if let Ok(source) = relative_path(root, &path) {
                targets.target(id, &target.name, &source);
                member.files.push(source);
            } else {
                complete = false;
            }
        }
        for source in &member.files {
            inputs
                .entry(source.clone())
                .or_insert_with(|| hash_file(root.join(source)));
        }
    }
    for (file, _) in STRUCTURAL {
        inputs
            .entry((*file).to_owned())
            .or_insert_with(|| hash_file(root.join(file)));
    }
    complete &= inputs.values().all(|digest| digest != UNAVAILABLE_HASH);

    let project_name = project
        .options
        .project
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            members
                .iter()
                .find(|m| m.directory == *root)
                .or_else(|| members.first())
                .map(|m| m.package.name.as_str())
        })
        .unwrap_or("cargo");
    let files = members
        .iter()
        .map(|m| (m.package.id.as_str(), m.files.as_slice()))
        .collect();
    let nodes = metadata
        .resolve
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let mut suites = Vec::new();
    let mut observations = Vec::new();
    for member in &members {
        let package = member.package;
        let id = &member.suite_id;
        let file = relative_path(root, &member.directory.join("Cargo.toml"))?;
        let kind = if package.targets.iter().any(Target::testable) {
            "cargo-tests"
        } else {
            "cargo-compile"
        };
        suites.push(TiaSuiteDescriptor {
            adapter: ADAPTER_ID.into(),
            depends_on: None,
            file,
            id: id.clone(),
            project: project_name.into(),
            resource_locks: None,
            tags: Some(vec![
                format!("{PACKAGE_ID_PREFIX}{}", package.name),
                kind.into(),
            ]),
        });
        for source in transitive_files(&package.id, &nodes, &files)? {
            observations.push(TiaDependencyObservation {
                confidence: EdgeConfidence::Inferred,
                kind: if source.ends_with("Cargo.toml") {
                    EdgeKind::Configuration
                } else {
                    EdgeKind::Import
                },
                source: source.to_owned(),
                suite_id: id.clone(),
            });
        }
    }
    let fingerprint = hash_bytes(
        serde_json::to_vec(&("cargo-v1", &project.root_text, &suites)).map_err(io_error)?,
    );
    Ok(Catalog {
        graph: TiaImpactGraph {
            complete,
            environment_fingerprint: environment_fingerprint.into(),
            fingerprint,
            invalidators: Some(
                STRUCTURAL
                    .iter()
                    .map(|(pattern, reason)| TiaInvalidator {
                        pattern: (*pattern).into(),
                        reason: (*reason).into(),
                    })
                    .collect(),
            ),
            known_sources: None,
            observations,
            protocol_version: TIA_PROTOCOL_VERSION,
            suites,
        },
        inputs,
        ignored,
        targets,
    })
}
