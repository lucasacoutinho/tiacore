use std::{fs, io, path::Path};

use crate::{glob::GlobMatcher, host_path::slash, sorted_unique};

const EXCLUDED: &[&str] = &[".git", ".tia", "build", "coverage", "dist", "node_modules"];

pub fn matching_files(root: impl AsRef<Path>, patterns: &[String]) -> io::Result<Vec<String>> {
    let matcher = GlobMatcher::new(patterns);
    let root = root.as_ref();
    let mut pending = vec![root.to_owned()];
    let mut files = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() && !EXCLUDED.contains(&entry.file_name().to_string_lossy().as_ref()) {
                pending.push(entry.path());
            } else if kind.is_file() {
                let path = entry.path();
                let file = slash(
                    &path
                        .strip_prefix(root)
                        .expect("walk entry below root")
                        .to_string_lossy(),
                );
                if matcher.is_match(&file) {
                    files.push(file);
                }
            }
        }
    }
    Ok(sorted_unique(files))
}
