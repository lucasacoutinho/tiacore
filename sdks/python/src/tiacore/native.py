"""Access the tiacore CLI's JSON protocol."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any, Mapping, Sequence

PROTOCOL_VERSION = 1


class NativeError(RuntimeError):
    """The tiacore command could not be resolved or completed."""


def resolve_binary(
    root: Path,
    tiacore_binary: str | None = None,
    environment: Mapping[str, str] = os.environ,
) -> tuple[str, ...]:
    override = tiacore_binary or environment.get("TIACORE_BIN")
    search_path = environment.get("PATH", os.defpath)
    if override:
        path = Path(override).expanduser()
        executable = shutil.which(str(path.resolve()), path=search_path)
        if executable is None and not path.is_absolute():
            executable = shutil.which(str(root / path), path=search_path)
        if executable is None and Path(override).name == override:
            executable = shutil.which(override, path=search_path)
        if executable:
            return (str(Path(executable).resolve()),)
        raise NativeError(f"Cannot execute tiacore binary {override!r}. Set TIACORE_BIN to its path.")

    package = Path(__file__).resolve().parent
    roots = dict.fromkeys((root, *root.parents, *package.parents))
    names = ("tiacore.exe", "tiacore") if os.name == "nt" else ("tiacore", "tiacore.exe")
    for directory in roots:
        for location in ("native/bin", "target/release", "target/debug"):
            for name in names:
                executable = shutil.which(str(directory / location / name), path=search_path)
                if executable:
                    return (executable,)

    executable = shutil.which("tiacore", path=search_path)
    if executable:
        return (str(Path(executable).resolve()),)

    node = shutil.which("node", path=search_path)
    if node:
        for directory in roots:
            entry = directory / "dist/entries/cli.js"
            if entry.is_file():
                return (node, str(entry))

    raise NativeError(
        "Cannot find tiacore. Install the tiacore CLI, set TIACORE_BIN or --tiacore-bin, "
        "or run 'cargo build --release -p tiacore-cli' in the tiacore checkout."
    )


class NativeProtocol:
    def __init__(
        self,
        root: Path,
        tiacore_binary: str | None = None,
        environment: Mapping[str, str] = os.environ,
    ) -> None:
        self.root = root.resolve()
        self.environment = environment
        self.command = resolve_binary(self.root, tiacore_binary, environment)

    def _run(self, action: str, arguments: Sequence[str], **documents: Any) -> dict[str, Any]:
        with TemporaryDirectory(prefix="tiacore-protocol-") as directory:
            command = [*self.command, "protocol", action, *arguments]
            for name, document in documents.items():
                if document is not None:
                    path = Path(directory) / f"{name}.json"
                    path.write_text(json.dumps(document), encoding="utf-8")
                    command.extend((f"--{name}", str(path)))
            try:
                result = subprocess.run(
                    command, cwd=self.root, env=self.environment,
                    capture_output=True, encoding="utf-8", check=False,
                )
            except OSError as error:
                raise NativeError(f"Cannot run {self.command[0]}: {error}") from error
        if result.returncode:
            detail = result.stderr.strip() or result.stdout.strip()
            raise NativeError(f"tiacore protocol {action} exited {result.returncode}: {detail}")
        try:
            value = json.loads(result.stdout)
        except ValueError as error:
            raise NativeError(f"tiacore protocol {action} returned invalid JSON") from error
        if not isinstance(value, dict):
            raise NativeError(f"tiacore protocol {action} returned a non-object")
        return value

    def plan(
        self,
        *,
        catalog: Sequence[Mapping[str, Any]],
        changes: Sequence[str],
        fingerprint: str,
        environment_fingerprint: str,
        graph: Mapping[str, Any] | None = None,
        policy: Mapping[str, Any] | None = None,
    ) -> dict[str, Any]:
        return self._run(
            "plan",
            ("--fingerprint", fingerprint, "--environment-fingerprint", environment_fingerprint),
            catalog=catalog, changes=changes, graph=graph, policy=policy,
        )

    def canonicalize(self, graph: Mapping[str, Any]) -> dict[str, Any]:
        return self._run("canonicalize", (), graph=graph)
