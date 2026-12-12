"""Plan and run pytest suites using the native tiacore protocol."""

from __future__ import annotations

import hashlib
import os
import subprocess
import sys
from collections import defaultdict
from dataclasses import dataclass, field
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any, Mapping, Sequence

from ._io import atomic_write, json_bytes, read_json
from .git_changes import detect_changes
from .native import PROTOCOL_VERSION, NativeError, NativeProtocol
from .tracer import StaticImports, project_files, project_path
from .verification import junit_report, runner_name, suite_outcomes, verification_target, write_snapshot

CONFIGURATION_INVALIDATORS = (
    "pyproject.toml", "pytest.ini", "setup.cfg", "tox.ini", "uv.lock",
    "requirements*.txt", "poetry.lock", "pdm.lock", "Pipfile", "Pipfile.lock",
    "pylock.toml", "pylock.*.toml",
)

TRACING_ENV = "_TIACORE_PYTEST_TRACE"
PYTHON_FINGERPRINT = f"python-{sys.version_info.major}.{sys.version_info.minor}-pytest"


@dataclass(frozen=True)
class TiaPytestOptions:
    root: str = "."
    test_roots: tuple[str, ...] = ("tests",)
    project: str = "pytest"
    changes: tuple[str, ...] | None = None
    environment_fingerprint: str = PYTHON_FINGERPRINT
    graph_path: str | None = None
    cache_dir: str = ".tia/pytest"
    command: tuple[str, ...] = field(default_factory=lambda: (sys.executable, "-m", "pytest"))
    command_arguments: tuple[str, ...] = ("-q",)
    environment: Mapping[str, str] = field(default_factory=dict)
    force_full: bool = False
    ignore_changes: tuple[str, ...] = ()
    on_unknown_change: str = "full"
    tiacore_binary: str | None = None


@dataclass(frozen=True)
class TiaPytestResult:
    plan: dict[str, Any]
    status: int
    success: bool


def fresh_requested(value: str | None) -> bool:
    return value is not None and value.lower() in {"1", "true", "yes", "on"}


def _graph_path(root: Path, options: TiaPytestOptions) -> Path:
    return (root / (options.graph_path or Path(options.cache_dir) / "graph.json")).resolve()


def _excluded(root: Path, options: TiaPytestOptions, graph: Path) -> tuple[Path, ...]:
    paths = [graph, graph.with_suffix(".state.json")]
    cache = (root / options.cache_dir).resolve()
    if cache != root:
        paths.append(cache)
    return tuple(paths)


def _catalog(files: Sequence[str], project: str) -> list[dict[str, str]]:
    return [
        {"adapter": "pytest", "file": file, "id": f"pytest:{project}:{file}", "project": project}
        for file in sorted(set(files))
    ]


def discover_pytest_suites(options: TiaPytestOptions) -> list[dict[str, str]]:
    root = Path(options.root).resolve()
    excluded = _excluded(root, options, _graph_path(root, options))
    files = set()
    for test_root in options.test_roots:
        directory = (root / test_root).resolve()
        if not directory.is_relative_to(root):
            raise ValueError(f"pytest test root escapes project: {test_root}")
        if not directory.is_dir():
            continue
        for file in project_files(directory, excluded):
            if not (file.match("test_*.py") or file.match("*_test.py")) or not file.is_file():
                continue
            path = project_path(root, file, excluded)
            if path is not None:
                files.add(path.relative_to(root).as_posix())
    return _catalog(list(files), options.project)


def pytest_catalog_fingerprint(root: Path, suites: Sequence[Mapping[str, Any]]) -> str:
    """Hash the catalog so it can be reused in another checkout of the project."""
    catalog = [(suite["id"], suite["file"], suite["adapter"], suite["project"]) for suite in suites]
    return hashlib.sha256(json_bytes(sorted(catalog))).hexdigest()


def _fingerprint(
    root: Path,
    suites: Sequence[Mapping[str, Any]],
    scope: Sequence[str],
    environment: Mapping[str, str],
) -> str:
    return hashlib.sha256(json_bytes([
        pytest_catalog_fingerprint(root, suites), scope,
        environment.get("PYTEST_ADDOPTS"), environment.get("PYTEST_PLUGINS"),
    ])).hexdigest()


def _graph(
    options: TiaPytestOptions,
    suites: Sequence[Mapping[str, Any]],
    fingerprint: str,
    excluded: tuple[Path, ...],
    runtime: Mapping[str, set[str]],
    complete: bool,
) -> dict[str, Any]:
    static = StaticImports(Path(options.root).resolve(), excluded)
    observations = []
    for suite in suites:
        file = suite["file"]
        sources = static.dependencies(file, runtime)
        executed = {dependency for source in sources for dependency in runtime.get(source, ())}
        for source in sources:
            kind, confidence = "import", "exact"
            if source == file:
                kind = "configuration"
            elif source in executed:
                kind, confidence = "executed", "observed"
            observations.append(
                {"confidence": confidence, "kind": kind, "source": source, "suiteId": suite["id"]}
            )
    return {
        "complete": complete,
        "environmentFingerprint": options.environment_fingerprint,
        "fingerprint": fingerprint,
        "invalidators": [
            {"pattern": pattern, "reason": "Python test configuration changed"}
            for pattern in CONFIGURATION_INVALIDATORS
        ],
        "observations": observations,
        "protocolVersion": PROTOCOL_VERSION,
        "suites": list(suites),
    }


def create_pytest_graph(
    options: TiaPytestOptions, suites: Sequence[Mapping[str, Any]],
) -> dict[str, Any]:
    root = Path(options.root).resolve()
    environment = {**os.environ, **options.environment}
    scope = (*options.command, *options.command_arguments)
    return NativeProtocol(root, options.tiacore_binary, environment).canonicalize(
        _graph(
            options, suites, _fingerprint(root, suites, scope, environment),
            _excluded(root, options, _graph_path(root, options)), {}, True,
        ),
    )


class _Run:
    """Shared lifecycle for the subprocess runner and pytest's in-process plugin."""

    def __init__(
        self, options: TiaPytestOptions, suites: list[dict[str, str]], scope: Sequence[str],
    ) -> None:
        self.options = options
        self.suites = suites
        self.root = Path(options.root).resolve()
        self.environment = {**os.environ, **options.environment}
        self.graph_path = _graph_path(self.root, options)
        self.state_path = self.graph_path.with_suffix(".state.json")
        self.excluded = _excluded(self.root, options, self.graph_path)
        self.target = verification_target(self.environment)
        if self.target is not None and self.target.directory != self.root:
            self.excluded += (self.target.directory,)
        self.native = NativeProtocol(self.root, options.tiacore_binary, self.environment)
        self.fingerprint = _fingerprint(self.root, suites, scope, self.environment)
        graph = read_json(self.graph_path)
        self.graph = graph if isinstance(graph, dict) else None
        state = read_json(self.state_path)
        self.previous = None
        if self.graph is not None and isinstance(state, dict) and state.get("graph") == self._digest(graph):
            baseline = state.get("baseline")
            if isinstance(baseline, dict):
                self.previous = baseline
        self.baseline, automatic = detect_changes(self.root, self.previous, self.excluded)
        changes = automatic if options.changes is None else options.changes
        policy = {
            "forceFull": options.force_full or fresh_requested(self.environment.get("TIA_FRESH"))
            or (self.graph is not None and changes is None),
            "ignoreChanges": options.ignore_changes,
            "onUnknownChange": options.on_unknown_change,
        }
        arguments = dict(
            catalog=suites, changes=changes or (), fingerprint=self.fingerprint,
            environment_fingerprint=options.environment_fingerprint, policy=policy,
        )
        try:
            self.plan = self.native.plan(**arguments, graph=self.graph)
        except NativeError:
            if self.graph is None:
                raise
            # Some malformed wire documents are rejected before planning.
            # Confirm the cache is invalid through Rust before retrying cold.
            try:
                self.native.canonicalize(self.graph)
            except NativeError:
                self.graph = None
            else:
                raise
            self.plan = self.native.plan(**arguments)
        selected = set(self.plan["selected"])
        self.executed = [suite for suite in suites if suite["id"] in selected]

    @staticmethod
    def _digest(graph: dict[str, Any]) -> str:
        return hashlib.sha256(json_bytes(graph)).hexdigest()

    def finish(
        self,
        status: int,
        runtime: Mapping[str, set[str]],
        outcomes: Mapping[str, str],
        *,
        collect_only: bool = False,
    ) -> None:
        if collect_only or (status != 0 and self.target is None):
            return
        if not self.executed and self.graph is not None and self.plan["mode"] == "skip":
            graph = self.graph
        else:
            sources: dict[str, set[str]] = defaultdict(set)
            for file, dependencies in runtime.items():
                sources[file].update(dependencies)
            if self.graph is not None and self.plan["mode"] == "selective":
                suite_files = {suite["id"]: suite["file"] for suite in self.suites}
                for edge in self.graph["observations"]:
                    if edge["kind"] == "executed" and edge["suiteId"] in suite_files:
                        file = suite_files[edge["suiteId"]]
                        sources[file].add(edge["source"])
            graph = self.native.canonicalize(_graph(
                self.options, self.suites, self.fingerprint, self.excluded, sources,
                all(outcomes.get(suite["id"]) in {"passed", "failed"} for suite in self.executed),
            ))
        if self.target is not None:
            write_snapshot(
                self.target, runner=runner_name("pytest", self.root, self.graph_path),
                plan=self.plan, graph=graph, outcomes=outcomes, success=status == 0,
            )
        if status == 0 and graph["complete"]:
            baseline = self.baseline
            if self.options.changes is not None and len(self.executed) != len(self.suites):
                # Explicit inputs can omit edits. Leave those visible to the next automatic run.
                baseline = self.previous
            atomic_write(self.graph_path, json_bytes(graph))
            atomic_write(self.state_path, json_bytes({"baseline": baseline, "graph": self._digest(graph)}))


class TiaPytestRunner:
    def __init__(self, options: TiaPytestOptions) -> None:
        self.options = options

    def run(self, *, stdout=None) -> TiaPytestResult:
        options = self.options
        run = _Run(options, discover_pytest_suites(options), (*options.command, *options.command_arguments))
        status = 0
        outcomes: dict[str, str] = {}
        runtime: dict[str, set[str]] = {}
        collect_only = False
        if run.executed:
            with TemporaryDirectory(prefix="tiacore-pytest-") as directory, junit_report(run.target is not None) as report:
                events = Path(directory) / "events.json"
                request = Path(directory) / "trace.json"
                files = {suite["file"]: suite["id"] for suite in run.executed}
                request.write_bytes(json_bytes({
                    "root": str(run.root), "excluded": list(map(str, run.excluded)),
                    "output": str(events), "files": list(files),
                }))
                environment = run.environment.copy()
                environment[TRACING_ENV] = str(request)
                # pytest reads its plugin options from the environment. Other
                # commands still receive the same arguments as the old runner.
                addopts = "-p no:tiacore -p tiacore.pytest_plugin"
                environment["PYTEST_ADDOPTS"] = f"{environment.get('PYTEST_ADDOPTS', '')} {addopts}"
                sdk = str(Path(__file__).resolve().parents[1])
                environment["PYTHONPATH"] = os.pathsep.join(
                    filter(None, (sdk, environment.get("PYTHONPATH"))),
                )
                status = subprocess.run(
                    [*options.command, *options.command_arguments, *report.arguments, *files],
                    cwd=run.root, env=environment, stdout=stdout, check=False,
                ).returncode
                traces = read_json(events)
                if traces is None:
                    outcomes = suite_outcomes(run.executed, status, report.path)
                else:
                    for file, sources in traces["files"].items():
                        runtime[file] = set(sources)
                    outcomes = {
                        files[file]: outcome for file, outcome in traces["outcomes"].items()
                        if file in files
                    }
                    collect_only = traces["collectOnly"]
                    if report.path is not None and status == 1:
                        # Preserve conservative JUnit handling for failures
                        # outside a traced item's setup/call/teardown.
                        xml = suite_outcomes(run.executed, status, report.path)
                        if "failed" not in outcomes.values():
                            outcomes.update(xml)
        run.finish(status, runtime, outcomes, collect_only=collect_only)
        return TiaPytestResult(run.plan, status, status == 0)


def tia(options: TiaPytestOptions | None = None, **values: Any) -> TiaPytestRunner:
    if options is not None and values:
        raise TypeError("pass TiaPytestOptions or keyword options, not both")
    return TiaPytestRunner(options or TiaPytestOptions(**values))
