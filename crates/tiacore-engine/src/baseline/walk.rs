use std::{fs, io, path::Path};

use super::algorithm::is_ignored;
use crate::{glob::GlobMatcher, host_path::slash, sorted_unique};

const ALWAYS_IGNORED: &[&str] = &[".git", ".tia", "node_modules"];
const ROOT_OUTPUT: &[&str] = &[".cache", ".turbo", "build", "coverage", "dist"];

struct IgnoreRule {
    ignored: bool,
    named: GlobMatcher,
    below: Option<GlobMatcher>,
}

fn ignore_rules(source: &str) -> Vec<IgnoreRule> {
    source
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let original = line.strip_prefix('!').unwrap_or(line);
            let pattern = original.trim_matches('/');
            if pattern.is_empty() {
                return None;
            }
            let rooted = original.starts_with('/') || pattern.contains('/');
            let patterns = |pattern: String| {
                let matches = if rooted {
                    vec![pattern]
                } else {
                    vec![format!("**/{pattern}"), pattern]
                };
                GlobMatcher::new(&matches)
            };
            Some(IgnoreRule {
                ignored: !line.starts_with('!'),
                named: patterns(pattern.to_owned()),
                below: original
                    .ends_with('/')
                    .then(|| patterns(format!("{pattern}/**/*"))),
            })
        })
        .collect()
}

fn ignored_by_rules(file: &str, directory: bool, rules: &[IgnoreRule]) -> bool {
    rules
        .iter()
        .rev()
        .find(|rule| match &rule.below {
            None => rule.named.is_match(file),
            Some(below) => directory && rule.named.is_match(file) || below.is_match(file),
        })
        .is_some_and(|rule| rule.ignored)
}

pub fn walk_project_files(
    root: impl AsRef<Path>,
    ignored_prefixes: &[String],
) -> Option<Vec<String>> {
    let root = root.as_ref();
    let rules = ignore_rules(&fs::read_to_string(root.join(".gitignore")).unwrap_or_default());
    let mut pending = vec![(root.to_owned(), String::new())];
    let mut files = Vec::new();
    while let Some((directory, prefix)) = pending.pop() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if !prefix.is_empty() && error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        for entry in entries {
            let entry = entry.ok()?;
            let name = entry.file_name();
            let name = name.to_str()?;
            let file = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            };
            if is_ignored(&file, ignored_prefixes) {
                continue;
            }
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => return None,
            };
            if ignored_by_rules(&file, kind.is_dir(), &rules) {
                continue;
            }
            if kind.is_dir()
                && !ALWAYS_IGNORED.contains(&name)
                && !(prefix.is_empty() && ROOT_OUTPUT.contains(&name))
            {
                pending.push((entry.path(), file));
            } else if kind.is_file() {
                files.push(slash(&file));
            }
        }
    }
    Some(sorted_unique(files))
}
