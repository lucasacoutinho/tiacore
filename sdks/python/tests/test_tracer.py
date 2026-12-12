from __future__ import annotations

import importlib
import sys
import tempfile
import unittest
from contextlib import contextmanager
from pathlib import Path
from unittest.mock import patch

from support import SRC
from tiacore.tracer import DynamicTracer, StaticImports

HAS_MONITORING = hasattr(sys, "monitoring")


class TracerTests(unittest.TestCase):
    def setUp(self) -> None:
        project = tempfile.TemporaryDirectory()
        self.addCleanup(project.cleanup)
        self.home = Path(project.name)
        self.root = self.home / "project"
        self.root.mkdir()

    def write(self, file, source):
        path = self.root / file
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(source, encoding="utf-8")
        return path

    def function(self, file):
        namespace = {}
        exec(compile("def run(): return 1", str(file), "exec"), namespace)
        return namespace["run"]

    @contextmanager
    def importable(self, *names):
        try:
            with patch.object(sys, "path", [str(self.root), *sys.path]):
                yield
        finally:
            for name in names:
                sys.modules.pop(name, None)

    def test_runtime_import_missed_by_ast_and_cached_import(self):
        source = "from importlib import import_module\ndef task(): return import_module('tia_lazy')\n"
        file = self.write("test_load.py", source)
        self.write("tia_lazy.py", "VALUE = 42\n")
        self.assertEqual(StaticImports(self.root).dependencies("test_load.py"), {"test_load.py"})
        namespace = {}
        exec(compile(source, str(file), "exec"), namespace)
        with self.importable("tia_lazy"):
            modes = ("monitoring", "settrace") if HAS_MONITORING else ("settrace",)
            for mode in modes:
                with self.subTest(mode=mode):
                    sys.modules.pop("tia_lazy", None)
                    for _ in range(2):
                        with DynamicTracer(self.root, mode) as trace:
                            self.assertEqual(namespace["task"]().VALUE, 42)
                        self.assertEqual(trace.files, {"test_load.py", "tia_lazy.py"})

    def test_static_src_layout_relative_imports_and_unexecuted_branches(self):
        self.write("src/demo/__init__.py", "from . import helpers\n")
        self.write("src/demo/helpers.py", "from .nested.other import value\n")
        self.write("src/demo/nested/__init__.py", "")
        self.write("src/demo/nested/other.py", "value = 1\n")
        self.write("src/demo/broken.py", "def (")
        self.write(".venv/forbidden.py", "value = 1\n")
        self.write("tests/__init__.py", "")
        self.write("tests/conftest.py", "import demo.broken\n")
        self.write("tests/test_example.py", "if False:\n    import demo.helpers\nimport forbidden\n")
        self.assertEqual(StaticImports(self.root).dependencies("tests/test_example.py"), {
            "tests/test_example.py", "tests/conftest.py", "tests/__init__.py",
            "src/demo/__init__.py", "src/demo/helpers.py", "src/demo/nested/__init__.py",
            "src/demo/nested/other.py", "src/demo/broken.py",
        })

    def test_excludes_external_and_ignored_code_in_both_backends(self):
        local = self.function(self.root / "local.py")
        external = self.function(self.home / "external.py")
        ignored = self.function(self.root / ".venv/ignored.py")
        for mode in ("auto", "settrace"):
            with self.subTest(mode=mode), DynamicTracer(self.root, mode) as trace:
                local()
                external()
                ignored()
                self.assertEqual(trace.files, {"local.py"})

    def test_settrace_restores_and_calls_previous_trace_on_exception(self):
        original = sys.gettrace()
        seen = []

        def previous(frame, event, arg):
            if event == "call" and frame.f_code is local.__code__:
                seen.append(event)
            return None

        local = self.function(self.root / "local.py")
        sys.settrace(previous)
        try:
            with self.assertRaisesRegex(RuntimeError, "test exception"):
                with DynamicTracer(self.root, "settrace") as trace:
                    local()
                    raise RuntimeError("test exception")
            self.assertIs(sys.gettrace(), previous)
            self.assertEqual(trace.files, {"local.py"})
            self.assertEqual(seen, ["call"])
        finally:
            sys.settrace(original)

    @unittest.skipUnless(HAS_MONITORING, "requires sys.monitoring (Python 3.12+)")
    def test_monitoring_disables_hot_code_once_and_resets_own_tool(self):
        monitor = sys.monitoring
        before = [monitor.get_tool(tool) for tool in range(6)]
        path = self.root / "hot.py"
        hot = self.function(path)
        trace = DynamicTracer(self.root, "monitoring")
        seen = []
        record = trace._record

        def counted(filename):
            if filename == str(path):
                seen.append(filename)
            record(filename)

        with patch.object(trace, "_record", counted):
            for count in (1, 2):
                with self.assertRaisesRegex(RuntimeError, "cleanup"):
                    with trace:
                        active = [monitor.get_tool(tool) for tool in range(6)]
                        self.assertEqual(active.count("tiacore"), 1)
                        tool = active.index("tiacore")
                        for _ in range(100):
                            hot()
                        raise RuntimeError("cleanup")
                self.assertEqual(len(seen), count)
                self.assertEqual(trace.files, {"hot.py"})
                self.assertEqual([monitor.get_tool(tool) for tool in range(6)], before)
                self.assertEqual(monitor.get_events(tool), 0)

    @unittest.skipUnless(HAS_MONITORING, "requires sys.monitoring (Python 3.12+)")
    def test_monitoring_does_not_restart_another_tools_disabled_sites(self):
        monitor = sys.monitoring
        tool = next(tool for tool in range(6) if monitor.get_tool(tool) is None)
        monitor.use_tool_id(tool, "other")
        hot = self.function(self.root / "hot.py")
        events = []

        def callback(code, offset):
            if code is hot.__code__:
                events.append(offset)
                return monitor.DISABLE

        event = monitor.events.PY_START
        try:
            monitor.register_callback(tool, event, callback)
            monitor.set_events(tool, event)
            hot()
            with DynamicTracer(self.root, "monitoring") as trace:
                hot()
            hot()
            self.assertEqual(len(events), 1)
            self.assertEqual(trace.files, {"hot.py"})
            self.assertEqual(monitor.get_tool(tool), "other")
        finally:
            monitor.set_events(tool, 0)
            monitor.register_callback(tool, event, None)
            monitor.set_local_events(tool, hot.__code__, event)
            monitor.set_local_events(tool, hot.__code__, 0)
            monitor.free_tool_id(tool)

    @unittest.skipUnless(HAS_MONITORING, "requires sys.monitoring (Python 3.12+)")
    def test_auto_trace_falls_back_when_all_tools_are_in_use(self):
        monitor = sys.monitoring
        tools = [tool for tool in range(6) if monitor.get_tool(tool) is None]
        for tool in tools:
            monitor.use_tool_id(tool, "busy")
            self.addCleanup(monitor.free_tool_id, tool)
        local = self.function(self.root / "local.py")
        with DynamicTracer(self.root) as trace:
            local()
        self.assertEqual(trace.files, {"local.py"})
        self.assertTrue(all(monitor.get_tool(tool) == "busy" for tool in tools))
