from __future__ import annotations

import importlib.util
import json
import os
import shlex
import subprocess
import sys
import unittest
from dataclasses import replace

from support import SDK, SRC, ProjectCase, SUITE_A, SUITE_B
from tiacore import TiaPytestOptions, tia


class VerificationSnapshotTests(ProjectCase):
    def setUp(self):
        super().setUp()
        self.write("a.py", "VALUE = 42\n")
        self.write("b.py", "VALUE = 21\n")
        self.write("tests/test_a.py", "from a import VALUE\ndef test_a(): assert VALUE == 42\n")
        self.write("tests/test_b.py", "from b import VALUE\ndef test_b(): assert VALUE == 21\n")
        self.fake = SDK / "tests/fixtures/fake_pytest.py"
        self.environment = {"TIACORE_PYTEST_FIXTURE_LOG": str(self.home / "log")}
        self.options = TiaPytestOptions(
            root=str(self.root), tiacore_binary=self.binary, command=(sys.executable, "-B", str(self.fake)),
            environment=self.environment,
        )

    def verify(self, *arguments):
        output = self.home / "receipt.json"
        result = subprocess.run(
            [
                self.binary, "verify", "--cwd", str(self.root), "--output", str(output),
                "--artifacts", str(self.home / "artifacts"),
                "--", sys.executable, "-B", "-m", "tiacore", *arguments,
            ],
            env={**os.environ, **self.environment, "TIACORE_BIN": self.binary, "PYTHONPATH": str(SRC)},
            capture_output=True, text=True,
        )
        self.assertEqual(result.returncode, 0, msg=result.stdout + result.stderr)
        receipt = json.loads(output.read_bytes())
        self.assertEqual(receipt["issues"], [])
        self.assertTrue(receipt["verified"])
        self.assertEqual(receipt["performance"]["selectiveExecutedTests"], 1)
        self.assertEqual(receipt["performance"]["fullExecutedTests"], 2)
        self.assertEqual(receipt["runners"][0]["selection"]["executedTestIds"], [SUITE_A])
        directory, = (self.home / "artifacts").iterdir()
        for phase, ids in (("selective", [SUITE_A]), ("full", [SUITE_A, SUITE_B])):
            snapshot, = (directory / phase).glob("*.json")
            data = json.loads(snapshot.read_bytes())
            self.assertEqual((data["schema"], data["kind"], data["phase"]), (1, "protocol", phase))
            self.assertEqual(data["executedTestIds"], ids)
            self.assertEqual(data["suiteOutcomes"], dict.fromkeys(ids, "passed"))

    def test_rust_verify_accepts_sdk_schema_and_audits_selective_plan(self):
        self.assertTrue(tia(self.options).run().success)
        self.write("a.py", "VALUE = 42\n# select a\n")
        command = shlex.join(self.options.command)
        self.verify("--command", command)

    @unittest.skipUnless(importlib.util.find_spec("pytest"), "requires optional pytest for subprocess integration")
    def test_rust_verify_accepts_real_pytest_dynamic_dependencies(self):
        self.write("tests/test_a.py", """import importlib

def test_a():
    assert importlib.import_module("a").VALUE == 42
""")
        self.assertTrue(tia(root=str(self.root), tiacore_binary=self.binary).run().success)
        self.write("a.py", "VALUE = 42\n# dynamic dependency changed\n")
        self.verify()

    def test_junit_failure_attribution_and_failed_state_not_promoted(self):
        self.assertTrue(tia(self.options).run().success)
        baseline = (self.graph.read_bytes(), self.state.read_bytes())
        directory = self.home / "verification"
        result = tia(replace(self.options, force_full=True, environment={
            **self.environment,
            "TIA_VERIFICATION_DIRECTORY": str(directory),
            "TIA_VERIFICATION_PHASE": "full",
            "TIACORE_PYTEST_FIXTURE_EXIT": "1",
            "TIACORE_PYTEST_FIXTURE_OUTCOMES": json.dumps([
                ["tests.test_a.TestExample", "test_a", "failed"],
                ["tests.test_b", "test_b", "skipped"],
            ]),
        })).run()
        self.assertFalse(result.success)
        self.assertEqual((self.graph.read_bytes(), self.state.read_bytes()), baseline)
        file, = (directory / "full").glob("*.json")
        snapshot = json.loads(file.read_bytes())
        self.assertEqual(snapshot["suiteOutcomes"], {SUITE_A: "failed", SUITE_B: "passed"})
        self.assertFalse(snapshot["success"])
