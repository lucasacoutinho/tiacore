# Public API

`package.json` declares 15 exports, including the root, the Playwright reporter
subpath, and `./package.json`. The package uses ESM. Public APIs return plain
values and Promises and expose TypeScript interfaces and types. Files below
`dist/` and `src/` are internal.

## Native addon loading

The root tarball contains the JavaScript entry points and declarations. npm
selects an optional platform package using the operating system, architecture,
and, on Linux, C library. Each platform package exports its addon at `.` and its
executable at `./bin`.

| Platform               | npm platform package                      |
| ---------------------- | ----------------------------------------- |
| Linux x64 with glibc   | `@lucasacoutinho/tiacore-linux-x64-gnu`   |
| Linux arm64 with glibc | `@lucasacoutinho/tiacore-linux-arm64-gnu` |
| macOS arm64            | `@lucasacoutinho/tiacore-darwin-arm64`    |
| macOS x64              | `@lucasacoutinho/tiacore-darwin-x64`      |
| Windows x64            | `@lucasacoutinho/tiacore-win32-x64-msvc`  |

A nonempty `TIACORE_NATIVE_BINDING` takes precedence over platform lookup. Its
value is a path to a compatible `.node` binary. The loader resolves a relative
path against the process's working directory and caches the first successful
load.

### Standalone CLI

The standalone Rust CLI can run `doctor` and `protocol plan` without Node.js.
Its path within the platform package is `bin/tiacore`, or `bin/tiacore.exe` on
Windows. Local builds place the executable at that path under `native/`.
`npx tiacore` uses the root package's Node.js entry point. The
`@lucasacoutinho/tiacore/core` entry point exports `resolveNativeCliPath()`.

## `@lucasacoutinho/tiacore`

Remains a compatibility alias for `@lucasacoutinho/tiacore/vitest`. It exports
named and default `tia(options?)`, the Vitest plugin factory. The root exports
the following public types.

- Plugin, coverage, framework, artifact, and replay options.
- Filesystem, GitHub Actions, GitLab CI, HTTP manifest, and custom artifact
  provider types.
- Coverage thresholds, watermarks, and reporter tuples.
- Replay lifecycle events and framework edge contexts.

All runner factories use the name `tia`.

## `@lucasacoutinho/tiacore/vitest`

The explicit Vitest entry point. It has the same named and default `tia()`
factory and public option types as the root compatibility export. New Vitest
configurations should prefer this path.

## `@lucasacoutinho/tiacore/node` and `@lucasacoutinho/tiacore/bun`

Each exports named `tia(options?)`, returning a `TiaRunner` with an asynchronous
`run()` method. Both share `TiaRunnerOptions` and `TiaRunnerResult`.

## `@lucasacoutinho/tiacore/evidence`

Exports named `tia(options?)`, returning a `TiaEvidence` correlation client. It
creates bounded correlation IDs and headers, carries correlation through
asynchronous service code, records project-relative files atomically, and
collects evidence emitted by other processes. Playwright uses the same API to
join a browser test with API or worker files reached by that test.

The default request header is `x-tiacore-correlation-id`. Set
`TIA_EVIDENCE_DIRECTORY` for all participating processes and optionally
`TIA_EVIDENCE_HEADER` when a deployment requires a different header. Evidence is
inert unless a directory is configured by the runner or application.

## `@lucasacoutinho/tiacore/playwright`

This entry point exports three overloads of `tia()`.

- `tia(baseTest)` returns a Playwright fixture that records browser source-map
  dependencies.
- `tia()` returns the reporter tuple for `reporter`.
- `tia(options)` returns a `TiaPlaywrightRunner` with an asynchronous `run()`
  method.

Public types include `TiaPlaywrightOptions`, `TiaPlaywrightResult`, and the
reporter tuple. Selection is conservative and file-level. Normal Playwright
workers, retries, projects, and dependency projects remain runner-owned. The
optional `name` assigns an independent graph to a lane when multiple lanes share
one Playwright config. Chromium uses executed JavaScript ranges for source-map
attribution. Other browser engines use conservative map-level attribution.
`frameworks` accepts the same database, view, subprocess, and custom edge
adapters as Vitest so browser specs can own backend or external-service files.

## `@lucasacoutinho/tiacore/playwright/reporter`

The default export is the Playwright reporter. The reporter tuple from `tia()`
references this subpath.

## `@lucasacoutinho/tiacore/core`

Exports `TiaCore`, `TiaCoreOptions`, and `TiaObservation` for authors building a
runner adapter. Callers prepare a run plan, execute the selected work, and
commit normalized observations. They must preserve whole-file fallback and
failed-test rerun semantics.

`resolveNativeCliPath(): string` returns the absolute path to the standalone
Rust CLI. A nonempty `TIACORE_NATIVE_CLI` takes precedence. Relative overrides
resolve from the process's working directory. Without an override, the resolver
checks the local build and the Git dependency build, then resolves the matching
platform package's `./bin` export. It throws if no binary can be resolved.

`RunPlan`, `RunPlanBaseline`, and `RunPlanDecision` describe the runtime
selection receipt. Baseline data distinguishes a local graph from a restored
artifact and includes its provider, artifact identifier, baseline kind, and
commit when available. Decisions identify a full run, exact test case, or whole
test file and list the reasons that selected it. `formatRunPlanDetails()` turns
that data into bounded human-readable log lines.

Custom adapters should set `testFiles` to their project-relative suite paths or
globs. A changed test outside that inventory is not scheduled directly, while an
observed dependency edge from that file can still invalidate an in-scope test.
This keeps multiple runners and acceptance lanes isolated in one repository.

`TiaRuntimeGraph` and `TiaRuntimeGraphPartition` describe the persisted runner
cache. They are public so adapter authors can inspect a successful commit, but
their schema is not the portable language contract. A schema change may force a
safe cache rebuild.

The runtime graph is an in-memory contract. Its on-disk representation is a
segmented, content-addressed state store and is not a public file-layout API.
Since graph schema 4, `testCoverage` and `collectionCoverage` hold only the
counters each test advanced. Each file entry names its static Istanbul maps in
`coverageMaps`, which stores every map once. See the
[architecture overview](architecture/overview.md).

It also exports the runner-neutral `createImpactPlan()` and
`mergeImpactGraphs()` functions plus protocol types.

## `@lucasacoutinho/tiacore/adapter`

Exports named `tia(definition, options?)`, `TiaAdapter`, adapter API version 1,
and its discovery, catalog, execution, observation, option, and result types.
This is the stable extension boundary for a TypeScript runner that provides
runtime test-case evidence and cached outcomes.

Discovery returns stable test IDs and project-relative files without executing
test bodies. Execution receives the selected cases and returns complete per-test
dependency observations. Missing selected results, incomplete runs, duplicate
IDs, or invalid paths prevent graph commit. The adapter keeps native control of
workers and retries while the shared runtime owns baseline capture, planning,
artifacts, replay, verification, and transactional persistence.

See the [adapter guide](guides/custom-adapters.md) for the complete contract and
reference implementation.

## `@lucasacoutinho/tiacore/artifacts`

Exports named `tia(options)`, `TiaArtifactPublisher`, the filesystem sink
factory, artifact attestation helpers, and provider-neutral publisher, sink,
manifest, lineage, trust-policy, and receipt types. `publish()` accepts a
complete graph or a valid partition. `promote()` accepts only a complete
non-partition graph and can require complete coverage.

The publisher creates a bounded ZIP with an Ed25519 attestation, records its
byte size and SHA-256 digest, and emits an HTTP-manifest-v1 document with source
baseline, parent artifacts, producer, and run ID. Consumers reject unsigned
artifacts by default and can restrict key IDs, producers, age, baseline source,
and promotion state. The built-in filesystem sink produces files for any CI
upload mechanism. A custom sink only implements `put()` and can target object
storage or a CI-native artifact API.

The filesystem sink bounds its directory. `TiaFilesystemArtifactSinkOptions`
(`filesystem` on the publisher options, or the argument of
`createFilesystemArtifactSink`) takes `retention`:

```ts
interface TiaArtifactRetentionOptions {
  keep?: number // newest archives to keep, default 20
  maxAgeDays?: number // also delete archives older than this, default none
}
// retention?: TiaArtifactRetentionOptions | false   (false keeps everything)
```

After it writes `manifest.json`, the sink deletes `tiacore-<digest>.zip` files
beyond the policy. It never deletes an archive the manifest lists, the newest
unexpired promoted archive of each runner and fingerprint, or an archive written
in the last 10 minutes. A `keep` that is not a positive integer, or a
`maxAgeDays` that is not a positive number, throws when the publisher or sink is
created. The CLI exposes `--keep`, `--max-age-days` and `--no-prune`. See
[CI and parallelism](guides/ci-and-parallelism.md#retention-of-the-artifact-directory).

The CLI exposes `publish` and `promote`.

```sh
tiacore artifacts publish --cache-dir .tia/node \
  --artifact-id build-42 --run-id pipeline-42 \
  --signing-key-id release-2026

tiacore artifacts promote --cache-dir .tia/node \
  --artifact-id release-42 --run-id pipeline-42 --require-coverage \
  --signing-key-id release-2026
```

## `@lucasacoutinho/tiacore/protocol`

Exports the versioned runner-neutral graph, suite, observation, change, policy,
plan, and artifact-envelope types. It also exports portable path normalization,
strict graph and artifact validation, and the version 1 resource limits. Paths
stored in the protocol are project-relative with forward slashes.

The protocol graph is `TiaImpactGraph`. It never contains JavaScript coverage or
cached native test results.

## `@lucasacoutinho/tiacore/conformance`

Exports the adapter scenario catalog, receipt types, strict receipt parser, and
`certifyAdapterReceipt()`. A receipt declares its capability level and optional
features. Certification requires every scenario that applies to those claims,
passing evidence, and at least one assertion per scenario.

The CLI validates certification receipts with `certify adapter`.

```sh
tiacore certify adapter --receipt adapter-certification.json
```

## `@lucasacoutinho/tiacore/workspace`

Exports named `tia(options)`, `TiaWorkspaceRunner`, and workspace lane and
result types. A lane defines exactly one command or runner, optional
dependencies, and optional resource locks. Independent lanes run concurrently up
to the configured bound. Matching locks serialize lanes, failed dependencies
block downstream lanes, and `failFast` blocks pending work after the first
failure.

The workspace coordinator does not merge runner graphs or reinterpret cached
results. Each adapter remains responsible for its own impact plan and native
parallelism.

## `@lucasacoutinho/tiacore/verification`

Exports named `tia(options)`, `TiaVerifier`, and the verification receipt,
snapshot, phase, runner, and issue types. The verifier executes the supplied
command selectively, then executes it again with `TIA_FRESH=1`. It compares
complete outcomes and dependency graphs, plus coverage graphs when the runner
declares complete coverage evidence. A `coverage-mismatch` issue includes
`differences`: the first 8 triples of test file, source file, and counter kind
(`statement`, `function`, or `branch`). It independently derives the tests
required by each change from the prior baseline and the graphs recorded by both
phases, and fails when the selective phase omitted any of them.

Receipts include selection accuracy, per-runner phase metrics, and a performance
summary with executed, replayed, and fallback counts, wall-time savings,
execution reduction, and measured speedup.

The CLI exposes the same comparison through `verify`.

```sh
tiacore verify --output .tia/verification.json -- npm test
```

Put the test command after `--`. Without it, options meant for the test command
are read as `tiacore verify` options and rejected.

The Vitest, Node, Bun, Playwright, and TypeScript adapter runners each write an
isolated phase snapshot. A missing or duplicate runner snapshot fails
verification, so a command may safely cover multiple Vitest configurations or
heterogeneous workspace lanes.

`TiaVerificationSnapshot.baseline` optionally contains
`TiaVerificationBaselineEvidence`, which holds the prior graph's `edges`,
`testEdges`, and optional `failedTestIds`. The audit uses it when the run's
graph update removes a dependency or changes a cached failure.

A snapshot without `kind` or with `kind: 'runtime'` uses the runtime graph. A
custom protocol adapter can write a `TiaProtocolVerificationSnapshot` with
`kind: 'protocol'`, an impact graph, a plan, executed suite IDs, and
`suiteOutcomes`. The receipt labels these entries `unit: 'suite'`. A command
that produces no snapshots fails with `snapshot-invalid`. See
[Differential verification](guides/verification.md).

`--artifacts <dir>` keeps snapshots in `<dir>/run-XXXXXX/selective/` and
`<dir>/run-XXXXXX/full/`.

## `@lucasacoutinho/tiacore/package.json`

Exports the package manifest. The `tiacore` executable is declared separately in
`bin` and runs `dist/entries/cli.js`.

## Compatibility policy

Published releases follow Semantic Versioning for documented entry points,
TypeScript APIs, configuration, CLI behavior, and versioned wire contracts. The
[2.x to 3.0 migration guide](migration/2.x-to-3.0.md) lists the changes in this
major release.

Protocol version 1, TypeScript adapter API version 1, adapter conformance
version 1, artifact attestation and manifest version 1, verification snapshot
version 1, and verification receipt version 2 are frozen contracts. Additive
fields must remain optional to older consumers. An incompatible wire change
requires a new contract version.

The segmented runtime-store layout is internal. A minor release may replace it
and force a conservative full-suite rebuild, but must never reinterpret invalid
or incompatible state as trusted evidence. Portable graphs and artifacts remain
strictly validated before reuse.
