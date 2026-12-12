"""Capture a successful run's Git or filesystem baseline."""

from __future__ import annotations

import hashlib
import os
import subprocess
from pathlib import Path
from typing import Any

from .tracer import EXCLUDED_DIRECTORIES, project_files

Snapshot = dict[str, Any]


def _git(root: Path, *arguments: str) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        ["git", *arguments], cwd=root, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        check=False,
    )


def _git_output(root: Path, *arguments: str) -> bytes:
    result = _git(root, *arguments)
    if result.returncode:
        raise ValueError(f"git {arguments[0]} failed: {os.fsdecode(result.stderr).strip()}")
    return result.stdout


def _hash(path: Path) -> str | None:
    try:
        if path.is_symlink():
            return "link:" + hashlib.sha256(os.fsencode(os.readlink(path))).hexdigest()
        digest = hashlib.sha256()
        with path.open("rb") as stream:
            for block in iter(lambda: stream.read(65536), b""):
                digest.update(block)
        return digest.hexdigest()
    except (FileNotFoundError, IsADirectoryError, NotADirectoryError):
        return None


def _included(root: Path, file: str, excluded: tuple[Path, ...]) -> bool:
    relative = Path(file)
    return (
        file != ""
        and not EXCLUDED_DIRECTORIES.intersection(relative.parts)
        and not any((root / relative).is_relative_to(path) for path in excluded)
    )


def _git_snapshot(root: Path, excluded: tuple[Path, ...]) -> Snapshot | None:
    try:
        head = _git(root, "rev-parse", "--verify", "HEAD")
    except FileNotFoundError:
        return None
    if head.returncode:
        return None

    prefix = os.fsdecode(_git_output(root, "rev-parse", "--show-prefix")).rstrip("\n")
    status = _git_output(
        root, "status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames", "--", ".",
    )
    dirty = {}
    for line in status.split(b"\0"):
        file = os.fsdecode(line[3:]).removeprefix(prefix)
        if _included(root, file, excluded):
            dirty[file] = _hash(root / file)
    return {"head": head.stdout.strip().decode("ascii"), "dirty": dirty}


def _blob(root: Path, head: str, file: str) -> str | None:
    entry = _git(root, "--literal-pathspecs", "ls-tree", "-z", head, "--", file)
    if entry.returncode or not entry.stdout:
        return None
    mode, kind, oid = entry.stdout.split(b"\t", 1)[0].split()
    if kind != b"blob":
        return None
    contents = _git_output(root, "cat-file", "blob", oid.decode("ascii"))
    marker = "link:" if mode == b"120000" else ""
    return marker + hashlib.sha256(contents).hexdigest()


def _git_changes(
    root: Path, previous: Snapshot, current: Snapshot, excluded: tuple[Path, ...],
) -> set[str] | None:
    before, after = previous["head"], current["head"]
    if not isinstance(before, str) or len(before) not in (40, 64):
        return None
    try:
        int(before, 16)
    except ValueError:
        return None
    old_dirty, new_dirty = previous.get("dirty"), current["dirty"]
    if not isinstance(old_dirty, dict):
        return None

    diff = set()
    if before != after:
        result = _git(root, "diff", "--name-only", "--relative", "--no-renames", "-z", before, after, "--", ".")
        if result.returncode:
            # The baseline commit may have been pruned after a checkout or rebase.
            return None
        diff.update(os.fsdecode(file) for file in result.stdout.split(b"\0") if file)

    dirty = old_dirty.keys() | new_dirty.keys()
    changes = diff - dirty
    for file in dirty:
        if not _included(root, file, excluded):
            continue
        old_hash = old_dirty[file] if file in old_dirty else _blob(root, before, file)
        new_hash = new_dirty[file] if file in new_dirty else _blob(root, after, file)
        if old_hash != new_hash:
            changes.add(file)
    return {file for file in changes if _included(root, file, excluded)}


def detect_changes(
    root: Path, previous: Snapshot | None, excluded: tuple[Path, ...] = (),
) -> tuple[Snapshot, tuple[str, ...] | None]:
    """Return the current baseline and changes, or None when no comparison is possible."""
    current = _git_snapshot(root, excluded)
    if current is not None:
        files = _git_changes(root, previous, current, excluded) if previous and "head" in previous else None
    else:
        hashes = {
            path.relative_to(root).as_posix(): _hash(path)
            for path in project_files(root, excluded)
            if path.is_file() or path.is_symlink()
        }
        current = {"files": hashes}
        old = previous.get("files") if previous else None
        files = (
            {file for file in old.keys() | hashes.keys() if old.get(file) != hashes.get(file)}
            if isinstance(old, dict) else None
        )
    return current, tuple(sorted(files)) if files is not None else None
