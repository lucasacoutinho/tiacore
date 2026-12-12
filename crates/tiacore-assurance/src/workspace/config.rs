use std::path::Path;

use tiacore_wire::TiaError;

use crate::{invalid, io_error, read_bounded};

use super::{options::TiaWorkspaceOptions, runner::TiaWorkspaceRunner};

pub const DEFAULT_WORKSPACE_CONFIG: &str = "tiacore.workspace.json";
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// Resolves the workspace root relative to the config file's directory.
pub fn load_workspace(config: impl AsRef<Path>) -> Result<TiaWorkspaceRunner, TiaError> {
    let config = std::path::absolute(config).map_err(io_error)?;
    let bytes = read_bounded(&config, MAX_CONFIG_BYTES)?;
    let mut options: TiaWorkspaceOptions = serde_json::from_slice(&bytes).map_err(|error| {
        invalid(format!(
            "TIA workspace config {}: {error}",
            config.display()
        ))
    })?;
    let directory = config.parent().unwrap_or_else(|| Path::new("."));
    let root = directory.join(options.root.as_deref().unwrap_or("."));
    options.root = Some(
        root.into_os_string()
            .into_string()
            .map_err(|_| invalid("TIA workspace root must be UTF-8"))?,
    );
    TiaWorkspaceRunner::new(options)
}

pub fn load_default_workspace() -> Result<TiaWorkspaceRunner, TiaError> {
    load_workspace(DEFAULT_WORKSPACE_CONFIG)
}
