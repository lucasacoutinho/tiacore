from __future__ import annotations

import json
import os
from types import SimpleNamespace
from unittest.mock import Mock, patch

from support import ProjectCase, SUITE_A, SUITE_B
from tiacore import pytest_plugin as plugin


class Config:
    def __init__(self, root, **options):
        self.rootpath = root
        self.options = {"tia": True, "tia_fresh": False, "tia_cache_dir": ".tia/pytest", **options}
        self.hook = SimpleNamespace(pytest_deselected=Mock())

    def getoption(self, name, default=None):
        return self.options.get(name, default)


class PluginTests(ProjectCase):
    def setUp(self):
        super().setUp()
        self.a = self.write("tests/test_a.py", "def test_a(): pass\n")
        self.b = self.write("tests/test_b.py", "def test_b(): pass\n")
        self.source = self.write("dynamic_helper.py", "def call(): return 42\n")

    def collection(self, **options):
        config = Config(self.root, tia_binary=self.binary, **options)
        plugin.pytest_configure(config)
        session = SimpleNamespace(config=config, exitstatus=None)
        a = SimpleNamespace(config=config, path=self.a, nodeid="tests/test_a.py::test_a")
        b = SimpleNamespace(config=config, path=self.b, nodeid="tests/test_b.py::test_b")
        items = [a, b]
        plugin.pytest_collection_modifyitems(session, config, items)
        return session, items, a, b

    def test_options_and_opt_in(self):
        group = Mock()
        plugin.pytest_addoption(Mock(getgroup=Mock(return_value=group)))
        self.assertEqual([call.args[0] for call in group.addoption.call_args_list], [
            "--tia", "--tia-fresh", "--tia-cache-dir", "--tia-binary",
        ])
        config = Config(self.root, tia=False)
        plugin.pytest_configure(config)
        items = [object()]
        plugin.pytest_collection_modifyitems(None, config, items)
        self.assertEqual(len(items), 1)
        self.assertFalse(hasattr(config, "_tiacore_trace"))

    def execute(self, item, source, outcome="passed"):
        wrapper = plugin.pytest_runtest_protocol(item, None)
        next(wrapper)
        exec(compile("def run(): pass\nrun()", str(source), "exec"), {})
        for when, status in (("setup", "passed"), ("call", outcome), ("teardown", "passed")):
            report = plugin.pytest_runtest_makereport(item, None)
            next(report)
            with self.assertRaises(StopIteration):
                report.send(SimpleNamespace(get_result=lambda: SimpleNamespace(when=when, outcome=status)))
        with self.assertRaises(StopIteration):
            next(wrapper)

    def test_deselection_dynamic_observation_and_successful_state(self):
        session, items, a, b = self.collection()
        self.assertEqual(items, [a, b])
        self.execute(a, self.source)
        self.execute(b, self.b)
        self.assertFalse(self.graph.exists())
        plugin.pytest_sessionfinish(session, 0)
        self.assertIn("dynamic_helper.py", self.sources(SUITE_A))
        self.assertNotIn("dynamic_helper.py", self.sources(SUITE_B))
        self.assertTrue(self.state.is_file())

        self.write("dynamic_helper.py", "def call(): return 43\n")
        session, items, a, b = self.collection()
        self.assertEqual(items, [a])
        session.config.hook.pytest_deselected.assert_called_once_with(items=[b])
        self.execute(a, self.source)
        plugin.pytest_sessionfinish(session, 0)
        session, items, a, b = self.collection()
        self.assertEqual(items, [])
        session.config.hook.pytest_deselected.assert_called_once_with(items=[a, b])
        plugin.pytest_sessionfinish(session, 5)
        self.assertEqual(session.exitstatus, 0)

    def test_failures_preserve_state_and_report_item_outcomes(self):
        session, items, a, b = self.collection()
        self.execute(a, self.source)
        self.execute(b, self.b, "skipped")
        plugin.pytest_sessionfinish(session, 0)
        previous = (self.graph.read_bytes(), self.state.read_bytes())

        with patch.dict(os.environ, {
            "TIA_VERIFICATION_DIRECTORY": str(self.home / "verification"),
            "TIA_VERIFICATION_PHASE": "full",
        }):
            session, items, a, b = self.collection(tia_fresh=True)
            self.execute(a, self.source, "failed")
            self.execute(b, self.b, "skipped")
            plugin.pytest_sessionfinish(session, 1)
        self.assertEqual((self.graph.read_bytes(), self.state.read_bytes()), previous)
        snapshot, = (self.home / "verification/full").glob("*.json")
        value = json.loads(snapshot.read_bytes())
        self.assertEqual(value["suiteOutcomes"], {SUITE_A: "failed", SUITE_B: "passed"})
        self.assertFalse(value["success"])

    def test_native_error_fails_collection_without_deselecting(self):
        config = Config(self.root, tia_binary="/missing/tiacore")
        plugin.pytest_configure(config)
        items = [SimpleNamespace(config=config, path=self.a, nodeid="tests/test_a.py::test_a")]
        with self.assertRaisesRegex(Exception, "tiacore: Cannot execute tiacore binary"):
            plugin.pytest_collection_modifyitems(None, config, items)
        self.assertEqual(len(items), 1)
        config.hook.pytest_deselected.assert_not_called()
        self.assertFalse(self.graph.exists())
