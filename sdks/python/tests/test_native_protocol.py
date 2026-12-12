from __future__ import annotations

from copy import deepcopy
from unittest.mock import patch

from support import ProjectCase, SUITE_A, SUITE_B
from tiacore import NativeError, NativeProtocol
from tiacore.native import resolve_binary


class NativeProtocolTests(ProjectCase):
    def setUp(self):
        super().setUp()
        self.native = NativeProtocol(self.root, self.binary)
        self.suites = [
            {"id": SUITE_B, "file": "tests/test_b.py", "project": "pytest", "adapter": "pytest"},
            {"id": SUITE_A, "file": "tests/test_a.py", "project": "pytest", "adapter": "pytest"},
        ]
        self.graph_data = {
            "protocolVersion": 1, "complete": True, "fingerprint": "checked",
            "environmentFingerprint": "python", "suites": self.suites,
            "observations": [
                {"suiteId": SUITE_B, "source": "src/b.py", "kind": "executed", "confidence": "observed"},
                {"suiteId": SUITE_A, "source": "src/a.py", "kind": "import", "confidence": "exact"},
            ],
            "invalidators": [{"pattern": "pytest.ini", "reason": "configuration changed"}],
        }

    def plan(self, changes, graph=None, policy=None):
        return self.native.plan(
            catalog=self.suites, changes=changes, fingerprint="checked",
            environment_fingerprint="python", graph=graph, policy=policy,
        )

    def test_cold_selective_and_skip_use_real_native_cli(self):
        cold = self.plan([])
        self.assertEqual(cold["mode"], "full")
        self.assertEqual(cold["selected"], [SUITE_A, SUITE_B])
        warm = self.plan(["src/a.py", "./src/a.py"], self.graph_data)
        self.assertEqual(warm["mode"], "selective")
        self.assertEqual(warm["selected"], [SUITE_A])
        self.assertEqual(warm["cached"], [SUITE_B])
        self.assertEqual(warm["changedFiles"], ["src/a.py"])
        self.assertEqual(self.plan([], self.graph_data)["mode"], "skip")

    def test_canonicalization_uses_rust_wire_order(self):
        canonical = self.native.canonicalize(self.graph_data)
        self.assertEqual([suite["id"] for suite in canonical["suites"]], [SUITE_A, SUITE_B])
        self.assertEqual([edge["source"] for edge in canonical["observations"]], ["src/a.py", "src/b.py"])
        self.assertEqual(self.native.canonicalize(canonical), canonical)

    def test_invalid_graph_is_rejected_and_never_selects_partially(self):
        invalid = deepcopy(self.graph_data)
        invalid["observations"][0]["source"] = "../outside.py"
        with self.assertRaisesRegex(NativeError, "protocol canonicalize"):
            self.native.canonicalize(invalid)
        with self.assertRaisesRegex(NativeError, "must be project-relative"):
            self.plan(["src/a.py"], invalid)
        with self.assertRaisesRegex(NativeError, "protocol"):
            self.plan(["../outside.py"], self.graph_data)

    def test_policy_enforced_by_rust(self):
        self.assertEqual(self.plan(["src/a.py"], self.graph_data, {"ignoreChanges": ["src/*.py"]})["mode"], "skip")
        self.assertEqual(self.plan(["unseen.py"], self.graph_data, {"onUnknownChange": "ignore"})["mode"], "skip")
        self.assertEqual(self.plan(["pytest.ini"], self.graph_data)["mode"], "full")
        self.assertEqual(
            self.plan([], self.graph_data, {"forceFull": True, "allowedSuites": [SUITE_B]})["selected"],
            [SUITE_B],
        )
        with self.assertRaisesRegex(NativeError, "onUnknownChange"):
            self.plan([], self.graph_data, {"onUnknownChange": "invalid"})

    def test_binary_resolution_explicit_environment_and_missing_diagnostic(self):
        self.assertEqual(resolve_binary(self.root, self.binary, {"TIACORE_BIN": "/bad"}), (self.binary,))
        self.assertEqual(resolve_binary(self.root, environment={"TIACORE_BIN": self.binary}), (self.binary,))
        with self.assertRaisesRegex(NativeError, "Set TIACORE_BIN"):
            resolve_binary(self.root, "/does/not/exist/tiacore")
        with patch("tiacore.native.shutil.which", return_value=None):
            with self.assertRaisesRegex(NativeError, "cargo build --release -p tiacore-cli"):
                resolve_binary(self.root, environment={})
