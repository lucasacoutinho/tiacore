use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Write},
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tiacore_engine::plan::protocol::normalize_protocol_path;
use tiacore_wire::{
    protocol::TiaImpactGraph,
    runtime_graph::{Baseline, BaselineSource},
    TiaError,
};

use super::{host_path, io_error};

const STATE_VERSION: u8 = 1;
const STATE_LIMIT: u64 = 256 << 20;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct State {
    pub state_version: u8,
    pub graph: TiaImpactGraph,
    pub baseline: Baseline,
    pub inputs: BTreeMap<String, String>,
}

impl State {
    pub fn read(path: &Path) -> Result<Option<Self>, TiaError> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(error)),
        };
        if file.metadata().map_err(io_error)?.len() > STATE_LIMIT {
            return Err(io_error("Cargo impact state is too large"));
        }
        let mut decoder =
            serde_json::Deserializer::from_reader(BufReader::new(file.take(STATE_LIMIT + 1)));
        let state = Self::deserialize(&mut decoder).map_err(io_error)?;
        decoder.end().map_err(io_error)?;
        let baseline_valid = match state.baseline.source {
            Some(BaselineSource::Git) => {
                matches!(state.baseline.sha.len(), 40 | 64)
                    && state
                        .baseline
                        .sha
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit())
            }
            Some(BaselineSource::Filesystem) => state.baseline.sha.is_empty(),
            _ => false,
        };
        if state.state_version != STATE_VERSION || !state.graph.complete || !baseline_valid {
            return Err(io_error("incompatible Cargo impact state"));
        }
        for path in state
            .baseline
            .working_tree
            .keys()
            .chain(state.inputs.keys())
        {
            if normalize_protocol_path(path)? != *path {
                return Err(io_error(format!("invalid Cargo impact state path {path}")));
            }
        }
        Ok(Some(state))
    }

    pub fn save(
        path: &Path,
        graph: TiaImpactGraph,
        baseline: Baseline,
        inputs: BTreeMap<String, String>,
    ) -> Result<(), TiaError> {
        let state = Self {
            state_version: STATE_VERSION,
            graph,
            baseline,
            inputs,
        };
        let directory = path.parent().expect("a state file has a cache directory");
        fs::create_dir_all(directory).map_err(io_error)?;
        let mut temp = tempfile::Builder::new()
            .suffix(".tmp")
            .tempfile_in(directory)
            .map_err(io_error)?;
        {
            let mut writer = BufWriter::new(temp.as_file_mut());
            serde_json::to_writer_pretty(&mut writer, &state).map_err(io_error)?;
            writer.write_all(b"\n").map_err(io_error)?;
            writer.flush().map_err(io_error)?;
        }
        if temp.as_file().metadata().map_err(io_error)?.len() > STATE_LIMIT {
            return Err(io_error("Cargo impact state is too large"));
        }
        temp.as_file().sync_all().map_err(io_error)?;
        temp.persist(path).map_err(io_error)?;
        Ok(())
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
            Ok(real) if !host_path(&real)?.starts_with(root) => return Err(escapes()),
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    Ok(directory.join("state.json"))
}
