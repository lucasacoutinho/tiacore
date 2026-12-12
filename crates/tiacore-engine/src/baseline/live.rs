use std::{
    fs,
    path::{Path, PathBuf},
};

use tiacore_wire::{ports::BaselineBackend, runtime_graph::Baseline};

use super::{
    algorithm::{self, tracked_path, Probe},
    fingerprint::hash_file,
    git::{self, Git},
    walk::walk_project_files,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct LiveBaselines;

struct LiveProbe<'a> {
    root: &'a Path,
    git: Git<'a>,
}

impl Probe for LiveProbe<'_> {
    fn current_sha(&self) -> Option<String> {
        self.git.current_sha()
    }
    fn is_ancestor(&self, ancestor: &str, head: &str) -> bool {
        git::is_ancestor(self.root, ancestor, head)
    }
    fn exists(&self, file: &str) -> bool {
        self.root.join(file).exists()
    }
    fn hash(&self, file: &str) -> String {
        hash_file(self.root.join(file))
    }
    fn tracked_changes(&self, revision: &str) -> Option<Vec<String>> {
        self.git.tracked_changes(revision)
    }
    fn untracked(&self) -> Option<Vec<String>> {
        self.git.untracked()
    }

    fn project_files(&self, ignored: &[String]) -> Option<Vec<String>> {
        let mut files = self
            .git
            .project_paths()
            .or_else(|| walk_project_files(self.root, ignored))?;
        files.retain(|file| tracked_path(file, ignored));
        Some(files)
    }
}

fn real_root(root: &str) -> PathBuf {
    let resolved = fs::canonicalize(root).unwrap_or_else(|_| PathBuf::from(root));
    match resolved.to_str() {
        Some(text) => PathBuf::from(crate::host_path::strip_verbatim(text)),
        None => resolved,
    }
}

impl BaselineBackend for LiveBaselines {
    fn capture(&self, root: &str, ignored: &[String]) -> Option<Baseline> {
        let root = real_root(root);
        algorithm::capture(
            &LiveProbe {
                root: &root,
                git: Git::new(&root),
            },
            ignored,
        )
    }

    fn changed_since(
        &self,
        root: &str,
        baseline: &Baseline,
        ignored: &[String],
    ) -> Option<Vec<String>> {
        let root = real_root(root);
        algorithm::changed_since(
            &LiveProbe {
                root: &root,
                git: Git::new(&root),
            },
            baseline,
            ignored,
        )
    }

    fn current_sha(&self, root: &str) -> Option<String> {
        git::current_sha(root)
    }

    fn is_ancestor(&self, root: &str, ancestor: &str, descendant: &str) -> bool {
        git::is_ancestor(root, ancestor, descendant)
    }
}
