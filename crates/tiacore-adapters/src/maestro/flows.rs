use std::{collections::HashMap, fs, path::Path};

use tiacore_engine::host_path::resolve_path;
use tiacore_wire::TiaError;
use yaml_rust2::{Yaml, YamlLoader};

use super::Options;
use crate::{files_under, io_error, path_text, project_path, sorted};

pub(super) struct Flow {
    pub app_id: Option<String>,
    pub name: String,
    pub tags: Vec<String>,
    pub included: bool,
    pub runs: Vec<String>,
    pub uses: Vec<String>,
    pub variable_uses: bool,
}

fn strings(value: &Yaml) -> impl Iterator<Item = &str> {
    value
        .as_vec()
        .into_iter()
        .flatten()
        .filter_map(Yaml::as_str)
}

fn references(documents: &[Yaml]) -> (Vec<&str>, Vec<&str>) {
    let mut pending: Vec<_> = documents.iter().collect();
    let mut flows = Vec::new();
    let mut assets = Vec::new();
    while let Some(node) = pending.pop() {
        match node {
            Yaml::Array(items) => pending.extend(items),
            Yaml::Hash(entries) => {
                for (key, value) in entries {
                    let file = || value.as_str().or_else(|| value["file"].as_str());
                    match key.as_str() {
                        Some("runFlow") => flows.extend(file()),
                        Some("runScript") => assets.extend(file()),
                        Some("addMedia") => assets.extend(strings(if value.is_hash() {
                            &value["files"]
                        } else {
                            value
                        })),
                        _ => {}
                    }
                    pending.push(value);
                }
            }
            _ => {}
        }
    }
    (flows, assets)
}

pub(super) fn read(
    root: &str,
    directory: &str,
    options: &Options,
) -> Result<HashMap<String, Flow>, TiaError> {
    let mut flows = HashMap::new();
    for relative in files_under(directory, true, &[])? {
        if matches!(relative.as_str(), "config.yaml" | "config.yml")
            || !relative.ends_with(".yaml") && !relative.ends_with(".yml")
        {
            continue;
        }
        let path = Path::new(directory).join(relative);
        let file = project_path(root, path_text(&path)?)?;
        let source = fs::read_to_string(&path).map_err(io_error)?;
        let documents = YamlLoader::load_from_str(&source).map_err(|error| {
            TiaError::Invalid(format!("invalid Maestro flow {}: {error}", path.display()))
        })?;
        let metadata = documents.first().unwrap_or(&Yaml::BadValue);
        let tags = sorted(strings(&metadata["tags"]).map(str::to_owned).collect());
        let included = !options.exclude_tags.iter().any(|tag| tags.contains(tag))
            && (options.include_tags.is_empty()
                || options.include_tags.iter().any(|tag| tags.contains(tag)));
        let (targets, assets) = references(&documents);
        let parent = path_text(path.parent().unwrap())?;
        let resolve = |name: &str| project_path(root, &resolve_path(parent, name));
        let follow = |name: &str| {
            if name.contains("${") {
                None
            } else {
                resolve(name).ok()
            }
        };
        let runs = if included {
            targets.into_iter().map(resolve).collect::<Result<_, _>>()?
        } else {
            targets.into_iter().filter_map(follow).collect()
        };
        let flow = Flow {
            app_id: metadata["appId"].as_str().map(str::to_owned),
            name: metadata["name"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&file)
                .into(),
            tags,
            included,
            runs: sorted(runs),
            variable_uses: assets.iter().any(|name| name.contains("${")),
            uses: sorted(assets.into_iter().filter_map(follow).collect()),
        };
        flows.insert(file, flow);
    }
    Ok(flows)
}
