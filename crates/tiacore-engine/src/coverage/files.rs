use std::{fs, io, path::Path};

use super::{merge::CoverageMap, FileCoverage};
use crate::{
    glob::{GlobMatcher, GlobOptions},
    host_path::{relative_path, resolve_path, slash},
};

#[derive(Debug, Default)]
pub struct CoverageFileOptions {
    /// None keeps the observed files. An explicit list can also include
    /// unexecuted project files supplied by the host's instrumenter.
    pub include: Option<Vec<String>>,
    pub exclude: Vec<String>,
}

pub struct SelectedCoverage {
    pub coverage: CoverageMap,
    pub warnings: Vec<String>,
}

fn matches_path(file: &str, root: &str, matcher: &GlobMatcher) -> bool {
    let absolute = slash(&resolve_path("", file));
    matcher.is_match(&absolute)
        || relative_path(root, &absolute).is_some_and(|relative| matcher.is_match(&relative))
}

pub fn selected_coverage(
    mut coverage: CoverageMap,
    root: &str,
    options: &CoverageFileOptions,
    mut zero_coverage: impl FnMut(&str) -> Result<FileCoverage, String>,
) -> io::Result<SelectedCoverage> {
    let glob_options = GlobOptions {
        dot: true,
        contains: true,
    };
    let includes = options
        .include
        .as_ref()
        .map(|include| GlobMatcher::with_options(include, glob_options));
    let excludes = GlobMatcher::with_options(&options.exclude, glob_options);
    let selected = |file: &str| {
        includes
            .as_ref()
            .is_none_or(|matcher| matches_path(file, root, matcher))
            && !matches_path(file, root, &excludes)
    };
    coverage.retain(|file, _| Path::new(file).exists() && selected(file));
    let mut warnings = Vec::new();
    if let Some(patterns) = &options.include {
        let discovery = GlobMatcher::new(patterns);
        let exact_exclusions = GlobMatcher::new(&options.exclude);
        if !patterns.is_empty() {
            let root = resolve_path("", root);
            let mut pending = vec![Path::new(&root).to_owned()];
            let mut candidates = Vec::new();
            while let Some(directory) = pending.pop() {
                for entry in fs::read_dir(directory)? {
                    let entry = entry?;
                    let path = entry.path();
                    let absolute = path.to_string_lossy();
                    let Some(relative) = relative_path(&root, &absolute) else {
                        continue;
                    };
                    if exact_exclusions.is_match(&relative)
                        || exact_exclusions.is_match(&slash(&absolute))
                    {
                        continue;
                    }
                    let kind = entry.file_type()?;
                    if kind.is_dir() {
                        pending.push(path);
                    } else if kind.is_file()
                        && (discovery.is_match(&relative) || discovery.is_match(&slash(&absolute)))
                    {
                        candidates.push(absolute.into_owned());
                    }
                }
            }
            tiacore_core::canonical::sort_utf16(&mut candidates);
            for file in candidates {
                if coverage.contains_key(&file) || !selected(&file) {
                    continue;
                }
                match zero_coverage(&file) {
                    Ok(entry) => {
                        coverage.insert(file, entry);
                    }
                    Err(error) => warnings.push(format!(
                        "TIA coverage could not include {}: {error}",
                        slash(&file)
                    )),
                }
            }
        }
    }
    Ok(SelectedCoverage { coverage, warnings })
}
