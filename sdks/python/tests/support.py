from __future__ import annotations

import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SDK = Path(__file__).resolve().parents[1]
REPO = SDK.parents[1]
SRC = SDK / "src"
sys.path.insert(0, str(SRC))

from tiacore import NativeProtocol

SUITE_A = "pytest:pytest:tests/test_a.py"
SUITE_B = "pytest:pytest:tests/test_b.py"


class ProjectCase(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.home = Path(temporary.name)
        self.root = self.home / "project"
        self.root.mkdir()
        self.graph = self.root / ".tia/pytest/graph.json"
        self.state = self.graph.with_suffix(".state.json")
        self.binary = NativeProtocol(REPO).command[0]

    def write(self, file: str, contents: str) -> Path:
        path = self.root / file
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents, encoding="utf-8")
        return path

    def git(self, *arguments: str) -> str:
        return subprocess.check_output(
            ["git", "-C", str(self.root), *arguments], text=True, stderr=subprocess.PIPE,
        ).strip()

    def init_git(self) -> None:
        if not shutil.which("git"):
            self.skipTest("git executable is unavailable")
        self.git("init", "-q")
        self.git("config", "user.email", "pytest@example.invalid")
        self.git("config", "user.name", "tiacore tests")
        self.git("add", ".")
        self.git("commit", "-qm", "baseline")

    def read_graph(self) -> dict:
        return json.loads(self.graph.read_bytes())

    def sources(self, suite: str) -> set[str]:
        return {edge["source"] for edge in self.read_graph()["observations"] if edge["suiteId"] == suite}
