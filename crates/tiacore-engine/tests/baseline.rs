mod common;

use std::{fs, path::Path, process::Command};

use tiacore_engine::{
    baseline::{
        fingerprint::{
            hash_bytes, hash_file, project_fingerprint, runner_fingerprint, FingerprintEnvironment,
            FingerprintOptions, DELETED_HASH,
        },
        LiveBaselines, MemoryBaselines, MemoryCommit, MemoryProject,
    },
    glob::{GlobMatcher, GlobOptions},
    host_path::{is_inside, project_file, project_relative, resolve_cache_dir, tracked_file},
};
use tiacore_wire::{
    ports::BaselineBackend,
    runtime_graph::{Baseline, BaselineSource},
};

use common::write;

fn git(root: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

#[test]
fn git_baselines_cover_dirty_states_renames_siblings_and_ancestry() {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-q"]);
    git(root.path(), &["config", "user.name", "TIA Test"]);
    git(
        root.path(),
        &["config", "user.email", "tia@example.invalid"],
    );
    write(root.path(), "packages/a/keep.ts", "a");
    write(root.path(), "packages/b/other.ts", "b");
    write(root.path(), "packages/a/removed.ts", "gone");
    git(root.path(), &["add", "."]);
    git(root.path(), &["commit", "-qm", "initial"]);
    let sub = root.path().join("packages/a");
    let sub = sub.to_str().unwrap();
    let base = LiveBaselines;
    let first = base.current_sha(sub).unwrap();
    fs::remove_file(root.path().join("packages/a/removed.ts")).unwrap();
    write(root.path(), "packages/b/other.ts", "edited");
    write(root.path(), "packages/a/new ü.ts", "new");
    write(root.path(), "packages/a/cache/ignored", "1");
    let ignored = ["cache".into()];
    let captured = base.capture(sub, &ignored).unwrap();
    assert_eq!(captured.source, Some(BaselineSource::Git));
    assert_eq!(captured.working_tree["../b/other.ts"], hash_bytes("edited"));
    assert_eq!(captured.working_tree["removed.ts"], DELETED_HASH);
    assert_eq!(captured.working_tree["new ü.ts"], hash_bytes("new"));
    assert_eq!(captured.working_tree.len(), 3);
    assert_eq!(
        base.changed_since(sub, &captured, &ignored),
        Some(Vec::new())
    );

    git(
        root.path(),
        &["mv", "packages/a/keep.ts", "packages/a/renamed.ts"],
    );
    git(root.path(), &["commit", "-qm", "rename"]);
    let head = base.current_sha(sub).unwrap();
    assert!(base.is_ancestor(sub, &first, &head));
    assert!(!base.is_ancestor(sub, &head, &first));
    assert_eq!(
        base.changed_since(sub, &captured, &ignored).unwrap(),
        ["keep.ts", "renamed.ts"]
    );
    let invalid = Baseline {
        sha: "1111111".into(),
        ..captured
    };
    assert!(base.changed_since(sub, &invalid, &[]).is_none());
}

#[test]
fn filesystem_fallback_applies_root_gitignore_and_ignored_prefixes() {
    let root = tempfile::tempdir().unwrap();
    for file in [
        "src/a.ts",
        "src/a.log",
        "src/keep.log",
        "src/cache/b",
        "src/build/b",
        "build/a",
        "tmp/b",
        ".tmp-123.bun-build",
    ] {
        write(root.path(), file, file);
    }
    write(root.path(), ".gitignore", "*.log\n!src/keep.log\ncache/\n");
    let path = root.path().to_str().unwrap();
    let ignored = ["tmp".into(), String::new()];
    let baseline = LiveBaselines.capture(path, &ignored).unwrap();
    assert_eq!(baseline.source, Some(BaselineSource::Filesystem));
    assert_eq!(
        baseline
            .working_tree
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [".gitignore", "src/a.ts", "src/build/b", "src/keep.log"]
    );
    write(root.path(), "src/a.ts", "edit");
    write(root.path(), "src/new.ts", "new");
    fs::remove_file(root.path().join("src/keep.log")).unwrap();
    assert_eq!(
        LiveBaselines
            .changed_since(path, &baseline, &ignored)
            .unwrap(),
        ["src/a.ts", "src/keep.log", "src/new.ts"]
    );
}

#[test]
fn memory_baselines_track_the_same_states_and_reject_unavailable_hashes() {
    let mut project = MemoryProject {
        commits: vec![MemoryCommit {
            sha: "one".into(),
            files: [("removed".into(), "hash".into())].into(),
        }],
        ..MemoryProject::default()
    };
    let memory = MemoryBaselines::new([("root".into(), project.clone())].into());
    let base = memory.capture("root", &[]).unwrap();
    assert_eq!(base.working_tree["removed"], DELETED_HASH);
    project.files.insert("new".into(), "new hash".into());
    project.untracked.push("new".into());
    memory.set_project("root", project.clone());
    assert_eq!(memory.changed_since("root", &base, &[]).unwrap(), ["new"]);
    project.files.insert("new".into(), "<unavailable>".into());
    memory.set_project("root", project);
    assert!(memory.changed_since("root", &base, &[]).is_none());
}

#[test]
fn fingerprint_matches_javascript_field_order_and_includes_extra_files() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "package.json", "{}");
    write(root.path(), "pnpm-lock.yaml", "lock");
    write(root.path(), "src/settings.ts", "hello");
    write(root.path(), "sub/package.json", "not structural");
    let environment = FingerprintEnvironment::host("24.4.0", Some("1.3.0".into()));
    let fixture = serde_json::json!({
        "arch": environment.arch, "exclude": [], "frameworks": "", "ignoreChanges": [],
        "include": [], "node": "24", "onUnknownChange": "full", "platform": environment.platform,
        "plugin": environment.plugin_version, "runtime": "bun-1",
        "structural": [["missing".to_owned(), DELETED_HASH.to_owned()], ["package.json".to_owned(), hash_bytes("{}")],
                       ["pnpm-lock.yaml".to_owned(), hash_bytes("lock")], ["src/settings.ts".to_owned(), hash_bytes("hello")]]
    });
    let actual = project_fingerprint(
        root.path(),
        &FingerprintOptions::default(),
        &["src/settings.ts".into(), "missing".into()],
        &environment,
    )
    .unwrap();
    assert_eq!(actual, hash_bytes(fixture.to_string()));
    assert_eq!(hash_file(root.path()), "<unavailable>");
    let runner = runner_fingerprint(
        &actual,
        &["b".into(), "a".into()],
        "config",
        "custom",
        Some(&["z".into(), "a".into()]),
    );
    assert_eq!(runner, hash_bytes(serde_json::json!({"core": actual, "files":["a","b"], "fingerprint":"config","runner":"custom","testFiles":["a","z"]}).to_string()));
}

#[test]
fn portable_paths_and_globs_preserve_project_boundaries() {
    assert_eq!(
        project_relative("C:\\work\\repo", "c:/WORK/repo/src\\a.ts").as_deref(),
        Some("src/a.ts")
    );
    assert_eq!(
        project_file("C:\\work\\repo", "D:/work/repo/src/a.ts"),
        None
    );
    assert_eq!(
        project_file("\\\\srv\\share\\repo", "//srv/share/repo/it.ts").as_deref(),
        Some("it.ts")
    );
    assert!(!is_inside("/work/repo", "/work/repository/file"));
    assert_eq!(
        tracked_file("/repo/packages/a", "/repo/packages/b/file", "/repo").as_deref(),
        Some("../b/file")
    );
    assert_eq!(
        resolve_cache_dir("C:\\work\\repo", "../cache"),
        "C:\\work\\cache"
    );
    let matcher = GlobMatcher::new(&["**/*.{ts,tsx}", "test/file?.js"]);
    for path in ["one.ts", ".hidden/.one.tsx", "test/file1.js"] {
        assert!(matcher.is_match(path), "{path}");
    }
    for path in ["one.ts/other", "test/file10.js", "file1.js"] {
        assert!(!matcher.is_match(path), "{path}");
    }
    assert!(GlobMatcher::new(&["docs/**"]).is_match("docs"));
    assert!(GlobMatcher::new(&["!**/*.ts"]).is_match("readme.md"));
    assert!(!GlobMatcher::new(&["!**/*.ts"]).is_match("main.ts"));
    assert!(!GlobMatcher::with_options(
        &["**/*.ts"],
        GlobOptions {
            dot: false,
            contains: false
        }
    )
    .is_match("dir/.secret.ts"));
}

fn memory_project() -> MemoryProject {
    MemoryProject {
        commits: vec![
            MemoryCommit {
                sha: "c1".into(),
                files: [("a.ts".into(), "h1".into()), ("b.ts".into(), "h2".into())].into(),
            },
            MemoryCommit {
                sha: "c2".into(),
                files: [("a.ts".into(), "h1".into()), ("b.ts".into(), "h3".into())].into(),
            },
        ],
        files: [("a.ts".into(), "h1".into()), ("b.ts".into(), "h3".into())].into(),
        untracked: vec![],
    }
}

fn memory_with(project: MemoryProject) -> MemoryBaselines {
    MemoryBaselines::new([("/p".into(), project)].into())
}

#[test]
fn memory_capture_dirty_deleted_untracked_and_ignored() {
    let mut project = memory_project();
    project.files = [
        ("a.ts".into(), "dirty".into()),
        ("new.ts".into(), "n1".into()),
    ]
    .into();
    project.untracked = vec!["new.ts".into()];
    let memory = memory_with(project);
    let base = memory.capture("/p", &[]).unwrap();
    assert_eq!(base.sha, "c2");
    assert_eq!(base.source, Some(BaselineSource::Git));
    assert_eq!(
        base.working_tree,
        [
            ("a.ts".into(), "dirty".into()),
            ("b.ts".into(), "<deleted>".into()),
            ("new.ts".into(), "n1".into())
        ]
        .into()
    );
    assert_eq!(
        memory
            .capture("/p", &["new.ts".into()])
            .unwrap()
            .working_tree,
        [
            ("a.ts".into(), "dirty".into()),
            ("b.ts".into(), "<deleted>".into())
        ]
        .into()
    );
}

#[test]
fn memory_capture_ignores_transient_build_files() {
    let mut project = memory_project();
    project.files.insert("a.ts".into(), "dirty".into());
    let memory = memory_with(project.clone());
    let before = memory.capture("/p", &[]).unwrap();
    let vite = "vitest.config.mts.timestamp-1700000000-abc123.mjs";
    let bun = "apps/.18c767bfb8edfdfd-00000000.bun-build";
    project.files.insert(vite.into(), "v1".into());
    project.files.insert(bun.into(), "b1".into());
    project.untracked = vec![bun.into(), vite.into()];
    memory.set_project("/p", project);
    let during = memory.capture("/p", &[]).unwrap();
    assert_eq!(during, before);
    assert_eq!(
        during.working_tree,
        [("a.ts".into(), "dirty".into())].into()
    );
}

#[test]
fn memory_changed_since_compares_recorded_tree_and_ignores_paths() {
    let mut project = memory_project();
    let memory = memory_with(project.clone());
    let base = memory.capture("/p", &[]).unwrap();
    assert!(base.working_tree.is_empty());
    assert_eq!(memory.changed_since("/p", &base, &[]), Some(vec![]));
    project.files.insert("a.ts".into(), "edited".into());
    memory.set_project("/p", project);
    assert_eq!(
        memory.changed_since("/p", &base, &[]),
        Some(vec!["a.ts".into()])
    );
    assert_eq!(
        memory.changed_since("/p", &base, &["a.ts".into()]),
        Some(vec![])
    );
}

#[test]
fn memory_handles_ancestry_unknown_revisions_and_unavailable_hashes() {
    let mut project = memory_project();
    let memory = memory_with(project.clone());
    let ahead = Baseline {
        sha: "c2".into(),
        source: Some(BaselineSource::Git),
        working_tree: Default::default(),
    };
    assert!(memory.is_ancestor("/p", "c1", "c2"));
    assert!(!memory.is_ancestor("/p", "c2", "c1"));
    assert!(!memory.is_ancestor("/p", "zz", "c2"));
    assert!(memory
        .changed_since(
            "/p",
            &Baseline {
                sha: "zz".into(),
                ..ahead.clone()
            },
            &[]
        )
        .is_none());
    project.files.insert("a.ts".into(), "<unavailable>".into());
    memory.set_project("/p", project);
    assert!(memory.capture("/p", &[]).is_none());
    assert!(memory.changed_since("/p", &ahead, &[]).is_none());
}

#[test]
fn memory_project_without_commits_uses_filesystem_baseline() {
    let project = MemoryProject {
        files: [
            ("x.ts".into(), "h".into()),
            ("vite.config.ts.timestamp-1-a.mjs".into(), "tmp".into()),
        ]
        .into(),
        ..MemoryProject::default()
    };
    let memory = MemoryBaselines::new([("/fs".into(), project)].into());
    assert_eq!(memory.current_sha("/fs"), None);
    let base = memory.capture("/fs", &[]).unwrap();
    assert_eq!(base.sha, "");
    assert_eq!(base.source, Some(BaselineSource::Filesystem));
    assert_eq!(base.working_tree, [("x.ts".into(), "h".into())].into());
}

#[test]
fn memory_missing_root_is_empty_filesystem() {
    let base = MemoryBaselines::default()
        .capture("/anywhere", &[])
        .unwrap();
    assert_eq!(base.sha, "");
    assert_eq!(base.source, Some(BaselineSource::Filesystem));
    assert!(base.working_tree.is_empty());
}
