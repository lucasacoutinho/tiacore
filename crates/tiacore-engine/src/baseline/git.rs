use std::{
    cell::OnceCell,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use crate::host_path::{relative_path, slash};

const MAX_OUTPUT_BYTES: u64 = 20 * 1024 * 1024;
const HEAD_AND_TOP: &[&str] = &[
    "rev-parse",
    "--is-inside-work-tree",
    "--show-toplevel",
    "--verify",
    "HEAD",
];

fn exec(root: &Path, args: &[&str]) -> Option<(bool, String)> {
    let mut child = Command::new("git")
        .current_dir(root)
        .args(["-c", "core.quotepath=false"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("git stdout is piped")
        .take(MAX_OUTPUT_BYTES + 1)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() as u64 > MAX_OUTPUT_BYTES {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    Some((
        child.wait().ok()?.success(),
        String::from_utf8_lossy(&bytes).into_owned(),
    ))
}

fn run(root: &Path, args: &[&str]) -> Option<String> {
    let (success, output) = exec(root, args)?;
    success.then_some(output)
}

fn text(root: &Path, args: &[&str]) -> Option<String> {
    run(root, args)
        .map(|output| output.trim().to_owned())
        .filter(|output| !output.is_empty())
}

fn paths(root: &Path, args: &[&str]) -> Option<Vec<String>> {
    Some(
        run(root, args)?
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

struct Location {
    head: Option<String>,
    top: Option<PathBuf>,
}

pub(super) struct Git<'a> {
    root: &'a Path,
    location: OnceCell<Option<Location>>,
    fallback_top: OnceCell<Option<PathBuf>>,
}

impl<'a> Git<'a> {
    pub(super) fn new(root: &'a Path) -> Self {
        Self {
            root,
            location: OnceCell::new(),
            fallback_top: OnceCell::new(),
        }
    }

    fn locate(&self) -> Option<&Location> {
        self.location
            .get_or_init(|| {
                let (success, output) = exec(self.root, HEAD_AND_TOP)?;
                let (inside, rest) = output.split_once('\n').unwrap_or((&output, ""));
                if inside.trim() == "true" {
                    if !success && !rest.trim().is_empty() {
                        return Some(Location {
                            head: None,
                            top: Some(PathBuf::from(rest.trim())),
                        });
                    }
                    if success
                        && let Some((top, head)) = rest.trim_end().rsplit_once('\n')
                        && !top.trim().is_empty()
                        && !head.trim().is_empty()
                    {
                        return Some(Location {
                            head: Some(head.trim().to_owned()),
                            top: Some(PathBuf::from(top.trim())),
                        });
                    }
                }
                if inside.is_empty() && !success {
                    return None;
                }
                Some(Location {
                    head: text(self.root, &["rev-parse", "--verify", "HEAD"]),
                    top: None,
                })
            })
            .as_ref()
    }

    pub(super) fn current_sha(&self) -> Option<String> {
        self.locate()?.head.clone()
    }

    fn top(&self) -> Option<&Path> {
        let location = self.locate()?;
        location.top.as_deref().or_else(|| {
            self.fallback_top
                .get_or_init(|| {
                    text(self.root, &["rev-parse", "--show-toplevel"]).map(PathBuf::from)
                })
                .as_deref()
        })
    }

    fn repository_paths(&self, args: &[&str]) -> Option<Vec<String>> {
        let top = self.top()?;
        let normalize = |path: &Path| {
            let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            resolved.to_str().map(crate::host_path::strip_verbatim)
        };
        let root = normalize(self.root)?;
        let top_root = normalize(top)?;
        let top_path = PathBuf::from(&top_root);
        paths(&top_path, args)?
            .into_iter()
            .map(|path| relative_path(&root, top_path.join(path).to_str()?))
            .collect()
    }

    pub(super) fn tracked_changes(&self, revision: &str) -> Option<Vec<String>> {
        if revision.starts_with('-') {
            return None;
        }
        self.repository_paths(&[
            "diff",
            "--name-only",
            "--no-renames",
            "--ignore-submodules=none",
            "--diff-filter=ACDMRTUXB",
            "-z",
            revision,
            "--",
        ])
    }

    pub(super) fn untracked(&self) -> Option<Vec<String>> {
        self.repository_paths(&["ls-files", "-z", "--others", "--exclude-standard"])
    }

    pub(super) fn project_paths(&self) -> Option<Vec<String>> {
        Some(
            paths(
                self.root,
                &[
                    "ls-files",
                    "-z",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                ],
            )?
            .iter()
            .map(|path| slash(path))
            .collect(),
        )
    }
}

pub fn current_sha(root: impl AsRef<Path>) -> Option<String> {
    Git::new(root.as_ref()).current_sha()
}

pub fn is_ancestor(root: impl AsRef<Path>, ancestor: &str, descendant: &str) -> bool {
    if ancestor.starts_with('-') || descendant.starts_with('-') {
        return false;
    }
    run(
        root.as_ref(),
        &["merge-base", "--is-ancestor", ancestor, descendant],
    )
    .is_some()
}

pub fn repository_top(root: impl AsRef<Path>) -> Option<String> {
    Some(slash(&Git::new(root.as_ref()).top()?.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looking_up_the_head_does_not_look_up_the_fallback_top() {
        let root = tempfile::tempdir().unwrap();
        let git = Git::new(root.path());
        let location = Location {
            head: Some("head".into()),
            top: None,
        };
        assert!(git.location.set(Some(location)).is_ok());
        assert_eq!(git.current_sha().as_deref(), Some("head"));
        assert!(git.fallback_top.get().is_none());
        assert!(git.top().is_none());
        assert_eq!(git.fallback_top.get(), Some(&None));
    }
}
