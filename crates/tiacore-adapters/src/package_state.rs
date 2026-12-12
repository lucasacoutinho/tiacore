use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tiacore_engine::{host_path::strip_verbatim, plan::protocol::normalize_protocol_path};
use tiacore_wire::{protocol::TiaImpactGraph, runtime_graph::Baseline, TiaError};

use crate::{io_error, load_state, path_text, save_state, valid_baseline};

pub(super) struct StateFormat {
    label: &'static str,
    version: u8,
}

pub(super) const CARGO: StateFormat = StateFormat {
    label: "Cargo impact state",
    version: 1,
};
pub(super) const GO: StateFormat = StateFormat {
    label: "Go impact state",
    version: 2,
};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct State {
    state_version: u8,
    pub graph: TiaImpactGraph,
    pub baseline: Baseline,
    pub inputs: BTreeMap<String, String>,
}

impl StateFormat {
    pub fn read(&self, path: &Path) -> Result<Option<State>, TiaError> {
        let Some(state) = load_state::<State>(path, self.label)? else {
            return Ok(None);
        };
        if state.state_version != self.version
            || !state.graph.complete
            || !valid_baseline(&state.baseline)
        {
            return Err(io_error(format!("incompatible {}", self.label)));
        }
        for path in state
            .baseline
            .working_tree
            .keys()
            .chain(state.inputs.keys())
        {
            if normalize_protocol_path(path)? != *path {
                return Err(io_error(format!("invalid {} path {path}", self.label)));
            }
        }
        Ok(Some(state))
    }

    pub fn save(
        &self,
        path: &Path,
        graph: TiaImpactGraph,
        baseline: Baseline,
        inputs: BTreeMap<String, String>,
    ) -> Result<(), TiaError> {
        let state = State {
            state_version: self.version,
            graph,
            baseline,
            inputs,
        };
        save_state(path, &state, self.label)
    }
}

pub(super) fn state_path(root: &Path, cache: &Path) -> Result<PathBuf, TiaError> {
    if cache.is_absolute() {
        return Ok(cache.join("state.json"));
    }
    let mut relative = PathBuf::new();
    let escapes = || {
        TiaError::Invalid(format!(
            "cache directory escapes project: {}",
            cache.display()
        ))
    };
    for part in cache.components() {
        match part {
            Component::CurDir => {}
            Component::Normal(name) => relative.push(name),
            Component::ParentDir if relative.pop() => {}
            _ => return Err(escapes()),
        }
    }
    let directory = root.join(relative);
    for ancestor in directory.ancestors() {
        match fs::canonicalize(ancestor) {
            Ok(real) if !Path::new(&strip_verbatim(path_text(&real)?)).starts_with(root) => {
                return Err(escapes())
            }
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    Ok(directory.join("state.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiacore_wire::runtime_graph::BaselineSource;

    #[test]
    fn package_caches_keep_distinct_wire_versions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let baseline = Baseline {
            sha: String::new(),
            source: Some(BaselineSource::Filesystem),
            working_tree: BTreeMap::new(),
        };
        let graph = crate::RunOptions::default().new_graph(&["suite"], vec![], vec![]);
        for (writer, other, version) in [(&CARGO, &GO, 1), (&GO, &CARGO, 2)] {
            writer
                .save(&path, graph.clone(), baseline.clone(), BTreeMap::new())
                .unwrap();
            let saved = writer.read(&path).unwrap().unwrap();
            assert_eq!(saved.state_version, version);
            assert_eq!(saved.graph, graph);
            assert!(other.read(&path).is_err());
        }
    }
}
