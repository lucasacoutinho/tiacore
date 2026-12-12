"""File-level runtime observations and static Python import discovery."""

from __future__ import annotations

import ast
import os
import sys
from collections import defaultdict
from contextlib import ExitStack, contextmanager
from importlib import import_module
from importlib.util import resolve_name
from pathlib import Path
from types import CodeType, FrameType, ModuleType
from typing import Iterator, Mapping

EXCLUDED_DIRECTORIES = {
    ".git", ".hg", ".mypy_cache", ".pytest_cache", ".ruff_cache", ".tia",
    ".tox", ".venv", "__pycache__", "build", "dist", "node_modules",
}
_IMPORT_CODE = import_module.__code__


def project_path(root: Path, path: Path, excluded: tuple[Path, ...] = ()) -> Path | None:
    path = root / path
    try:
        lexical = path.relative_to(root)
        resolved = path.resolve()
        relative = resolved.relative_to(root)
    except (ValueError, OSError, RuntimeError):
        return None
    if EXCLUDED_DIRECTORIES.intersection((*lexical.parts, *relative.parts)):
        return None
    if any(path.is_relative_to(entry) or resolved.is_relative_to(entry) for entry in excluded):
        return None
    return resolved


def project_files(root: Path, excluded: tuple[Path, ...] = ()) -> Iterator[Path]:
    def reraise(error: OSError) -> None:
        raise error

    for directory, subdirectories, files in os.walk(root, onerror=reraise):
        path = Path(directory)
        subdirectories[:] = [
            name for name in subdirectories
            if name not in EXCLUDED_DIRECTORIES and path / name not in excluded
        ]
        for name in files:
            file = path / name
            if name not in EXCLUDED_DIRECTORIES and file not in excluded:
                yield file


class DynamicTracer:
    """Record project Python files during a test, including fixture execution."""

    def __init__(
        self, root: Path | str, mode: str = "auto", *, excluded: tuple[Path, ...] = (),
    ) -> None:
        if mode not in {"auto", "monitoring", "settrace"}:
            raise ValueError(f"Unknown tracing mode: {mode}")
        self.root = Path(root).resolve()
        self.mode = mode
        self.excluded = excluded
        self.files: set[str] = set()
        self.module_imports: dict[str, set[str]] = defaultdict(set)
        self._paths: dict[str, str | None] = {}
        self._cleanup: ExitStack | None = None

    def _relative(self, filename: str) -> str | None:
        if filename not in self._paths:
            path = None if filename.startswith("<") else project_path(
                self.root, Path(filename), self.excluded,
            )
            self._paths[filename] = path.relative_to(self.root).as_posix() if path else None
        return self._paths[filename]

    def _record(self, filename: str) -> str | None:
        relative = self._relative(filename)
        if relative is not None:
            self.files.add(relative)
        return relative

    def _record_module_import(self, frame: FrameType | None, source: str) -> None:
        # A module's initialization can run once and be reused by many tests.
        # Keep its imports with that module for consumers that hit the cache.
        while frame is not None:
            if frame.f_code.co_name == "<module>":
                owner = self._relative(frame.f_code.co_filename)
                if owner is not None:
                    if owner != source:
                        self.module_imports[owner].add(source)
                    return
            frame = frame.f_back

    def _cached_import(self, frame: FrameType) -> None:
        # A cache hit executes no module code. The import request still depends
        # on the loaded module and its enclosing packages.
        name = frame.f_locals.get("name")
        package = frame.f_locals.get("package")
        if not isinstance(name, str):
            return
        try:
            name = resolve_name(name, package) if name.startswith(".") else name
        except (ImportError, TypeError, AttributeError):
            return
        while name:
            module = sys.modules.get(name)
            filename = vars(module).get("__file__") if isinstance(module, ModuleType) else None
            if isinstance(filename, str) and (source := self._record(filename)) is not None:
                self._record_module_import(frame.f_back, source)
            name = name.rpartition(".")[0]

    @contextmanager
    def _monitoring(self, tool_id: int) -> Iterator[None]:
        monitor = sys.monitoring
        start = monitor.events.PY_START
        resume = monitor.events.PY_RESUME
        disabled: dict[int, CodeType] = {}
        def on_start(code: CodeType, offset: int) -> object:
            if code is _IMPORT_CODE:
                self._cached_import(sys._getframe(1))
                return None
            source = self._record(code.co_filename)
            if code.co_name == "<module>" and source is not None:
                self._record_module_import(sys._getframe(1).f_back, source)
            disabled[id(code)] = code
            return monitor.DISABLE

        try:
            monitor.register_callback(tool_id, start, on_start)
            monitor.register_callback(tool_id, resume, on_start)
            monitor.set_events(tool_id, start | resume)
            yield
        finally:
            try:
                monitor.set_events(tool_id, 0)
                monitor.register_callback(tool_id, start, None)
                monitor.register_callback(tool_id, resume, None)
                # Returning DISABLE survives tool-ID reuse on CPython 3.12.
                # Re-enable only our code-local sites, avoiding restart_events()
                # which would also re-enable other tools' disabled sites.
                for code in disabled.values():
                    monitor.set_local_events(tool_id, code, start | resume)
                    monitor.set_local_events(tool_id, code, 0)
            finally:
                monitor.free_tool_id(tool_id)

    @contextmanager
    def _settrace(self) -> Iterator[None]:
        previous = sys.gettrace()
        def trace(frame: FrameType, event: str, arg: object):
            if event == "call":
                source = self._record(frame.f_code.co_filename)
                if frame.f_code is _IMPORT_CODE:
                    self._cached_import(frame)
                elif frame.f_code.co_name == "<module>" and source is not None:
                    self._record_module_import(frame.f_back, source)
            if previous is not None:
                return previous(frame, event, arg)
            return None

        sys.settrace(trace)
        try:
            yield
        finally:
            sys.settrace(previous)

    def _backend(self):
        if self.mode != "settrace" and hasattr(sys, "monitoring"):
            # Prefer the two IDs without a designated role.
            for tool_id in (3, 4, 0, 1, 2, 5):
                try:
                    sys.monitoring.use_tool_id(tool_id, "tiacore")
                except ValueError:
                    continue
                return self._monitoring(tool_id)
        if self.mode == "monitoring":
            raise RuntimeError("No sys.monitoring tool ID is available")
        return self._settrace()

    def __enter__(self) -> DynamicTracer:
        if self._cleanup is not None:
            raise RuntimeError("DynamicTracer is already active")
        self.files.clear()
        self.module_imports.clear()
        self._paths.clear()
        with ExitStack() as cleanup:
            cleanup.enter_context(self._backend())
            self._cleanup = cleanup.pop_all()
        return self

    def __exit__(self, *exception) -> bool:
        cleanup, self._cleanup = self._cleanup, None
        return cleanup.__exit__(*exception)


def _module_paths(root: Path, path: Path) -> Iterator[tuple[str, ...]]:
    parts = path.relative_to(root).with_suffix("").parts
    yield parts
    if parts[0] == "src" and len(parts) > 1:
        yield parts[1:]


def _imports(root: Path, path: Path) -> set[str]:
    try:
        tree = ast.parse(path.read_bytes(), filename=str(path))
    except (OSError, SyntaxError, ValueError, RecursionError):
        return set()

    packages = [parts[:-1] for parts in _module_paths(root, path)]
    modules: set[str] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            modules.update(alias.name for alias in node.names)
        elif isinstance(node, ast.ImportFrom):
            parents = node.level - 1
            bases = [()] if not node.level else [
                package[:len(package) - parents] for package in packages if parents < len(package)
            ]
            tail = tuple(node.module.split(".")) if node.module else ()
            for base in bases:
                prefix = (*base, *tail)
                if prefix:
                    modules.add(".".join(prefix))
                modules.update(
                    ".".join((*prefix, alias.name)) for alias in node.names if alias.name != "*"
                )
    return modules


class StaticImports:
    """Resolve imports, package initializers and pytest conftests within a project."""

    def __init__(self, root: Path, excluded: tuple[Path, ...] = ()) -> None:
        self.root = root
        self.excluded = excluded
        self.modules: dict[str, set[Path]] = defaultdict(set)
        self.imports: dict[Path, set[Path]] = {}
        for candidate in project_files(root, excluded):
            if candidate.suffix not in {".py", ".pyw"}:
                continue
            path = project_path(root, candidate, excluded)
            if path is None or not path.is_file():
                continue
            for parts in _module_paths(root, path):
                name = ".".join(parts[:-1] if parts[-1] == "__init__" else parts)
                if name:
                    self.modules[name].add(path)

    def _parents(self, path: Path, filename: str, *, contiguous: bool = False) -> Iterator[Path]:
        for parent in path.parents:
            if not parent.is_relative_to(self.root):
                break
            target = project_path(self.root, parent / filename, self.excluded)
            if target is not None and target.is_file():
                yield target
            elif contiguous:
                break

    def _dependencies(self, path: Path) -> set[Path]:
        if path not in self.imports:
            dependencies = set(self._parents(path, "__init__.py", contiguous=True))
            for name in _imports(self.root, path):
                while name:
                    dependencies.update(self.modules.get(name, ()))
                    name = name.rpartition(".")[0]
            self.imports[path] = dependencies
        return self.imports[path]

    def dependencies(self, file: str, runtime: Mapping[str, set[str]] | None = None) -> set[str]:
        test = self.root / file
        pending = [test, *self._parents(test, "conftest.py")]
        runtime = runtime or {}
        visited: set[str] = set()
        while pending:
            path = pending.pop()
            source = path.relative_to(self.root).as_posix()
            if source not in visited:
                visited.add(source)
                pending.extend(self._dependencies(path))
                pending.extend(self.root / dependency for dependency in runtime.get(source, ()))
        return visited
