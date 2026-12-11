from __future__ import annotations

import importlib.util
import json
import os
import subprocess
import sys
import unittest
from dataclasses import replace

from support import SDK, SRC, ProjectCase, SUITE_A, SUITE_B
from tiacore import TiaPytestOptions, tia

FAKE = SDK / "tests/fixtures/fake_pytest.py"


class AdapterTests(ProjectCase):
    def setUp(self):
        super().setUp()
        self.write("src/demo/__init__.py", "")
        self.write("src/demo/a.py", "VALUE = 'a'\n")
        self.write("src/demo/b.py", "VALUE = 'b'\n")
        self.write("tests/test_a.py", "from demo import a\n")
        self.write("tests/test_b.py", "from demo import b\n")
        self.log = self.home / "log"
        self.options = TiaPytestOptions(
            root=str(self.root), tiacore_binary=self.binary,
            command=(sys.executable, "-B", str(FAKE)),
            environment={"TIACORE_PYTEST_FIXTURE_LOG": str(self.log)},
        )

    def run_adapter(self, **kwargs):
        self.log.unlink(missing_ok=True)
        return tia(replace(self.options, **kwargs)).run()

    def invocations(self):
        return self.log.read_text().splitlines() if self.log.exists() else []

    def test_filesystem_cold_selective_unchanged_and_deleted(self):
        result = self.run_adapter()
        self.assertEqual(result.plan["mode"], "full")
        self.assertEqual(self.invocations(), ["tests/test_a.py", "tests/test_b.py"])
        self.assertIn("src/demo/a.py", self.sources(SUITE_A))
        self.assertIn("src/demo/b.py", self.sources(SUITE_B))
        baseline = json.loads(self.state.read_bytes())["baseline"]
        self.assertRegex(baseline["files"]["src/demo/a.py"], r"^[0-9a-f]{64}$")

        self.assertEqual(self.run_adapter().plan["mode"], "skip")
        self.assertEqual(self.invocations(), [])
        self.write("src/demo/a.py", "VALUE = 'c'\n")
        result = self.run_adapter()
        self.assertEqual(result.plan["changedFiles"], ["src/demo/a.py"])
        self.assertEqual(result.plan["selected"], [SUITE_A])
        self.assertEqual(self.invocations(), ["tests/test_a.py"])
        (self.root / "src/demo/a.py").unlink()
        result = self.run_adapter()
        self.assertEqual(result.plan["changedFiles"], ["src/demo/a.py"])
        self.assertEqual(result.plan["selected"], [SUITE_A])

    def test_git_dirty_committed_reverted_and_untracked_changes(self):
        self.init_git()
        self.assertEqual(self.run_adapter().plan["mode"], "full")
        baseline = json.loads(self.state.read_bytes())["baseline"]
        self.assertEqual(baseline, {"head": self.git("rev-parse", "HEAD"), "dirty": {}})
        self.write("src/demo/a.py", "VALUE = 'dirty'\n")
        self.assertEqual(self.run_adapter().plan["selected"], [SUITE_A])
        self.assertEqual(self.run_adapter().plan["mode"], "skip")
        self.git("add", "src/demo/a.py")
        self.git("commit", "-qm", "commit the same bytes")
        self.assertEqual(self.run_adapter().plan["mode"], "skip")

        self.write("src/demo/b.py", "VALUE = 'committed edit'\n")
        self.git("add", "src/demo/b.py")
        self.git("commit", "-qm", "change b")
        self.assertEqual(self.run_adapter().plan["selected"], [SUITE_B])

        self.write("src/demo/a.py", "VALUE = 'change again'\n")
        self.assertEqual(self.run_adapter().plan["selected"], [SUITE_A])
        self.git("restore", "src/demo/a.py")
        self.assertEqual(self.run_adapter().plan["selected"], [SUITE_A])
        self.write("unknown with spaces.py", "VALUE = 1\n")
        result = self.run_adapter()
        self.assertEqual(result.plan["changedFiles"], ["unknown with spaces.py"])
        self.assertEqual(result.plan["mode"], "full")

    def test_git_project_inside_repository_uses_project_relative_paths(self):
        self.init_git()
        project = self.root / "sub project"
        project.mkdir()
        self.git("mv", "src", "tests", "sub project")
        self.git("commit", "-qm", "move project")
        self.options = replace(self.options, root=str(project))
        self.assertEqual(self.run_adapter().plan["mode"], "full")
        dirty = self.write("sub project/src/demo/a.py", "VALUE = 'edited'\n")
        self.assertEqual(self.run_adapter().plan["changedFiles"], ["src/demo/a.py"])
        self.git("add", "sub project/src/demo/a.py")
        self.git("commit", "-qm", "record edit")
        self.assertEqual(self.run_adapter().plan["mode"], "skip")
        dirty.write_text("VALUE = 'new commit'\n")
        self.git("add", "sub project/src/demo/a.py")
        self.git("commit", "-qm", "edit committed")
        self.assertEqual(self.run_adapter().plan["selected"], [SUITE_A])
        self.assertEqual(self.run_adapter().plan["mode"], "skip")

    def test_config_invalidators_and_fresh(self):
        self.run_adapter()
        for file in ("pyproject.toml", "requirements-dev.txt", "pylock.ci.toml", "uv.lock"):
            with self.subTest(file=file):
                self.write(file, "# changed\n")
                result = self.run_adapter(on_unknown_change="ignore")
                self.assertEqual(result.plan["mode"], "full")
                self.assertIn("Python test configuration changed", result.plan["reason"])
        fresh = self.run_adapter(environment={**self.options.environment, "TIA_FRESH": "YES"})
        self.assertEqual(fresh.plan["mode"], "full")
        self.assertEqual(self.run_adapter(force_full=True).plan["mode"], "full")

    def test_failure_preserves_graph_and_baseline_then_retries(self):
        self.run_adapter()
        previous = (self.graph.read_bytes(), self.state.read_bytes())
        self.write("src/demo/a.py", "VALUE = 'retry this'\n")
        result = self.run_adapter(
            environment={**self.options.environment, "TIACORE_PYTEST_FIXTURE_EXIT": "1"},
        )
        self.assertEqual((result.status, result.success), (1, False))
        self.assertEqual(result.plan["selected"], [SUITE_A])
        self.assertEqual((self.graph.read_bytes(), self.state.read_bytes()), previous)
        self.assertEqual(self.run_adapter().plan["selected"], [SUITE_A])

    def test_ignore_glob_and_on_unknown_change(self):
        self.run_adapter()
        self.write("src/demo/a.py", "VALUE = 'ignored'\n")
        result = self.run_adapter(ignore_changes=("src/demo/*.py",))
        self.assertEqual(result.plan["mode"], "skip")
        self.assertEqual(result.plan["changedFiles"], ["src/demo/a.py"])
        self.write("new.txt", "unknown\n")
        result = self.run_adapter(on_unknown_change="ignore")
        self.assertEqual(result.plan["mode"], "skip")
        self.assertEqual(result.plan["changedFiles"], ["new.txt"])
        self.write("other.txt", "unknown\n")
        self.assertEqual(self.run_adapter().plan["mode"], "full")

    def test_explicit_changes_override_and_do_not_consume_auto_baseline(self):
        self.run_adapter()
        self.write("src/demo/a.py", "VALUE = 'real edit'\n")
        result = self.run_adapter(changes=("src/demo/b.py",))
        self.assertEqual(result.plan["changedFiles"], ["src/demo/b.py"])
        self.assertEqual(result.plan["selected"], [SUITE_B])
        self.assertEqual(self.run_adapter().plan["selected"], [SUITE_A])

    def test_custom_graph_cache_and_torn_state(self):
        self.options = replace(self.options, graph_path="custom/test-graph.json", cache_dir="build-cache")
        self.run_adapter()
        graph = self.root / "custom/test-graph.json"
        state = graph.with_suffix(".state.json")
        self.assertTrue(graph.is_file())
        self.assertTrue(state.is_file())
        self.assertEqual(self.run_adapter().plan["mode"], "skip")
        state.write_text('{"graph":"wrong","baseline":{"files":{}}}')
        self.assertEqual(self.run_adapter().plan["mode"], "full")
        graph.write_text('{"protocolVersion":1,"suites":[]}')
        self.assertEqual(self.run_adapter(changes=()).plan["mode"], "full")

    def test_cli_passes_pytest_arguments_and_outputs_json(self):
        argv_log = self.home / "argv-log"
        command = [
            sys.executable, "-B", "-m", "tiacore", "--root", str(self.root), "--test-root", "tests",
            "--tiacore-bin", self.binary, "--command", f"{sys.executable} -B {FAKE}",
            "--cache-dir", "cache-dir", "--json", "--", "-k", "example",
        ]
        result = subprocess.run(
            command, env={
                **os.environ, **self.options.environment, "PYTHONPATH": str(SRC),
                "TIACORE_PYTEST_FIXTURE_ARGV": str(argv_log),
            }, capture_output=True, text=True, check=True,
        )
        self.assertEqual(json.loads(result.stdout)["mode"], "full")
        self.assertEqual(json.loads(argv_log.read_text()), ["-k", "example", "tests/test_a.py", "tests/test_b.py"])
        self.assertTrue((self.root / "cache-dir/graph.json").is_file())


@unittest.skipUnless(importlib.util.find_spec("pytest"), "requires optional pytest for subprocess integration")
class RealPytestAdapterTests(ProjectCase):
    def setUp(self):
        super().setUp()
        self.write("lazy_a.py", "VALUE = 42\n")
        self.write("lazy_b.py", "VALUE = 21\n")
        self.write("shared.py", "VALUE = 7\n")
        self.write("collection_dep.py", "VALUE = 10\n")
        self.write("tests/conftest.py", """from importlib import import_module
import pytest

@pytest.fixture(scope="session")
def common():
    return import_module("shared").VALUE

@pytest.fixture
def lazy():
    return import_module("lazy_a").VALUE
""")
        self.write("tests/test_a.py", """from importlib import import_module

collected = import_module("collection_dep").VALUE

def test_a(lazy, common):
    assert lazy + common + collected == 59
""")
        self.write("tests/test_b.py", """import importlib

def test_b(common):
    assert common + importlib.import_module("lazy_b").VALUE == 28
""")
        self.runner = tia(root=str(self.root), tiacore_binary=self.binary)

    def test_real_pytest_traces_collection_lazy_fixture_shared_fixture_and_calls(self):
        self.assertEqual(self.runner.run().plan["mode"], "full")
        self.assertTrue({"lazy_a.py", "collection_dep.py", "shared.py"}.issubset(self.sources(SUITE_A)))
        self.assertTrue({"lazy_b.py", "shared.py"}.issubset(self.sources(SUITE_B)))
        self.assertNotIn("lazy_a.py", self.sources(SUITE_B))
        self.assertNotIn("lazy_b.py", self.sources(SUITE_A))
        self.write("lazy_a.py", "VALUE = 42\n# change\n")
        selective = self.runner.run()
        self.assertEqual(selective.plan["selected"], [SUITE_A])
        self.assertIn("lazy_b.py", self.sources(SUITE_B))
        self.write("shared.py", "VALUE = 7\n# both consumers should rerun\n")
        self.assertEqual(self.runner.run().plan["selected"], [SUITE_A, SUITE_B])

    def test_collect_only_does_not_promote_dry_run(self):
        result = tia(
            root=str(self.root), tiacore_binary=self.binary, command_arguments=("--collect-only", "-q"),
        ).run()
        self.assertTrue(result.success)
        self.assertFalse(self.graph.exists())
        self.assertFalse(self.state.exists())

    def test_cached_module_and_initial_conftest_imports_reach_all_consumers(self):
        self.write("shared_module.py", """from importlib import import_module
VALUE = import_module("hidden_dep").VALUE
""")
        self.write("hidden_dep.py", "VALUE = 42\n")
        self.write("from_conftest.py", "VALUE = 1\n")
        self.write("conftest.py", """from importlib import import_module
assert import_module("from_conftest").VALUE == 1
""")
        for file in ("tests/test_a.py", "tests/test_b.py"):
            self.write(file, "from shared_module import VALUE\ndef test_value(): assert VALUE == 42\n")
        self.assertTrue(self.runner.run().success)
        for suite in (SUITE_A, SUITE_B):
            self.assertTrue({"from_conftest.py", "hidden_dep.py"}.issubset(self.sources(suite)))
        self.write("hidden_dep.py", "VALUE = 42\n# edited after the baseline\n")
        self.assertEqual(self.runner.run().plan["selected"], [SUITE_A, SUITE_B])
