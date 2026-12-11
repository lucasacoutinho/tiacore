use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, RwLock},
};

use tiacore_wire::{ports::BaselineBackend, runtime_graph::Baseline};

use super::{
    algorithm::{self, tracked_path, Probe},
    fingerprint::DELETED_HASH,
};

#[derive(Clone, Debug, Default)]
pub struct MemoryCommit {
    pub files: BTreeMap<String, String>,
    pub sha: String,
}

#[derive(Clone, Debug, Default)]
pub struct MemoryProject {
    /// Linear history, oldest commit first.
    pub commits: Vec<MemoryCommit>,
    pub files: BTreeMap<String, String>,
    pub untracked: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct MemoryBaselines {
    projects: Arc<RwLock<BTreeMap<String, MemoryProject>>>,
}

impl MemoryBaselines {
    pub fn new(projects: BTreeMap<String, MemoryProject>) -> Self {
        Self {
            projects: Arc::new(RwLock::new(projects)),
        }
    }

    pub fn set_project(&self, root: impl Into<String>, project: MemoryProject) {
        self.projects
            .write()
            .expect("memory projects lock")
            .insert(root.into(), project);
    }

    fn with_project<T>(&self, root: &str, read: impl FnOnce(&MemoryProject) -> T) -> T {
        let projects = self.projects.read().expect("memory projects lock");
        match projects.get(root) {
            Some(project) => read(project),
            None => read(&MemoryProject::default()),
        }
    }
}

impl Probe for MemoryProject {
    fn current_sha(&self) -> Option<String> {
        self.commits.last().map(|commit| commit.sha.clone())
    }

    fn is_ancestor(&self, ancestor: &str, head: &str) -> bool {
        let index = |sha: &str| self.commits.iter().position(|commit| commit.sha == sha);
        index(ancestor)
            .zip(index(head))
            .is_some_and(|(from, to)| from <= to)
    }

    fn exists(&self, file: &str) -> bool {
        self.files.contains_key(file)
    }

    fn hash(&self, file: &str) -> String {
        self.files
            .get(file)
            .cloned()
            .unwrap_or_else(|| DELETED_HASH.into())
    }

    fn tracked_changes(&self, revision: &str) -> Option<Vec<String>> {
        let before = &self
            .commits
            .iter()
            .find(|commit| commit.sha == revision)?
            .files;
        let untracked: HashSet<_> = self.untracked.iter().collect();
        Some(crate::sorted_unique(
            before
                .keys()
                .chain(self.files.keys())
                .filter(|file| {
                    !untracked.contains(file) && before.get(*file) != self.files.get(*file)
                })
                .cloned(),
        ))
    }

    fn untracked(&self) -> Option<Vec<String>> {
        Some(self.untracked.clone())
    }

    fn project_files(&self, ignored: &[String]) -> Option<Vec<String>> {
        Some(
            self.files
                .keys()
                .filter(|file| tracked_path(file, ignored))
                .cloned()
                .collect(),
        )
    }
}

impl BaselineBackend for MemoryBaselines {
    fn capture(&self, root: &str, ignored: &[String]) -> Option<Baseline> {
        self.with_project(root, |project| algorithm::capture(project, ignored))
    }

    fn changed_since(
        &self,
        root: &str,
        baseline: &Baseline,
        ignored: &[String],
    ) -> Option<Vec<String>> {
        self.with_project(root, |project| {
            algorithm::changed_since(project, baseline, ignored)
        })
    }

    fn current_sha(&self, root: &str) -> Option<String> {
        self.with_project(root, Probe::current_sha)
    }

    fn is_ancestor(&self, root: &str, ancestor: &str, descendant: &str) -> bool {
        self.with_project(root, |project| project.is_ancestor(ancestor, descendant))
    }
}
