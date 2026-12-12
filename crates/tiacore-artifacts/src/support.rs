use std::{
    env, fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use tiacore_wire::{artifacts::TiaArtifactId, TiaError};

pub(crate) fn io_error(message: impl Into<String>) -> TiaError {
    TiaError::Io {
        message: message.into(),
    }
}

pub(crate) fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(time) => time.as_millis() as i64,
        Err(time) => -(time.duration().as_millis() as i64),
    }
}

pub(crate) fn resolve(root: Option<&Path>, path: &Path) -> io::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        let root = root.unwrap_or_else(|| Path::new("."));
        if root.is_absolute() {
            root.join(path)
        } else {
            env::current_dir()?.join(root).join(path)
        }
    };
    let mut resolved = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            _ => resolved.push(component),
        }
    }
    Ok(resolved)
}

pub(crate) fn read_file_bounded(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || metadata.len() > limit {
        return Ok(None);
    }
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut data)?;
    Ok((data.len() as u64 <= limit).then_some(data))
}

pub(crate) fn nonempty_env(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

pub(crate) fn id_text(id: &TiaArtifactId) -> String {
    match id {
        TiaArtifactId::Int(id) => id.to_string(),
        TiaArtifactId::Str(id) => id.clone(),
    }
}
