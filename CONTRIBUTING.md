# Contributing

## Set up the checkout

Use Node.js 24 or 26 and a stable Rust toolchain with Clippy and rustfmt.
Install Bun 1.4.4 and Chromium to run the Bun and Playwright suites. Both suites
skip when their runtime is absent.

```sh
npm ci
npx playwright install chromium
npm run gate
```

`gate` runs Oxfmt, Oxlint, the TypeScript check, Vitest, and Archer. The test
build compiles the native addon for the host. Archer checks imports in `src/`
against [`archer.config.ts`](archer.config.ts). The
[architecture overview](docs/architecture/overview.md) describes each layer.

## Run focused checks

| Command                             | What it checks                                                                                               |
| ----------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| `npm run check:architecture`        | Archer import boundaries and source rules.                                                                   |
| `npm run check:package`             | Package build, Publint, and Are The Types Wrong.                                                             |
| `npm run check:platform-packages`   | Offline installation of the root npm package and the host platform package.                                  |
| `npm run check:standalone-archives` | Host archive checksum, extracted CLI, and installer on Linux and macOS.                                      |
| `npm run check:rust`                | Rust formatting, Clippy, and workspace tests excluding `tiacore-ephyra`.                                     |
| `npm run check:go`                  | Go SDK tests against the native CLI with `go test -race`, followed by `go vet`.                              |
| `npm run check:python`              | Python SDK tests with the native CLI. Install pytest to include plugin integration tests.                    |
| `npm run check:anneal`              | Anneal checks the scalar crate against Lean 4 specs. CI requires an untainted Receipt v3 from `linux_bwrap`. |
| `npm run check:verus`               | Verus checks `tiacore-core`.                                                                                 |
| `npm run check:proofs`              | Lean proofs, selection vectors, and Rust differential fuzzing.                                               |
| `npm run test:ephyra`               | Ephyra generator checks and coverage-guided properties.                                                      |
| `npm run test:tear`                 | Tear simulation suites for the Rust host and TypeScript runners.                                             |
| `npm run check:perf`                | Performance regression tests.                                                                                |

Use the tool versions and setup in [the CI workflow](.github/workflows/ci.yml)
for Anneal, Verus, Ephyra, and Tear. Install the Lean toolchain pinned in
[`proofs/lean-toolchain`](proofs/lean-toolchain) for `check:proofs`.

## Benchmarks

`npm run check:perf` checks cold-start and planning budgets against 1.x. It also
times graph updates with the same 4,096 cases spread across 16 and 512 files to
catch repeated scans. To measure a change, run `npm run bench`. It prints the
timing results and exits successfully when every workload runs.

```sh
npm run bench                                   # every workload, 7 rounds
npm run bench -- --list                         # the workloads and what they time
npm run bench -- --only vitest,store            # some workloads (comma separated)
npm run bench -- --rounds 15                    # more rounds, tighter medians
npm run bench -- --save .bench/before.json      # keep the raw samples
npm run bench -- --compare .bench/before.json   # print the change against a saved run
```

If `dist/` is current, run `node --expose-gc test/perf/bench.ts` to skip the
build. Save raw samples under `.bench/`. To compare revisions, run `--save` on
the first checkout and `--compare` on the second.

The workload list comes from
[`test/perf/bench/index.ts`](test/perf/bench/index.ts). Run
`npm run bench -- --list` to print the current names and descriptions.

| Workload   | Measures                                                                              |
| ---------- | ------------------------------------------------------------------------------------- |
| `cold`     | Prepare and commit without a stored graph in repositories with 40 and 400 test files. |
| `warm`     | Prepare with a stored graph and one changed file in the same and in a new process.    |
| `vitest`   | Plain, record, and one-change replay runs of a generated Vitest project.              |
| `async`    | The same Vitest runs with 16 concurrent Promise chains per test.                      |
| `protocol` | Graph decoding and `createImpactPlan` on 25,000 suites.                               |
| `store`    | First commit, read, one-test update, and small commit on a graph with coverage.       |
| `restore`  | Prepare with a stored graph, with and without an artifact source.                     |
| `cli`      | `tiacore --version` and `plan` on a small catalog and on 25,000 suites.               |

The benchmark runs comparable operations with the published `1.2.1` package
installed as `tiacore-v1`. Metrics ending in `.v1` describe that package. A
`.ratio` divides the current cost by the 1.x cost within each round. A ratio
below 1 means the current run took less time or used fewer resources.

Each metric reports the median, minimum, and median absolute deviation (MAD).
`--compare` reports a win or loss when the median moves by more than twice the
sum of the two MADs. Compare on the same machine with the same Node.js version.
Increase `--rounds` when comparing a small difference.

## Change expectations

- Add a regression test that executes the real runner or framework path where
  practical. Use component tests for atomic-write, merge, parser, and explicit
  failure-injection boundaries.
- Keep the public entry points to the subpaths `package.json` exports. Do not
  import package internals in consumer examples.
- Store cache paths with project-relative forward slashes.
- Treat cache and artifact input as untrusted: validate before use and fail
  closed on incomplete, conflicting, or corrupt data.
- Do not add standalone maintenance scripts. Put executable verification in a
  test, benchmark, package command, or workflow according to its purpose.
- Update `CHANGELOG.md` and public documentation for user-visible behavior.

## Pull requests

Keep changes scoped and explain the failure mode being addressed. Before
requesting review, run `npm run gate` and `npm run check:package`. For changes
to runtime support, update the compatibility claims and the corresponding
checks.

## Prepare a release candidate

1. Match the version in `package.json`, all five `npm/*/package.json` files,
   `Cargo.toml`, `src/core/version.ts`, and
   `test/package/stable-release.test.ts`.
2. Set the PEP 440 version in `sdks/python/pyproject.toml`. For example,
   `3.0.0-rc.2` becomes `3.0.0rc2`.
3. Refresh `package-lock.json` with
   `npm install --package-lock-only --ignore-scripts`. Refresh `Cargo.lock` with
   `cargo check --workspace --exclude tiacore-ephyra`.
4. Run `npm run check:go` and `npm run check:python` to test both SDKs.
5. Run `npm run check:package` to build the CLI. Set
   `TIACORE_SKIP_NATIVE_BUILD=1` for `npm run check:platform-packages` and
   `npm run check:standalone-archives` to reuse that build.
6. Follow the [release process](docs/releasing.md) to check the five standalone
   CLI archives, the Python wheel and source distribution, and `SHA256SUMS.txt`.
