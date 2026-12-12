# Changelog

All notable changes to tiacore will be documented here. Published releases
follow Semantic Versioning.

## Unreleased

## 3.0.1 - 2026-12-12

### Fixed

- Large Vitest suites can now save and replay baselines without hitting the
  native addon's JSON value limit, including when generating coverage reports
  ([#40](https://github.com/lucasacoutinho/tiacore/issues/40)).
- Vitest files with only statically skipped tests no longer prevent the suite
  from saving its baseline. Changes to imported skip conditions trigger a fresh
  run of the affected file
  ([#41](https://github.com/lucasacoutinho/tiacore/issues/41)).

### Changed

- Vitest saves coverage counters only when coverage is enabled. Running with
  `--coverage` after a baseline without counters runs the full suite once to
  collect them.

## 3.0.0 - 2026-12-12

The Rust engine now handles test selection, graph storage, artifacts,
verification, and CLI execution. The TypeScript and JavaScript integrations load
the engine through a native addon. See
[Migrate from 2.x to 3.0](docs/migration/2.x-to-3.0.md) for installation, cache
compatibility, and rollback instructions.

### Breaking changes

- Keep optional npm dependencies enabled so the platform binary installs. Linux
  builds require glibc.
- Replace the Gradle, Maestro, and k6 npm subpaths with the corresponding
  standalone CLI commands.
- Update Go imports to `github.com/lucasacoutinho/tiacore/v3/sdks/go`. The Go
  and Python SDKs require the native CLI.
- Vitest no longer tracks Effect fibers. Await or stop detached work before each
  test returns.

### Added

- The Rust adapter for `tiacore cargo` uses `cargo metadata` to select affected
  workspace packages for `cargo test`.
- The Gradle, Maestro, and k6 adapters use only Rust. `tiacore gradle` selects
  test classes and reads JUnit XML reports. `tiacore maestro` selects flows and
  `tiacore k6` selects profiles. None of these commands requires Node.js.
- The native `tiacore go` adapter discovers packages, runs `go test`, and
  records verification snapshots. The Go SDK in `sdks/go` delegates to this
  command.
- The `tiacore-pytest` runner and the `pytest11` plugin (`pytest --tia`) use the
  Rust engine to select test files. The SDK combines static imports with dynamic
  traces from PEP 669 `sys.monitoring` on Python 3.12+ or `sys.settrace` on
  Python 3.10 and 3.11.
- Five optional npm packages ship the napi-rs addon and the standalone `tiacore`
  binary. `resolveNativeCliPath()` returns the path to the binary.
- GitHub Releases include four CLI tarballs, a Windows ZIP, the `tiacore-pytest`
  wheel and source distribution, and `SHA256SUMS.txt`. `scripts/install.sh`
  verifies and installs the CLI on Linux and macOS.
- Tear runs a multi-process deterministic simulation of concurrent commits and
  lock recovery in `test/tear/concurrent-store.tear.ts`.
  `scripts/check-tear-pins.ts` replays the tokens in `tear.pins.json`.
- CI runs native smoke tests on macOS arm64, Windows x64, and Linux arm64. The
  static checks also test the standalone archive and installer on Linux x64.

### Changed

- Verus proved 181 verification conditions in `tiacore-core`, up from 154. It
  reported 0 errors. The source contains no `external_body`, `admit()`, or
  `assume()`.
- `tiacore-store` reads and writes segments in parallel using typed records. The
  Node.js binding loads `plan.graph` on demand.

### Fixed

- The root Go module now lets consumers install the SDK and `tiacore-go` from
  the same v3 release tag as the native CLI.
- `fs.globSync` now receives an `exclude` predicate that works on Node.js 22.12.
- On Windows, Git baselines and native adapters strip the verbatim path prefix
  `\\?\`. Git baseline discovery also handles CRLF line endings.

## 3.0.0-rc.1 - 2026-12-11

### Changed

- Move planning, graph storage, artifacts, assurance, and CLI execution to Rust.
  The ESM entry points load a napi-rs v3 addon with binaries for five platform
  targets. The native store reads compatible runtime graphs with schema 6.
- Add Anneal MIR verification for `tiacore-scalar` and Verus SMT verification
  for `tiacore-core`. Check the Rust selection kernel against the Lean 4 model
  with committed vectors and differential fuzzing. Exercise Rust APIs with
  Ephyra and runner and storage lifecycles with Tear.

### Removed

- Remove the Python and Go SDKs and the Gradle, k6, and Maestro adapters,
  subpaths, and CLI commands.
- Remove the Effect runtime and `@effect/vitest` fiber tracking. Vitest
  continues to support plain JavaScript async tests.

### Fixed

- Keep prior dependency edges and cached failures in an optional runtime
  verification snapshot `baseline`. The selection audit can still account for a
  changed file after the run removes its last recorded dependency.

See [Migrate from 2.x to 3.0](docs/migration/2.x-to-3.0.md).

## 2.3.0 - 2026-11-27

### Added

- Go SDK: added opt-in `Options.EnvironmentAllowlist` and the repeatable
  `-env-allow` flag on `tiacore-go`, so CI pipelines with dynamic per-job
  variables can hash only named process variables alongside Go's build
  environment.
- `tiacore doctor` warns when the working directory is reached through a
  symbolic link while using Vitest with Vite 6 or 7, where Vite drops source
  dependencies.

### Changed

- Go SDK: moved the Go module path in `go.mod` to
  `github.com/lucasacoutinho/tiacore/v2` so Go tooling can install tagged `v2`
  releases directly instead of pinning commit SHAs.
- Bun: tests inside nested `describe(...)` blocks are now recorded, selected,
  and replayed individually by their full describe path, and pure test files
  that import no project source no longer fail on a missing `lcov.info`. Skipped
  and todo cases stay fail-closed as module failures. Existing Bun caches
  re-record once.
- Gradle: `**/gradle/*.versions.toml` and `**/buildSrc/**` are now explicit
  invalidators, so version catalog and build-logic edits trigger a full run even
  with `onUnknownChange: 'ignore'`.
- Evidence: `TiaEvidence.collect()` and `collectChecked()` now normalize stored
  paths and drop paths outside the project root, matching `record()`.

### Fixed

- Playwright: a cold run with `--shard`, `--last-failed`, or `--only-changed`
  and no existing baseline no longer saves a partial graph.
- Git change detection passes `--ignore-submodules=none`, so submodule edits and
  untracked submodule files are detected even when git configures
  `diff.ignoreSubmodules`.

## 2.2.0 - 2026-11-27

### Changed

- Custom adapters: a test removed from the catalog no longer blocks every later
  commit when the run declares its file in `fullyExecutedFiles`; the commit
  removes its stale result.
- Gradle: `src/testFixtures` sources are known sources, so a change there
  selects the tests that use it instead of running every test.
- Maestro: a flow depends on the scripts it runs with `runScript`, the media it
  adds with `addMedia`, and the helper flows it reaches, so a change to one
  selects only those flows. When any flow names a script or media file through a
  variable, scripts and media stay unlinked and a change runs every flow.
- A run that leaves out a test tiacore selected no longer saves the graph. A
  programmatic Vitest filter or `include`, or a Playwright `--shard` or
  `--last-failed` run, could leave a selected test out. The commit then kept its
  old result and moved the baseline past the change that selected it, so the
  test was never selected again. Such a run now warns "TIA graph was not updated
  because N selected tests reported no result; the next run selects them again"
  with the missing tests' names. Two Vitest instances that split one selection
  with disjoint `include` patterns therefore no longer save their halves.
  `TiaCore.commit` returns `null` for such a commit unless the run declares the
  test's file fully executed.

### Fixed

- The Playwright runner warns when it does not save the graph and adds the
  reason to the run's notes. A sharded or `--last-failed` run no longer deletes
  the cached results of tests in a spec that it ran only in part.
- The Node runner drops a row removed from a data-driven `node:test` file whose
  rows come from another module. The row's old result stayed in the graph and
  was replayed, and with the change above every later run would refuse to save.
  A file that runs cleanly without one of its selected cases now runs whole, so
  its current cases are recorded and the removed one is dropped.
- The Node and Bun runners and the TypeScript adapter warn with the reason when
  a run does not save the graph, instead of only returning `graphSaved: false`.

## 2.1.1 - 2026-11-27

### Fixed

- Importing `@lucasacoutinho/tiacore` or `@lucasacoutinho/tiacore/vitest` no
  longer fails when `vitest` is not installed. 2.1.0 loaded `vitest/node` when
  the module loaded; it now loads it when Vitest configures the plugin.

## 2.1.0 - 2026-11-27

### Performance

- Committing after a small run is much faster on large graphs: the graph update
  no longer deep-copies the previous graph, and the store reuses the objects of
  buckets the run left unchanged. On a 5,000-test graph with coverage, the
  update went from about 230 ms to 22 ms and the commit from about 134 ms to 48
  ms. The graph `TiaCore.commit` returns shares unchanged records with the
  plan's graph, so do not mutate either.
- With an artifact source configured and a usable local graph, prepare no longer
  reads the stored graph twice (about 225 ms to 120 ms on 5,000 tests).
- The pytest adapter parses each project file once per graph build instead of
  once per importing test file: up to 15x faster on large projects, with the
  same graph.

### Security

- Artifact downloads no longer forward request headers, such as GitLab's
  `JOB-TOKEN` or `PRIVATE-TOKEN`, to a redirect target on another origin. At
  most five redirects are followed.
- Archive reads charge each entry its real size, so an entry that declares a
  smaller size can no longer pass the 20 MiB entry limit or the 64 MiB expansion
  limit.
- Artifact verification rejects an attestation when the clock is an invalid date
  or `maxAgeSeconds` is `NaN`, instead of skipping the check.
- `tiacore doctor` and the devtools notice no longer print user names or
  passwords from `TIACORE_OTLP_URL` or `TIACORE_DEVTOOLS`.

### Added

- `TIACORE_OTLP_HEADERS` sends headers, such as `Authorization`, with every OTLP
  export. `tiacore doctor` lists the header names only.
- The verification receipt includes `artifactsDirectory` whenever the phase
  snapshots are kept.
- `tiacore-pytest` accepts `--ignore-change`, `--on-unknown-change` and
  `--command`. The Go SDK adds `Options.IgnoreChanges`,
  `Options.OnUnknownChange` and the `tiacore-go` flags `-ignore-change` and
  `-on-unknown-change`.

### Changed

- The npm package is about a third of its former size (756 KB packed, 4.1 MB
  unpacked). Source maps keep positions but no longer embed the sources, and
  declaration maps are no longer published.
- Public type declarations no longer reference `istanbul-lib-coverage`, and
  `@types/istanbul-lib-coverage` is no longer a runtime dependency.
- `--output` creates the file's directory when it does not exist.
- When `verify`, `run`, `doctor` or `certify execute` write a failing receipt to
  a file, they print one line on stderr naming the failure and the file.
- `tiacore plan --policy` errors name the invalid field.
- `tiacore doctor` compares prerelease versions by SemVer precedence, so
  `4.1.0-beta.1` no longer satisfies `>=4.1.0`.
- The devtools view shows metrics for each connected client, and its error count
  includes every failed span.
- `tiacore-pytest` no longer accepts abbreviated flags, and both SDKs reject an
  `onUnknownChange` other than `full` or `ignore`.
- Playwright lanes that pass run arguments, Playwright configs whose import
  resolution changed, Node tests defined after an `await` in `describe`, and
  projects reached through a symbolic link or listed without git re-record once.
- Proofs: `MonotoneInChanges` is restated (more changes either cause a full run
  or select a superset) and proved; the earlier statement was false.

### Fixed

- Commit lock: a release can no longer delete a lock another process published
  meanwhile, a waiter no longer spins while another process reclaims a stale
  lock, an `owner.json` with an impossible pid or creation time no longer keeps
  a lock forever, and a lock left renamed aside by a crashed release is deleted.
- Partition restore merges a complete set of fragments even when a fragment from
  another shard group or a stale fragment comes first, and `artifactId` lists
  only the fragments merged. A publisher archive between 20 and 25 MiB is
  restored when a CI service wraps it in another zip.
- The filesystem artifact provider treats only files named `state.json` as graph
  stores.
- Change detection reports project-relative paths when the project root is
  reached through a symbolic link. Vite and Bun temporary build files no longer
  stop a run from saving its graph.
- Outside a git repository, a directory-only `.gitignore` rule such as `build/`
  no longer hides a file named `build`, a file deleted during the walk no longer
  makes change detection unavailable, and the walk keeps at most eight file
  system calls in flight.
- `TIA_FRESH` is read from the environment a run is given. Captured process
  output keeps a UTF-8 character cut off at the end of the stream. View edges
  find views named in neighbouring template literals. A failed verification
  snapshot leaves no temporary file, and the stored manifest is never read past
  its limit.
- An interrupted run no longer writes a crash report.
- `certify execute` rejects a spec with unknown or repeated scenario ids, an
  invalid assertion count, or a level that does not fit the granularity, before
  running any scenario.
- A workspace lane with an empty command is rejected when the workspace is
  built, and a lane whose process cannot be spawned is recorded as failed.
- Evidence: collecting with `remove: true` no longer deletes an event another
  process is still writing, and a failed write leaves no temporary file.
- Vitest: with `resolve.preserveSymlinks` and a project root reached through a
  symbolic link, a file in another package of the repository is recorded as a
  dependency. Before, editing it ran the full suite, or no test with
  `onUnknownChange: 'ignore'`.
- Vitest: flag values such as `--outputFile report.json` no longer bypass
  tiacore, and every positional filter does bypass it, so `vitest run auth` can
  no longer save stale results for affected tests it skipped. A retried or
  repeated test keeps the dependencies of every attempt. Scripts imported with
  `?raw`, `?url`, `?inline` or `?worker` are tracked. Two Vitest processes
  starting on one project no longer crash on the shared setup module.
- Node: a run whose test process crashed no longer saves a graph or reports
  success, discovery no longer hangs on a file that never finishes loading, and
  tests defined after an `await` in `describe` keep their describe names.
- Bun: `<error>` counts as a failure, names with tab or newline characters are
  matched, and a failing test inside `describe` can no longer pass the run.
- Bun and Node: each module failure is listed once.
- Playwright: imports resolve the way Playwright loads them, `app.js.map` maps
  and Turbopack source names are found, streamed responses are capped at 32 MiB,
  fixture listeners are removed after each test, evidence paths outside the
  project are ignored, and the order of run arguments is part of the graph
  identity.
- Gradle: tests depend on same-package classes, `pkg.*` imports, records and
  enums, every type in a file, Kotlin top-level declarations and `src/test`
  helpers. A change under `buildSrc` counts as an unknown change (a full run by
  default) instead of selecting nothing, `@Nested` classes no longer fail the
  run with missing reports, and paths with parentheses keep their dependencies.
- k6: `allowedProfiles` rejects an unknown profile hidden behind a profile two
  scripts share. Maestro: a flow depends on flows it reaches through
  tag-excluded helper flows. k6, Maestro and Gradle runs in one process that
  share a graph file no longer fail with ENOENT.
- pytest SDK: modules a `conftest.py` imports and the package `__init__.py`
  files of imported modules count as dependencies, and changing `poetry.lock`,
  `pdm.lock`, `Pipfile`, `Pipfile.lock` or `pylock*.toml` forces a full run.
- Go SDK: build flags in the `go test` arguments (`-tags`, `-race` and others)
  reach `go list`, and in a multi-module `go.work` workspace the default project
  name is stable across runs.
- The `tiacore` CLI source map lines up with `dist/entries/cli.js`.
- Proofs: the artifact trust model checks digest, identity and runner before the
  validity window, as `verifyArtifactAttestation` does.

## 2.0.4 - 2026-11-26

### Changed

- Recording a large suite now groups test edges by file in one pass. Protocol
  planning builds its selection indexes from changed paths. Vitest reuses asset
  dependency lookups across test cases during the same run.
- The graph store yields between batches of buckets. Baseline hashing reads
  large files in chunks to reduce peak memory during concurrent checks.

### Fixed

- Vitest releases browser runtime registrations when an instance closes.
  Rotating trace and metrics files releases closed exporters, and a named pipe
  with no reader no longer hangs exporter shutdown. See
  [observability](docs/observability.md) for trace history retention.
- Validating deeply nested suite dependencies no longer exhausts the JavaScript
  call stack.

## 2.0.3 - 2026-10-26

### Fixed

- The project fingerprint distinguishes Bun from Node.js. Bun reports a Node.js
  compatibility version in `process.versions.node`, so a graph recorded under
  Bun matched a Node.js run on the same major and replayed its cached results.
  The fingerprint now includes the runtime (`node`, or `bun-<major>`). Switching
  between Bun and Node.js, or changing the Bun major, records a full-suite
  baseline, the same as a lockfile or config change. Vitest, `node:test`,
  `bun:test`, Playwright, and custom adapters share this fingerprint. Gradle,
  k6, Maestro, pytest, and Go do not: their fingerprints are supplied by the
  caller. The first run after upgrading records a new baseline, because an older
  fingerprint does not say which runtime produced it.

## 2.0.2 - 2026-10-26

### Changed

- Documented that Jest is not a supported runner. tiacore ships no Jest adapter.
  A Jest suite can use a custom adapter through
  `@lucasacoutinho/tiacore/adapter`, or run outside tiacore.

### Fixed

- `tiacore verify` names the files behind a `coverage-mismatch`. The issue's
  `differences` list holds the first 8 triples of test file, source file, and
  counter kind (`statement`, `function`, or `branch`), in code-unit order. Hit
  counts that cover the same counters still agree. The field is optional, so
  verification receipt version 2 stays as it was.
- The verification guide documents `tiacore verify --artifacts <dir>` next to
  the API `artifactsDirectory` option. The flag keeps the phase snapshots that
  verification deletes by default.
- `tiacore doctor` names Bun when `process.versions.bun` is set, ahead of the
  Node.js row. The row reads `Bun 1.4.4 (Node.js compatibility v26.3.0)` and
  says the Vitest plugin under Bun is best-effort, and that `@effect/vitest`
  fiber attribution needs Node.js. The engines check is titled Node.js
  compatibility. Before, that compatibility version was reported as Node.js.

## 2.0.1 - 2026-10-25

### Fixed

- A lockfile, package manifest, tsconfig, jsconfig, or Vite or Vitest config in
  a parent of the project root is a structural change. When the project root is
  a workspace package, a repository-root `bun.lock` was an unknown file
  (`../../bun.lock`). `onUnknownChange: 'ignore'` then replayed the suite. That
  file now forces a full run.
- The Vitest plugin deletes `setup-<version>.mjs` files from earlier tiacore
  versions in `.tia/runtime` when it writes the current one. After an upgrade,
  only the current setup file remains. Before, `setup-1.2.1.mjs` stayed next to
  `setup-2.0.0.mjs`. Other files in that directory are left in place.
- The Vitest plugin prints one line when watch mode or Vitest's own selection
  bypasses TIA and leaves the graph unchanged. The line names the reason, for
  example
  `tiacore: bypassed, native selection (--exclude) in use; graph not updated`.
  File filters, `-t`, `--changed`, `--related`, `--project` and `--tagsFilter`
  are named the same way. `log: false` hides the line. Before, that bypass
  printed nothing.
- The Vitest plugin records a source file outside the Vitest root when that file
  is inside the same git repository. Editing the file runs the tests whose
  import closure reaches it. A changed file the graph does not name still runs
  the whole suite.

## 2.0.0 - 2026-10-25

tiacore 2.0 is a rewrite on Effect 4 and TypeScript 7. It keeps every 1.x
package entry point, export name, CLI flag and exit code, and every versioned
wire contract (protocol, adapter API, artifact attestation and manifest,
verification snapshot, verification receipt). Effect is bundled. You install no
Effect package and write no Effect code, and no public type mentions Effect. The
[migration guide](docs/migration/1.x-to-2.0.md) says what to change.

### Breaking changes

- The protocol contract moved inside the package. The specs, JSON Schemas,
  conformance vectors and the adapter capability contract were at the package
  root in `spec/`, `schemas/`, `conformance/` and `capabilities/`. They are now
  under `docs/protocol/`: for example `docs/protocol/schemas/` and
  `docs/protocol/conformance/protocol/v1/`.
- Requires Node.js `^22.12.0 || >=24.0.0`. Node.js 20 and 22.0 to 22.11 are no
  longer supported.
- The package is ESM only. The CommonJS build and the `main` and `module` fields
  are gone. `require()` of every entry point works on Node.js 22.12 and newer
  through Node's `require(esm)`. The entry points are the same, and
  `./package.json` is now exported too.
- The local cache has a new layout (graph schema 6, store version 4). 2.0 does
  not read a 1.x cache and 1.x does not read a 2.0 cache, so the first run after
  the upgrade is a full run that records a new baseline. Sort order and path
  normalization changed, so graph digests change once.
- `tiacore verify` needs `--` before a test command that has options of its own,
  as in `tiacore verify -- node run.mjs --flag`. Without it, the parser rejects
  the unknown flag. 1.x forwarded it.
- `tiacore help <command>` is gone. Use `tiacore <command> --help`. Help and
  usage-error text changed. Both are outside the CLI contract.
- A coverage threshold glob that matches no file now fails with an error that
  names the threshold. 1.x let it pass.

### Added

- `TiaEvidence.collectChecked()` returns the collected files and whether every
  event was read. The Playwright fixture uses it: when an event is lost, the
  test's dependencies count as incomplete and the graph is not updated.
- `tiacore devtools` listens for spans and metrics from tiacore processes run
  with `TIACORE_DEVTOOLS` and prints a live summary: slowest spans, time by span
  name, failed spans and metrics. It uses Effect's devtools protocol, on
  `ws://localhost:34437` by default.
- `tiacore doctor` without `--graph` checks the install: Node.js, git, peers,
  and the cache and crash directories. `--perf` also times a cold prepare, a
  commit and a warm prepare on a throwaway git project and ranks the slowest
  phases. `--json` prints JSON. `doctor --graph` still validates a graph.
- Observability that stays off until you set a variable: `TIACORE_DEVTOOLS`,
  `TIACORE_OTLP_URL`, `TIACORE_TRACE_FILE`, `TIACORE_METRICS_FILE` and
  `TIACORE_CRASH_DIR`. Stage spans and three run metrics (`tia_runs_total`,
  `tia_run_duration_ms`, `tia_heap_used_bytes`) cover the runners. Exporters
  flush when the process ends, or half a second after the last library run. See
  `docs/observability.md`.
- Crash reports. A defect, which is a bug in tiacore and not an input error or a
  failed test, writes a report under `.tia/crashes` and prints its path, for
  library calls and CLI commands. The directory keeps the 20 newest reports.
- `tiacore verify --artifacts <dir>` is documented. It keeps the phase snapshots
  of each verification.
- The Python SDK reads `TIA_FRESH`.
- Shared test vectors. `conformance/protocol/v1/generated-plans.json` holds 400
  plans from the TypeScript planner, and the TypeScript, Python and Go planners
  reproduce them. `conformance/selection/v1/vectors.json` holds 500 selection
  problems answered by a Lean model of the selection kernel.
- `ws` is a runtime dependency. The devtools server needs it.
- Retention for the filesystem artifact sink. `TiaFilesystemArtifactSinkOptions`
  takes `retention: { keep?, maxAgeDays? }` or `false`, and
  `tiacore artifacts publish|promote` takes `--keep`, `--max-age-days` and
  `--no-prune`.
- `tiacore verify` works over k6, Maestro, Gradle and the Python and Go SDKs.
  They run suites (a profile, a flow, a test class, a pytest file, a Go
  package), not test cases, and wrote no snapshot, so a verification that
  reached only them failed with `snapshot-invalid`. They now write a
  suite-granular snapshot (`kind: "protocol"`): the protocol plan, the executed
  suite ids, a `suiteOutcomes` map of `passed`, `failed` or `unknown`, and the
  impact graph the run would record. The verifier compares outcomes, the
  recorded observations and the full phase's coverage of its plan, and audits
  selection by asking the protocol planner which suites the changed files reach.
  A suite the selective phase did not run counts as passed, and a failure the
  full phase finds there is an `outcome-mismatch`. An outcome a run cannot
  attribute to a suite is `unknown` and never verifies. Receipt entries of these
  runners carry `unit: "suite"`. Both new fields are optional, so verification
  snapshot version 1 and receipt version 2 stay as they were. The outcome rule
  is modeled in `proofs/Tia/Verdict.lean`.

### Changed

- The filesystem artifact sink and `tiacore artifacts publish|promote` now prune
  their output directory. 1.x kept every archive, so a long-lived directory grew
  without bound. After each published manifest the sink keeps the 20 newest
  `tiacore-<digest>.zip` files, any archive the manifest lists, and the newest
  unexpired promoted archive of each runner and fingerprint, and deletes the
  rest. An archive written in the last 10 minutes is never deleted. Other files
  are never touched. To keep the old behavior, pass `retention: false` or
  `--no-prune`.
- The `tiacore` bin enables Node's compile cache, so commands after the first
  start faster. `NODE_DISABLE_COMPILE_CACHE=1` turns it off. Library imports do
  not change how the host process compiles modules.
- A CLI command and the engine work it starts share one runtime, so a process
  opens one Effect devtools connection and one set of OTLP exporters.
- A Vitest run that replays some tests of a file keeps the file's shared
  evidence (module load and hooks) and adds what it observed. A run that only
  replays an `@effect/vitest` unnamed layer block now passes `tiacore verify`.
- Rewrote the engine, runners, CLI and verification on Effect 4. `commander` is
  gone. The CLI uses Effect's CLI parser, so it has the global flags
  `--completions`, `--wizard`, `--log-level` and `-v`. `-v` prints
  `tiacore v<version>`. `--version` and `-V` print the bare version.
- `TIA_FRESH` accepts `1`, `true`, `yes` and `on` in any case in every runner
  and in the Go and Python SDKs. Before, only the Vitest plugin did. Playwright,
  the shared engine and Go accepted only `1`.
- The Go SDK's environment fingerprint ignores `TIA_VERIFICATION_DIRECTORY` and
  `TIA_VERIFICATION_PHASE`, as it already ignores `TIA_FRESH`. Without that, a
  verified run always saw a changed environment and planned every package.
- The `run()` of k6, Maestro and Gradle reads `TIA_FRESH` and plans every suite,
  like every other runner. Before, they ignored it, so the full phase of
  `tiacore verify` would have repeated the selective run. `forceFull` still
  works.
- `TIACORE_NODE_DEBUG` accepts `1`, `true`, `yes` and `on` in any case, like
  every other flag. Before, only `1` turned on the Node execution child's
  diagnostics.
- `@types/istanbul-lib-instrument` is a development dependency. No public
  declaration references it.
- Sorting uses UTF-16 code unit order everywhere, so results no longer depend on
  the locale. A trailing slash is dropped from paths, so `a` and `a/` name one
  path.
- `allowedSuites` now limits the dependency closure to the allowed suites and
  reports the disallowed dependents. Before, the closure escaped the allowed
  set.
- The store keeps the working-tree list as its own object, so a project with
  more than about 10,000 dirty files no longer throws. An unreferenced object is
  deleted 24 hours after its last use, and reuse counts as a use.
- Artifact restore skips a candidate whose baseline commit is not an ancestor of
  `HEAD`. Attestation checks run in the order the specification gives:
  signature, digest, identity, runner, validity window, then policy. Archive
  reads are bounded at 10,000 entries, 64 MiB inflated, 8 nested archives and a
  500:1 expansion ratio above 1 MiB. Every artifact request has a 60 second
  deadline. Attestations and manifests are checked against their JSON Schemas,
  and a manifest with one invalid entry yields no candidates.
- Artifact publication is deterministic. Equal graphs under one clock give the
  same archive bytes, digest and name. Signing keys can be PEM, PEM with literal
  `\n`, or base64 DER.
- Node: an aggregate pass with a module failure, crash or timeout reports
  `success: false`, saves no graph and commits nothing. The execution child
  group gets `SIGKILL` at 30 seconds. `test.skip` and `it.todo` through
  `require("node:test")` record as skipped. A `concurrency` of `NaN` is rejected
  when the configuration is decoded, for Node and for workspaces.
- Node and Bun: a `concurrency` of `Infinity` is rejected like `NaN`. 1.x
  started every test file at once.
- Playwright: a filter list over 24,000 characters falls back to a full run and
  says why. The warning for incomplete evidence keeps its text and adds
  `TIA detail:` lines. The count of cached tests excludes specs that rerun.
  Imports are found with `es-module-lexer`, not a regular expression. A source
  map under `node_modules` is never attributed. A run commits `complete: true`
  and `coverageComplete: false`, because selection is file-level.
- Gradle rejects result XML older than the run start.
- k6 ignores type-only imports. When a profile cannot be lexed, it runs the full
  suite before it runs anything. A successful run with an unlexable profile
  writes a `complete: false` graph.
- Maestro follows `runFlow` transitively, scans every YAML document, and
  excludes `config.yaml` and `config.yml` at the flows root only.
- Running children of an external-suite run stop when the run fails or is
  interrupted.
- A baseline treats directories, FIFOs and sockets as unavailable and refuses
  files of 2 GiB or more.
- Verification clears `TIA_FRESH` for the selective phase, inherited or passed
  in `environment`. The full phase sets it to `1`. The selection audit uses the
  planner's own kernel. A malformed snapshot or plan fails verification with an
  `invalid TIA verification snapshot` message. `certify execute --spec` decodes
  the spec and fails on a malformed one.
- With `@effect/vitest`, coverage of a layer's construction and finalizers
  belongs to every test of the file, so editing a module a layer uses selects
  them all.
- With `@effect/vitest`, a detached fiber (`Effect.forkDetach`) that finishes
  while a later test runs is no longer charged to that test. The modules it
  touches belong to the whole test file, so editing one selects every test of
  the file. A run that replays the forking test keeps that evidence, so the
  module stays known to the graph and `tiacore verify` agrees between its
  phases. Tiacore finds the forking test through the async context Effect 4
  keeps for each fiber, on Node.js. Work that is not an Effect fiber, such as a
  timer callback, is still charged to the test that is running.
- The Python and Go SDKs reproduce every protocol vector and share the
  TypeScript planner's reasons, check order and glob subset. They also fix
  `build` and `dist` paths, root-level packages and the `dependsOn` closure.
- The Python SDK (`tiacore-pytest`) takes the package version, 2.0.0. The Go SDK
  has no version of its own.
- A CLI crash writes a crash report, as a library call already did. A report
  directory keeps the 20 newest reports.
- Baseline capture and change detection start fewer git processes. One
  `git rev-parse` answers both HEAD and the repository top, so a cold prepare or
  commit in a git project starts three git processes where 1.x started five. A
  HEAD that has not moved since the stored baseline is no longer checked for
  ancestry. The answers are the same.
- Exporters flush when the process ends or half a second after the last library
  run. Before, a process with `TIACORE_DEVTOOLS` or an OTLP URL did not end on
  its own, and the trace and metrics files were written only on dispose.
- A bad `TIA_VERIFICATION_DIRECTORY` or `TIA_VERIFICATION_PHASE` fails a run
  when it starts (`prepare`, or the Vitest plugin at run start). Before, the run
  executed its tests and saved its graph, and the commit then rejected. A commit
  writes only to the target read at the start, whatever the process environment
  holds by then.

### Fixed

- Node runner on Node 22.12 to 22.14, where `node:test` cases cannot be
  discovered without running them: each test file now runs whole in its own
  child, and re-running affected cases runs their files whole too. Before, one
  child ran every file and a case depended on everything that run touched, so a
  selective and a full run recorded different evidence and `tiacore verify`
  failed.
- Evidence events are written under a temporary name and renamed, so a reader
  never sees a partial event.
- Waiting for the commit lock can be interrupted. Before, an interrupted commit
  waited until it took the lock or timed out, up to 10 seconds.
- The runtime planner missed tests in `__tests__` directories.
- The Vitest plugin kept the coverage templates of every file version it had
  transformed in the same process.
- Only the first Vitest instance in a process got the tiacore reporter. A later
  one, such as a second `createVitest` call, shared the first one's run state,
  ran its plan and committed nothing. Each instance now has its own reporter and
  run state, and instances on one cache directory commit through its lock and
  merge. The projects of one instance still share one reporter. Overlapping
  instances that run Browser Mode on Vitest 4 on the same root and cache
  directory are a known limit.
- A refused or oversized artifact response, or Playwright source-map response,
  kept its connection open.
- A file that was re-instrumented during a run lost counter increments.
- Results of test files that no longer exist were replayed and counted.
- A stale state lock was removed and recreated, which raced other waiters. It is
  now renamed away and its owner checked.
- A `__proto__` coverage key in a schema-3 graph replaced a prototype. Such a
  graph is rejected.

## 1.2.1 - 2026-10-25

### Added

- Supported Vitest 5 alongside Vitest 4.1. The `vitest` peer range is now
  `>=4.1.0 <6.0.0`.

### Changed

- With Vitest 5, the plugin turns off `fsModuleCache` and `sharedViteServer`
  unless the configuration sets them. A cached transform skips tiacore's
  coverage instrumentation, and a shared Vite server skips the plugin's
  per-project setup. An explicit `fsModuleCache: true` still fails safe to a
  full run, as before.
- Updated runtime dependencies within their ranges, including
  `es-module-lexer` 3.

## 1.2.0 - 2026-10-24

### Breaking changes

- Renamed the package from `@usescherie/tiacore` to `@lucasacoutinho/tiacore`.
  Update imports, configuration, and `trustedDependencies` entries to the new
  scope. No public consumers of the old name exist; it was only distributed
  through a private registry and VCS revisions. Earlier entries in this file use
  the new name.
- Renamed the Go module to `github.com/lucasacoutinho/tiacore` and the artifact
  schema `$id`s to `https://lucasacoutinho.github.io/tiacore/schemas/`.

### Changed

- Licensed tiacore and the pytest SDK under Apache-2.0 and added a `NOTICE`
  file.
- Moved the repository to `github.com/lucasacoutinho/tiacore`.
- Replaced private registry publication (`publish:private`) with public npm
  publishing through npm trusted publishing (OIDC) with provenance.

## 1.1.0 - 2026-10-11

### Added

- Added a standalone Go SDK and CLI that records filesystem baselines, maps
  native package dependencies to protocol-v1 package suites, selects affected
  packages, and fails safely to the full Go suite when evidence is missing or
  incompatible.

### Changed

- Qualified the Go adapter without overstating replay: `go test` retains
  ownership of workers and its native build/test cache, while tiacore stores
  only dependency and baseline evidence.
- Moved the JavaScript runtime graph to schema 4 and the runtime store to
  version 2. Each file's static Istanbul maps are now stored once in
  `TiaRuntimeGraph.coverageMaps`, and per-test and collection coverage keep only
  advanced counters. Stored state for a 96-test synthetic project drops from
  229.5 MB to 0.8 MB with identical edges, results, and reconstructed coverage.
  Existing caches are not read; the first run after upgrading records a full
  baseline.
- Graph digests now come from the segmented store's manifest generation, and
  artifact publication and verification snapshots write graphs piece by piece,
  so no step serializes a whole graph into one string. Artifact `graph.json`
  keeps the schema-3 layout and 20 MiB limit; restore converts it.

### Fixed

- Stopped the Vitest adapter from sending and retaining full Istanbul maps for
  every test. Workers now report only advanced counters and the file's
  instrumentation hash. The main process keeps one copy of each file's
  statement, function, and branch maps from its own instrumentation, rebuilds
  identical graph coverage at the end of the run, and removes tiacore metadata
  from Vitest tasks once recorded. Per-test task metadata no longer grows with
  source size, and main-process memory no longer grows with every test file.
- Because the main process now owns the static maps, a run that executes code
  tiacore did not instrument in that run leaves the graph unchanged with a
  warning. Vitest's `experimental.fsModuleCache` can cause this by serving
  cached transforms; disable it while TIA records.

## 1.0.2 - 2026-07-31

### Changed

- Added Archer architecture checks for tiacore's source layers, entry points,
  dependency cycles, module resolution, and source size.
- Extracted shared engine contracts so replay types no longer depend on the
  engine facade that imports them.

### Fixed

- Canonicalized native `node:test` file URLs and real paths before recording
  per-test dependencies. This preserves precise selection on Windows and on
  macOS temporary directories that resolve through `/private`.
- Kept CommonJS `node:test` discovery independent of release-specific
  module-hook condition shapes and built-in redirection behavior.
- Supplemented native `node:test` coverage with V8 child-process data when
  Node's coverage event omits executed modules.
- Kept browser-installed Playwright tests in their dedicated compatibility job
  and isolated the Yarn package-install fixture from the repository project.
- Allowed Python release builds to resolve their build backend on fresh runners
  instead of requiring a pre-populated local package cache.

## 1.0.1 - 2026-07-31

### Changed

- Upgraded the development compiler to TypeScript 7.0.2 and the default Vite
  integration fixtures to Vite 8.2.0 with `@vitejs/plugin-react` 6.0.5.

## 1.0.0 - 2026-07-31

### Added

- Added independent shadow verification of selective runs. Verification now
  derives required tests from the before/after dependency-graph union and
  reports selection misses, false-negative rate, and precision.
- Added signed, provider-neutral baseline artifacts with Ed25519 producer
  attestations, bounded claims, lineage, expiry, and promotion policy. Shared
  artifacts are rejected by default unless their producer is trusted.
- Added the stable TypeScript adapter API at `@lucasacoutinho/tiacore/adapter`.
  Third-party runners implement discovery and execution behind the single
  `tia()` factory while tiacore owns planning, replay, verification, artifacts,
  and persistence.
- Added explicit public version constants for the TypeScript adapter, artifact
  attestation and manifest, verification snapshot and receipt, runner-neutral
  protocol, and adapter conformance contracts.

### Changed

- Replaced the monolithic local runtime graph with an atomic bounded manifest
  and content-addressed record buckets. Small updates reuse unchanged objects;
  invalid or incomplete state fails closed and rebuilds safely.
- Qualified the supported JavaScript adapters across their failure paths and
  expanded Linux, Windows, macOS, Bun, native Node, and Chromium Browser Mode CI
  gates. Native runners retain their own parallelism and resource control.
- Added repository-wide Oxfmt and Oxlint checks to the default local and CI
  quality gate.
- Declared the documented package entry points and versioned wire formats as the
  stable 1.x compatibility surface. Internal storage layout remains rebuildable
  implementation detail.

### Fixed

- Prevented k6, Maestro, and Gradle failures from promoting partial state.
- Prevented failed Playwright specs from being replayed as passing cached work.
- Treated failed or missing Gradle JUnit results as incomplete execution even
  when the Gradle process exits successfully.
- Made the documented fresh release gate independent from record/replay tests
  that intentionally override inherited `TIA_FRESH` behavior.
- Shipped the Istanbul declaration packages required by strict TypeScript
  consumers and qualified the generated npm tarball in a clean project.

## 0.5.0 - 2026-07-31

- Replaced the hand-written executable argument parser with Commander 14 and
  moved k6 and Maestro command declarations into their adapter modules.
- Added the `@lucasacoutinho/tiacore/evidence` correlation SDK and Playwright
  request propagation so browser tests can own files executed by API and worker
  processes.
- Added an adapter-owned Gradle/JUnit entry point and CLI namespace for Java and
  Kotlin test-class selection, native Gradle execution, and JUnit completion
  validation.
- Added bounded executable certification and monorepo-scale protocol regression
  coverage using the existing Vitest Bench harness.

### Added

- Added differential verification through `tiacore verify` and
  `@lucasacoutinho/tiacore/verification`. It compares a normal selective run
  with a fresh full run across every participating runner and emits a
  machine-readable receipt for outcomes, dependency evidence, complete coverage
  evidence, executed and replayed counts, fallbacks, and measured speedup.
- Added provider-neutral artifact publishing through
  `@lucasacoutinho/tiacore/artifacts` and `tiacore artifacts publish|promote`,
  with custom sinks, filesystem output, SHA-256 integrity, source and parent
  lineage, explicit trust state, and coverage-aware promotion refusal.
- Added runtime baseline provenance and per-target selection decisions to run
  plans and replay lifecycle events, with bounded human-readable explanations
  across Vitest, Playwright, Node, and Bun.

### Changed

- Isolated package subpath shims and the CLI launcher under `src/entries`,
  leaving `src/index.ts` as the only source-root file.
- Replaced the monolithic README with a concise project overview and focused
  guides for setup, configuration, CI, parallelism, shards, and worktrees.

## 0.4.1 - 2026-07-31

### Fixed

- Ignored Bun's transient `.bun-build` files and failed closed instead of
  throwing when a relevant file becomes unreadable during a concurrent baseline
  snapshot.

## 0.4.0 - 2026-07-31

### Added

- Added an explicit `@lucasacoutinho/tiacore/vitest` entry point while
  preserving the root Vitest compatibility export.
- Added `@lucasacoutinho/tiacore/workspace` and `tiacore run` for bounded
  parallel command and adapter lanes with dependencies, fail-fast behavior, and
  resource locks.

### Changed

- Reorganized implementation code into protocol, engine, adapter, integration,
  orchestration, CLI, and public-contract boundaries.
- Grouped tests by unit and integration domain while retaining real runner and
  package fixtures.
- Centralized runtime lifecycle preparation across the runner-neutral core and
  Vitest adapter.

## 0.3.1 - 2026-07-30

### Fixed

- Scoped direct changed-test selection to each custom, Node, or Bun runner's
  declared test inventory so unrelated suites cannot leak across lanes.

## 0.3.0 - 2026-07-30

### Added

- Runtime test impact analysis for Vitest, Playwright, `node:test`, and
  `bun:test`.
- A versioned runner-neutral protocol, deterministic planner and merger,
  portable CLI, Maestro flow adapter, and k6 profile/import adapter.
- Per-test runtime dependency and Istanbul coverage graphs with cached replay.
- Exact Vitest case selection, conservative concurrent-test handling, Browser
  Mode, React Testing Library, lazy imports, asset edges, and multi-project
  support.
- Playwright file selection from browser source maps, lazy route chunks, and
  transitive spec/fixture imports while preserving native projects and workers.
  Chromium traces executed V8 ranges through large bundle maps; other engines
  retain conservative map-level attribution.
- Git and filesystem baselines, worktree-safe caches, transactional
  multi-process graph updates, and bounded runner parallelism.
- Provider-neutral artifact restoration, GitHub Actions discovery, shard
  fragments, and merged full-suite coverage.
- Framework adapters for runtime-selected database migrations and views.
- Native coverage configuration parity for include/exclude, zero-hit sources,
  cleaning, failed-test reporting, watermarks, reporter tuples, and thresholds.
- Compatibility and failure-injection suites for supported runtimes, Vite
  versions, package managers, workers, writers, shards, artifacts, and paths.
- ESM and CommonJS runtime and declaration exports for every public entry point.
- Provider-neutral private npm publication with an explicit public-registry
  refusal, plus generated-output-free VCS installs.
- Reproducible Bun VCS source builds that temporarily bootstrap the
  package-locked development toolchain before compiling uncommitted distribution
  output without shadowing consumer peer dependencies.

### Changed

- Completed the pre-release `tiacore` rename across reporter metadata,
  cross-process environment variables, Playwright attachments, shared symbols,
  fixtures, and test infrastructure. No legacy alias is retained because no
  tagged release or known consumer uses the old identifiers.
- Made protocol v1 bounded and canonical. Runtime validation now rejects unknown
  fields, duplicate relations, dependency cycles, unsafe paths, and oversized
  collections. Shipped schemas, an artifact-envelope validator, and
  language-independent golden planning and rejection vectors.
- Renamed the JavaScript-only cache type to `TiaRuntimeGraph` and documented its
  boundary from the portable `TiaImpactGraph` protocol.
- Added a capability-scoped adapter conformance catalog, strict certification
  receipt, public validation API, schema, and `tiacore certify adapter` CLI.
- Added executable `tia(options).run()` paths for k6 and Maestro with
  resource-lock scheduling and success-gated graph promotion.
- Added explicit subprocess ownership mappings and shared those framework edges
  with the Playwright runner for backend, database, and view sources.
- Added direct GitLab CI artifact discovery and a bounded, authenticated HTTP
  manifest provider suitable for Buildkite, Jenkins, and signed object-storage
  URLs.
- Added the first non-JavaScript SDK: a dependency-free Python pytest adapter
  certified against the shared protocol vectors and real file-selection
  fixtures.
- Added Python 3.10, 3.12, and 3.13 compatibility jobs and made the proprietary
  release gate build both npm and Python distributions.

### Known boundaries

- `thresholds.autoUpdate` is enforced but does not rewrite configuration.
- Code executed only in external subprocesses cannot be attributed
  automatically; stable ownership can be declared with a subprocess mapping.
- Watch mode and explicit Vitest selection flags remain owned by Vitest.
- Playwright sources without usable maps or direct project URLs remain unknown
  and conservatively expand to the full configured suite.
