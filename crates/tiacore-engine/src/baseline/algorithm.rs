use std::{
    collections::{BTreeMap, HashSet},
    sync::LazyLock,
};

use regex::Regex;
use tiacore_wire::runtime_graph::{Baseline, BaselineSource};

use super::fingerprint::UNAVAILABLE_HASH;
use crate::sorted_unique;

pub(super) trait Probe {
    fn current_sha(&self) -> Option<String>;
    fn is_ancestor(&self, ancestor: &str, head: &str) -> bool;
    fn exists(&self, file: &str) -> bool;
    fn hash(&self, file: &str) -> String;
    fn tracked_changes(&self, revision: &str) -> Option<Vec<String>>;
    fn untracked(&self) -> Option<Vec<String>>;
    fn project_files(&self, ignored_prefixes: &[String]) -> Option<Vec<String>>;
}

static TEMPORARY_TOOL_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i-u:\.config\.[cm]?[jt]s\.timestamp-[0-9]+-[a-z0-9]+\.mjs$|(?:^|/)\.[a-z0-9]+-[0-9]+\.bun-build$)"
).unwrap()
});

pub(super) fn is_ignored(path: &str, prefixes: &[String]) -> bool {
    prefixes.iter().any(|prefix| {
        !prefix.is_empty()
            && path
                .strip_prefix(prefix)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
    })
}

pub(super) fn tracked_path(path: &str, prefixes: &[String]) -> bool {
    !is_ignored(path, prefixes) && !TEMPORARY_TOOL_FILE.is_match(path)
}

fn hash_all<'a>(
    probe: &impl Probe,
    paths: impl IntoIterator<Item = &'a String>,
) -> Option<BTreeMap<String, String>> {
    paths
        .into_iter()
        .map(|file| {
            let hash = probe.hash(file);
            (hash != UNAVAILABLE_HASH).then(|| (file.clone(), hash))
        })
        .collect()
}

pub(super) fn capture(probe: &impl Probe, ignored: &[String]) -> Option<Baseline> {
    let Some(sha) = probe.current_sha() else {
        return Some(Baseline {
            sha: String::new(),
            source: Some(BaselineSource::Filesystem),
            working_tree: hash_all(probe, &probe.project_files(ignored)?)?,
        });
    };
    let tracked: HashSet<_> = probe.tracked_changes(&sha)?.into_iter().collect();
    let candidates = sorted_unique(tracked.iter().cloned().chain(probe.untracked()?));
    let working_tree = hash_all(
        probe,
        candidates.iter().filter(|file| {
            tracked_path(file, ignored) && (tracked.contains(*file) || probe.exists(file))
        }),
    )?;
    Some(Baseline {
        sha,
        source: Some(BaselineSource::Git),
        working_tree,
    })
}

pub(super) fn changed_since(
    probe: &impl Probe,
    baseline: &Baseline,
    ignored: &[String],
) -> Option<Vec<String>> {
    if baseline.source == Some(BaselineSource::Filesystem) {
        let current = hash_all(probe, &probe.project_files(ignored)?)?;
        let candidates = sorted_unique(baseline.working_tree.keys().chain(current.keys()).cloned());
        return Some(
            candidates
                .into_iter()
                .filter(|file| baseline.working_tree.get(file) != current.get(file))
                .collect(),
        );
    }
    let head = probe.current_sha()?;
    if baseline.sha != head && !probe.is_ancestor(&baseline.sha, &head) {
        return None;
    }
    let candidates = sorted_unique(
        baseline
            .working_tree
            .keys()
            .cloned()
            .chain(probe.tracked_changes(&baseline.sha)?)
            .chain(probe.untracked()?),
    );
    let candidates: Vec<_> = candidates
        .into_iter()
        .filter(|file| tracked_path(file, ignored))
        .collect();
    let current = hash_all(probe, &candidates)?;
    Some(
        candidates
            .into_iter()
            .filter(|file| baseline.working_tree.get(file) != current.get(file))
            .collect(),
    )
}
