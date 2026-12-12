use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::Write,
    path::Path,
};

use serde::Deserialize;
use tiacore_core::canonical::sort_utf16;
use tiacore_engine::baseline::fingerprint::{hash_bytes, hash_file, UNAVAILABLE_HASH};
use tiacore_wire::{
    protocol::{
        EdgeConfidence, EdgeKind, TiaDependencyObservation, TiaImpactGraph, TiaInvalidator,
        TiaSuiteDescriptor, TIA_PROTOCOL_VERSION,
    },
    TiaError,
};

use super::{
    arguments::Arguments, io_error, relative_path, Project, ADAPTER_ID, PACKAGE_ID_PREFIX,
};

const STRUCTURAL: &[(&str, &str)] = &[
    ("go.mod", "Go module structure changed"),
    ("go.sum", "Go dependency resolution changed"),
    ("go.work", "Go workspace structure changed"),
    ("go.work.sum", "Go workspace dependency resolution changed"),
    ("**/go.mod", "Go module structure changed"),
    ("**/go.sum", "Go dependency resolution changed"),
    ("vendor/**", "vendored Go dependencies changed"),
    ("**/vendor/**", "vendored Go dependencies changed"),
];

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct GoPackage {
    dir: String,
    import_path: String,
    #[serde(rename = "Match")]
    matched: Vec<String>,
    for_test: String,
    dep_only: bool,
    standard: bool,
    go_files: Vec<String>,
    cgo_files: Vec<String>,
    c_files: Vec<String>,
    #[serde(rename = "CXXFiles")]
    cxx_files: Vec<String>,
    m_files: Vec<String>,
    h_files: Vec<String>,
    f_files: Vec<String>,
    s_files: Vec<String>,
    swig_files: Vec<String>,
    #[serde(rename = "SwigCXXFiles")]
    swig_cxx_files: Vec<String>,
    syso_files: Vec<String>,
    embed_files: Vec<String>,
    test_go_files: Vec<String>,
    x_test_go_files: Vec<String>,
    test_embed_files: Vec<String>,
    x_test_embed_files: Vec<String>,
    imports: Vec<String>,
    test_imports: Vec<String>,
    x_test_imports: Vec<String>,
    import_map: HashMap<String, String>,
    module: Option<GoModule>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GoModule {
    path: String,
    #[serde(default)]
    main: bool,
    replace: Option<ModuleReplacement>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ModuleReplacement {
    #[serde(default)]
    version: String,
}

type Inputs = BTreeMap<String, String>;

pub(super) struct Catalog {
    pub graph: TiaImpactGraph,
    pub inputs: Inputs,
}

impl GoPackage {
    fn files(&self) -> impl Iterator<Item = &String> {
        [
            &self.go_files,
            &self.cgo_files,
            &self.c_files,
            &self.cxx_files,
            &self.m_files,
            &self.h_files,
            &self.f_files,
            &self.s_files,
            &self.swig_files,
            &self.swig_cxx_files,
            &self.syso_files,
            &self.embed_files,
            &self.test_go_files,
            &self.x_test_go_files,
            &self.test_embed_files,
            &self.x_test_embed_files,
        ]
        .into_iter()
        .flatten()
    }

    fn imports(&self, with_tests: bool) -> impl Iterator<Item = &str> {
        self.imports
            .iter()
            .chain(
                [&self.test_imports, &self.x_test_imports]
                    .into_iter()
                    .flatten()
                    .filter(move |_| with_tests),
            )
            .map(|path| self.import_map.get(path).unwrap_or(path).as_str())
    }

    fn is_external_local_module(&self) -> bool {
        !self.standard
            && self.module.as_ref().is_some_and(|module| {
                module.main
                    || module
                        .replace
                        .as_ref()
                        .is_some_and(|replace| replace.version.is_empty())
            })
    }
}

fn project_package<'a>(root: &Path, package: &'a GoPackage) -> Option<&'a GoPackage> {
    let real = fs::canonicalize(&package.dir).ok()?;
    real.starts_with(root).then_some(package)
}

fn files_in_project(
    root: &Path,
    package: &GoPackage,
    overlay: &HashSet<String>,
    inputs: &mut Inputs,
    complete: &mut bool,
) -> Result<(Option<String>, Vec<String>), TiaError> {
    let dir = Path::new(&package.dir);
    let mut files = Vec::new();
    let mut representatives = HashMap::new();
    for name in package.files() {
        let path = dir.join(name);
        let real = match fs::canonicalize(&path) {
            Ok(real) => real,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if let Ok(logical) = relative_path(root, &path)
                    && overlay.contains(&logical)
                {
                    files.push(logical.clone());
                    representatives.insert(name, logical);
                } else {
                    *complete = false;
                }
                continue;
            }
            Err(_) => {
                *complete = false;
                continue;
            }
        };
        if !real.starts_with(root) {
            *complete = false;
            continue;
        }
        let physical = relative_path(root, &real)?;
        let logical = if path.starts_with(root) {
            relative_path(root, &path)?
        } else {
            physical.clone()
        };
        for source in [&logical, &physical] {
            if !inputs.contains_key(source) {
                let digest = hash_file(root.join(source));
                *complete &= digest != UNAVAILABLE_HASH;
                inputs.insert(source.clone(), digest);
            }
        }
        files.push(logical.clone());
        files.push(physical);
        representatives.insert(name, logical);
    }
    let mut primary: Vec<_> = package
        .test_go_files
        .iter()
        .chain(&package.x_test_go_files)
        .filter_map(|file| representatives.get(file).cloned())
        .collect();
    if primary.is_empty() {
        primary.extend(representatives.into_values());
    }
    sort_utf16(&mut primary);
    Ok((primary.into_iter().next(), files))
}

fn transitive_files<'a>(
    packages: &HashMap<&str, &'a GoPackage>,
    paths: &'a HashMap<&str, (Option<String>, Vec<String>)>,
    start: &'a GoPackage,
    complete: &mut bool,
) -> HashSet<&'a String> {
    let mut files = HashSet::new();
    let mut visited = HashSet::new();
    let mut pending = vec![start];
    while let Some(package) = pending.pop() {
        let name = package.import_path.as_str();
        if visited.insert(name) {
            if let Some((_, sources)) = paths.get(name) {
                files.extend(sources);
            } else if package.is_external_local_module() {
                *complete = false;
            }
            pending.extend(
                package
                    .imports(name == start.import_path)
                    .filter_map(|name| packages.get(name).copied()),
            );
        }
    }
    files
}

#[derive(Deserialize)]
struct Overlay {
    #[serde(rename = "Replace", default)]
    replace: BTreeMap<String, String>,
}

struct BuildInputs {
    fingerprints: Inputs,
    overlay: HashSet<String>,
}

fn structural_inputs(
    root: &Path,
    workspace: &str,
    arguments: &Arguments<'_>,
) -> Result<BuildInputs, TiaError> {
    let mut overlaid = HashSet::new();
    let mut files: Vec<_> = STRUCTURAL[..4]
        .iter()
        .map(|(file, _)| root.join(file))
        .collect();
    if !workspace.is_empty() && workspace != "off" {
        files.push(root.join(workspace));
        let sum = format!("{workspace}.sum");
        files.push(root.join(sum));
    }
    for (&flag, &value) in &arguments.build_inputs {
        let path = root.join(value);
        match flag {
            "modfile" => {
                files.push(path.with_extension("sum"));
                files.push(path);
            }
            "overlay" => {
                let data = fs::read(&path).map_err(io_error)?;
                let overlay: Overlay = serde_json::from_slice(&data).map_err(io_error)?;
                for (logical, physical) in
                    overlay.replace.iter().filter(|(_, path)| !path.is_empty())
                {
                    if let Ok(source) = relative_path(root, &root.join(logical)) {
                        overlaid.insert(source);
                    }
                    files.push(root.join(physical));
                }
                files.push(path);
            }
            "pgo" if !matches!(value, "auto" | "off") => files.push(path),
            _ => {}
        }
    }
    let fingerprints = files
        .into_iter()
        .map(|file| {
            let digest = hash_file(&file);
            if digest == UNAVAILABLE_HASH {
                return Err(io_error(format!("read Go build input {}", file.display())));
            }
            let name = file
                .to_str()
                .ok_or_else(|| io_error("Go build input path must be UTF-8"))?;
            Ok((name.to_owned(), digest))
        })
        .collect::<Result<_, TiaError>>()?;
    Ok(BuildInputs {
        fingerprints,
        overlay: overlaid,
    })
}

pub(super) fn discover(
    project: &Project<'_>,
    arguments: &Arguments<'_>,
    workspace: &str,
    environment_fingerprint: &str,
    stderr: &mut dyn Write,
) -> Result<Catalog, TiaError> {
    // -deps supplies imports outside the requested patterns. -test also loads
    // test-only imports. Only packages matched by a pattern become suites.
    let output = project
        .command()
        .args(["list", "-json", "-deps", "-test"])
        .args(&arguments.list_flags)
        .args(&project.patterns)
        .output()
        .map_err(io_error)?;
    stderr.write_all(&output.stderr).map_err(io_error)?;
    stderr.flush().map_err(io_error)?;
    if !output.status.success() {
        return Err(io_error(format!("go list exited with {}", output.status)));
    }
    let packages = serde_json::Deserializer::from_slice(&output.stdout)
        .into_iter::<GoPackage>()
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| io_error(format!("decode go list output: {error}")))?;
    let packages: HashMap<_, _> = packages
        .iter()
        .filter(|package| {
            !package.import_path.is_empty()
                && !package.dir.is_empty()
                && package.for_test.is_empty()
                && (!package.matched.is_empty() || package.dep_only)
        })
        .map(|package| (package.import_path.as_str(), package))
        .collect();
    let structural = structural_inputs(&project.root, workspace, arguments)?;
    let mut inputs = BTreeMap::new();
    let mut complete = true;
    let mut matched = Vec::new();
    let mut local = HashMap::new();
    for (&name, &package) in &packages {
        let inside = project_package(&project.root, package);
        if !package.matched.is_empty() {
            if inside.is_some() {
                matched.push(name);
            } else {
                complete = false;
            }
        }
        if inside.is_some() {
            local.insert(
                name,
                files_in_project(
                    &project.root,
                    package,
                    &structural.overlay,
                    &mut inputs,
                    &mut complete,
                )?,
            );
        }
    }
    if matched.is_empty() {
        return Err(io_error("go list discovered no project packages"));
    }
    sort_utf16(&mut matched);

    let mut modules: Vec<_> = matched
        .iter()
        .filter_map(|name| {
            packages[name]
                .module
                .as_ref()
                .filter(|module| module.main)
                .map(|module| module.path.as_str())
        })
        .collect();
    sort_utf16(&mut modules);
    let name = project
        .options
        .project
        .as_deref()
        .filter(|name| !name.is_empty())
        .or_else(|| modules.first().copied())
        .unwrap_or("go");

    let mut suites = Vec::new();
    let mut observations = Vec::new();
    for import_path in matched {
        let Some(file) = &local[import_path].0 else {
            complete = false;
            continue;
        };
        let package = packages[import_path];
        let id = format!("{PACKAGE_ID_PREFIX}{import_path}");
        let suite_kind = if package.test_go_files.is_empty() && package.x_test_go_files.is_empty() {
            "go-compile"
        } else {
            "go-tests"
        };
        suites.push(TiaSuiteDescriptor {
            adapter: ADAPTER_ID.into(),
            depends_on: None,
            file: file.clone(),
            id: id.clone(),
            project: name.into(),
            resource_locks: None,
            tags: Some(vec![id.clone(), suite_kind.into()]),
        });
        let mut sources: Vec<_> = transitive_files(&packages, &local, package, &mut complete)
            .into_iter()
            .collect();
        sort_utf16(&mut sources);
        for source in sources {
            observations.push(TiaDependencyObservation {
                confidence: EdgeConfidence::Inferred,
                kind: if source == file {
                    EdgeKind::Configuration
                } else {
                    EdgeKind::Import
                },
                source: source.clone(),
                suite_id: id.clone(),
            });
        }
    }
    let fingerprint = hash_bytes(
        serde_json::to_vec(&(
            "go-v3",
            &project.root_text,
            &suites,
            &project.patterns,
            structural.fingerprints,
        ))
        .map_err(io_error)?,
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
    })
}
