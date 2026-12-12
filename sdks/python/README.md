# tiacore for pytest

tiacore selects pytest test files affected by project changes. The Python SDK
collects dependencies and outcomes. The native `tiacore` CLI builds the plan and
canonicalizes the dependency graph. The SDK supports Python 3.10+ and has no
runtime dependencies. Install pytest to run real tests.

```sh
python -m pip install ./sdks/python pytest
cargo build --release -p tiacore-cli
export TIACORE_BIN="$PWD/target/release/tiacore"
```

The SDK also looks in `native/bin`, `target/release`, `target/debug`, and
`PATH`. Use `--tia-binary` with pytest or `--tiacore-bin` with the runner to
choose a binary for one invocation.

## Run pytest

From the Python project directory, use pytest's normal collection with `--tia`.

```sh
pytest --tia
pytest --tia-fresh
```

The standalone runner discovers `test_*.py` and `*_test.py` under `tests/` by
default. Set `--test-root` to scan a different directory. Arguments after `--`
go to pytest.

```sh
tiacore-pytest --root path/to/project --test-root tests --json -- -q
tiacore-pytest --change src/example/parser.py
```

The first run builds a baseline. Later runs compare the Git HEAD and working
tree with that baseline. Outside Git, tiacore compares SHA-256 file hashes. Use
`--change` to supply the complete change list for one run. Configuration changes
such as edits to `pytest.ini`, `pyproject.toml` or `uv.lock` can trigger a full
run. Use the runner's `--ignore-change` for globs and
`--on-unknown-change ignore` to skip unrecognized changes. By default an
unrecognized change triggers a full run. Set `TIA_FRESH=1` or pass
`tiacore-pytest --force` to run the full suite.

The default cache is `.tia/pytest/`. Use `--tia-cache-dir` or `--cache-dir` to
choose a directory. `graph.json` is a Rust protocol graph and `graph.state.json`
records the baseline that belongs to it. A failed test run preserves the last
successful state.

## Dependency tracking and verification

The plugin traces collection and each item's setup, test body and teardown. On
Python 3.12+ it uses `sys.monitoring` to disable observed code locations for the
rest of each trace. Python 3.10 and 3.11 use `sys.settrace`. Static imports add
dependencies from unexecuted branches, `src/` packages and `conftest.py`.
Runtime observations add project modules loaded through
`importlib.import_module()` and files used by fixtures. Both entry points plan
at test-file granularity.

After recording a baseline, edit a dependency and run the same command under
`tiacore verify` to compare selective and full runs.

```sh
tiacore verify -- tiacore-pytest
tiacore verify -- pytest --tia
```

Run the SDK tests with the standard library. Install pytest in the test
environment to include the real-pytest integration cases.

```sh
TIACORE_BIN="$PWD/target/release/tiacore" python3 -B -m unittest discover -s sdks/python/tests -v
```
