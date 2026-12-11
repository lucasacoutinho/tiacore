"""pytest entry point and subprocess trace collection."""

from __future__ import annotations

import os
from collections import defaultdict
from contextlib import contextmanager
from dataclasses import dataclass, field
from pathlib import Path

from ._io import atomic_write, json_bytes, read_json
from .native import NativeError
from .pytest_adapter import TRACING_ENV, TiaPytestOptions, _Run, _catalog, _excluded, _graph_path
from .tracer import DynamicTracer, project_path


def _hook(**options):
    # pytest's pluggy marker is a function attribute. Keeping it here allows
    # importing and exercising the hooks without installing pytest.
    def mark(function):
        function.pytest_impl = options
        return function

    return mark


def _usage_error(error):
    try:
        from pytest import UsageError
    except ImportError:
        return RuntimeError(f"tiacore: {error}")
    return UsageError(f"tiacore: {error}")


@dataclass
class _TraceSession:
    root: Path
    excluded: tuple[Path, ...]
    options: TiaPytestOptions | None = None
    output: Path | None = None
    allowed: set[str] | None = None
    run: _Run | None = None
    files: dict[str, set[str]] = field(default_factory=lambda: defaultdict(set))
    item_reports: dict[str, dict[str, str]] = field(default_factory=lambda: defaultdict(dict))
    item_files: dict[str, str] = field(default_factory=dict)
    fixtures: dict[int, set[str]] = field(default_factory=dict)

    def file(self, node) -> str | None:
        path = getattr(node, "path", None)
        if path is None:
            return None
        source = project_path(self.root, Path(path), self.excluded)
        return source.relative_to(self.root).as_posix() if source is not None else None

    @contextmanager
    def trace(self):
        with DynamicTracer(self.root, excluded=self.excluded) as trace:
            yield trace
        for file, sources in trace.module_imports.items():
            self.files[file].update(sources)

    def outcomes(self) -> dict[str, str]:
        by_file: dict[str, set[str]] = defaultdict(set)
        for nodeid, reports in self.item_reports.items():
            states = by_file[self.item_files[nodeid]]
            if "failed" in reports.values():
                states.add("failed")
            elif reports.get("teardown") == "passed":
                # Skipped items are non-failures in the protocol's file-level outcome.
                states.add("passed")
            else:
                states.add("unknown")
        return {
            file: next(outcome for outcome in ("failed", "unknown", "passed") if outcome in states)
            for file, states in by_file.items()
        }


def pytest_addoption(parser):
    group = parser.getgroup("tiacore")
    group.addoption("--tia", action="store_true", help="run test files selected by tiacore")
    group.addoption("--tia-fresh", action="store_true", help="run all collected tests with tiacore")
    group.addoption("--tia-cache-dir", default=".tia/pytest", help="directory for tiacore pytest state")
    group.addoption("--tia-binary", help="path to the native tiacore CLI")


def _configure(config, getoption):
    request = os.environ.get(TRACING_ENV)
    if request:
        trace = read_json(Path(request))
        if not isinstance(trace, dict):
            raise _usage_error("cannot read the subprocess trace request")
        config._tiacore_trace = _TraceSession(
            Path(trace["root"]), tuple(map(Path, trace["excluded"])),
            output=Path(trace["output"]), allowed=set(trace["files"]),
        )
    elif getoption("tia") or getoption("tia_fresh"):
        root = Path(config.rootpath).resolve()
        options = TiaPytestOptions(
            root=str(root), cache_dir=getoption("tia_cache_dir") or ".tia/pytest",
            tiacore_binary=getoption("tia_binary"), force_full=bool(getoption("tia_fresh")),
        )
        config._tiacore_trace = _TraceSession(
            root, _excluded(root, options, _graph_path(root, options)), options=options,
        )


@_hook(hookwrapper=True, tryfirst=True)
def pytest_load_initial_conftests(early_config):
    _configure(early_config, lambda name: getattr(early_config.known_args_namespace, name, None))
    state = getattr(early_config, "_tiacore_trace", None)
    if state is None:
        yield
        return
    with state.trace():
        yield


def pytest_configure(config):
    if not hasattr(config, "_tiacore_trace"):
        _configure(config, config.getoption)


@_hook(hookwrapper=True, tryfirst=True)
def pytest_make_collect_report(collector):
    state = getattr(collector.config, "_tiacore_trace", None)
    path = getattr(collector, "path", None)
    parent_path = getattr(getattr(collector, "parent", None), "path", None)
    file = state.file(collector) if state is not None and path != parent_path else None
    if file is None or not file.endswith(".py"):
        yield
        return
    with state.trace() as trace:
        yield
    state.files[file].update(trace.files)


@_hook(trylast=True)
def pytest_collection_modifyitems(session, config, items):
    state = getattr(config, "_tiacore_trace", None)
    if state is None:
        return
    files = {item.nodeid: state.file(item) for item in items}
    if state.options is not None:
        try:
            state.run = _Run(
                state.options,
                _catalog([file for file in files.values() if file is not None], state.options.project),
                sorted(nodeid for nodeid, file in files.items() if file is not None),
            )
        except (NativeError, OSError, ValueError) as error:
            raise _usage_error(error) from error
        state.allowed = {suite["file"] for suite in state.run.executed}
    selected, deselected = [], []
    for item in items:
        file = files[item.nodeid]
        if file in state.allowed or (file is None and state.output is None):
            selected.append(item)
            if file is not None:
                state.item_files[item.nodeid] = file
        else:
            deselected.append(item)
    items[:] = selected
    if deselected:
        config.hook.pytest_deselected(items=deselected)


@_hook(hookwrapper=True, tryfirst=True)
def pytest_runtest_protocol(item, nextitem):
    state = getattr(item.config, "_tiacore_trace", None)
    file = state.item_files.get(item.nodeid) if state is not None else None
    if file is None:
        yield
        return
    with state.trace() as trace:
        yield
    state.files[file].update(trace.files)

    # A cached session/module fixture's setup runs only for its first consumer.
    # Attribute the observed setup to every item that uses that definition.
    fixtureinfo = getattr(item, "_fixtureinfo", None)
    if fixtureinfo is not None:
        for name in item.fixturenames:
            definitions = fixtureinfo.name2fixturedefs.get(name, ())
            if definitions:
                state.files[file].update(state.fixtures.get(id(definitions[-1]), ()))


@_hook(hookwrapper=True, tryfirst=True)
def pytest_fixture_setup(fixturedef, request):
    state = getattr(request.config, "_tiacore_trace", None)
    if state is None or fixturedef.scope == "function":
        yield
        return
    with state.trace() as trace:
        yield
    state.fixtures.setdefault(id(fixturedef), set()).update(trace.files)


@_hook(hookwrapper=True)
def pytest_runtest_makereport(item, call):
    result = yield
    state = getattr(item.config, "_tiacore_trace", None)
    if state is not None and item.nodeid in state.item_files:
        report = result.get_result()
        state.item_reports[item.nodeid][report.when] = report.outcome


def pytest_sessionfinish(session, exitstatus):
    config = session.config
    state = getattr(config, "_tiacore_trace", None)
    if state is None:
        return
    collect_only = config.getoption("collectonly", default=False)
    outcomes = state.outcomes()
    try:
        if state.output is not None:
            atomic_write(state.output, json_bytes({
                "files": {file: sorted(sources) for file, sources in state.files.items()},
                "outcomes": outcomes,
                "collectOnly": collect_only,
            }))
        elif state.run is not None:
            skipped = exitstatus == 5 and state.run.plan["mode"] == "skip"
            status = 0 if skipped else exitstatus
            state.run.finish(
                status, state.files,
                {
                    suite["id"]: outcomes[suite["file"]] for suite in state.run.executed
                    if suite["file"] in outcomes
                },
                collect_only=collect_only,
            )
            if skipped:
                session.exitstatus = 0
    except (NativeError, OSError, ValueError) as error:
        raise _usage_error(error) from error
