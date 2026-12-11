from __future__ import annotations

import argparse
import json
import shlex
import sys
from collections.abc import Sequence

from .native import NativeError
from .pytest_adapter import PYTHON_FINGERPRINT, TiaPytestOptions, tia


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="tiacore-pytest", allow_abbrev=False)
    parser.add_argument("--root", default=".", help="project root")
    parser.add_argument("--test-root", "--tests", action="append", help="test directory (repeatable)")
    parser.add_argument("--project", default="pytest", help="project name used in suite IDs")
    parser.add_argument("--change", action="append", help="explicit changed file (repeatable)")
    parser.add_argument("--graph", help="path to the Rust protocol graph")
    parser.add_argument("--cache-dir", default=".tia/pytest", help="directory for pytest state")
    parser.add_argument("--command", help="pytest command, split with shell quoting")
    parser.add_argument("--tiacore-bin", help="path to the native tiacore CLI")
    parser.add_argument("--force", "--force-full", action="store_true", help="run every discovered test")
    parser.add_argument("--ignore-change", action="append", default=[], help="ignored change glob (repeatable)")
    parser.add_argument("--on-unknown-change", choices=("full", "ignore"), default="full")
    parser.add_argument("--environment-fingerprint", default=PYTHON_FINGERPRINT)
    parser.add_argument("--json", action="store_true", help="write the Rust plan as JSON to stdout")
    arguments = list(sys.argv[1:] if argv is None else argv)
    pytest_args = []
    if "--" in arguments:
        boundary = arguments.index("--")
        arguments, pytest_args = arguments[:boundary], arguments[boundary + 1:]
    args, forwarded = parser.parse_known_args(arguments)

    command = (sys.executable, "-m", "pytest")
    if args.command is not None:
        try:
            command = tuple(shlex.split(args.command))
        except ValueError as error:
            parser.error(f"invalid --command: {error}")
        if not command:
            parser.error("--command requires a program")

    options = TiaPytestOptions(
        root=args.root, test_roots=tuple(args.test_root or ["tests"]), project=args.project,
        changes=tuple(args.change) if args.change is not None else None,
        graph_path=args.graph, cache_dir=args.cache_dir, command=command,
        command_arguments=tuple(forwarded + pytest_args) or ("-q",), tiacore_binary=args.tiacore_bin,
        force_full=args.force, ignore_changes=tuple(args.ignore_change),
        on_unknown_change=args.on_unknown_change, environment_fingerprint=args.environment_fingerprint,
    )
    try:
        result = tia(options).run(stdout=sys.stderr if args.json else None)
    except (NativeError, OSError, ValueError) as error:
        parser.exit(2, f"tiacore-pytest: {error}\n")
    if args.json:
        print(json.dumps(result.plan))
    else:
        print(f"tiacore: {result.plan['reason']}")
    return result.status


if __name__ == "__main__":
    raise SystemExit(main())
