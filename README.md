# tiacore

tiacore selects the tests a change can affect. Its Rust engine uses the
dependencies each runner records to select test cases, files, or whole suites.
Adapters that support replay also reuse cached outcomes. Missing or uncertain
evidence triggers a full run.

## Quick start

### Standalone CLI binary

Go, pytest, Cargo, Gradle, Maestro, and k6 need no Node.js installation. Install
the runner and the standalone `tiacore` binary. On Linux with glibc or macOS,
run the installer from a source checkout.

```sh
TIACORE_VERSION=3.0.0-rc.2 sh scripts/install.sh
export PATH="$HOME/.local/bin:$PATH"
tiacore --version
```

The installer checks the tarball against `SHA256SUMS.txt` from
[GitHub Releases](https://github.com/lucasacoutinho/tiacore/releases). For a
manual install, verify the `.tar.gz` or Windows `.zip` against the same file.
Put the extracted `bin` directory on `PATH`.

### Set up Vitest with npm

Use Node.js 22.12 or later in the 22.x line, or Node.js 24 or later.

```sh
npm install -D @lucasacoutinho/tiacore@3.0.0-rc.2
```

Add the plugin to `vitest.config.ts`.

```ts
import { defineConfig } from 'vitest/config'
import { tia } from '@lucasacoutinho/tiacore/vitest'

export default defineConfig({
  plugins: [tia()],
  test: {
    include: ['src/**/*.test.ts'],
  },
})
```

Add `.tia/` to `.gitignore`, then run Vitest.

```sh
npx vitest run
```

The first run records a full baseline. Later runs select affected test cases and
rerun cached failures. With `coverage: true`, tiacore combines fresh and cached
per-test coverage into complete Istanbul reports.

To compare selection against a fresh full run of your test command, run
`tiacore verify`.

```sh
npx tiacore verify --output .tia/verification.json -- npm test
```

The command fails if selection misses a required test or if outcomes,
dependencies, or complete coverage differ. See the
[runner setup guide](docs/guides/getting-started.md) and
[differential verification guide](docs/guides/verification.md).

## Supported runners

The table lists the entry points for 3.0.0-rc.2. Run `tiacore --help` to see
which native commands your binary provides.

| Runner                                 | Entry point                                     | Selection                                                          |
| -------------------------------------- | ----------------------------------------------- | ------------------------------------------------------------------ |
| Vitest                                 | `@lucasacoutinho/tiacore/vitest`                | Test cases, with whole-file fallback for concurrent cases          |
| Playwright                             | `@lucasacoutinho/tiacore/playwright`            | Spec files from browser and fixture evidence                       |
| `node:test`                            | `@lucasacoutinho/tiacore/node`                  | Test cases, with precise discovery on Node.js 22.15 and newer      |
| `bun:test`                             | `@lucasacoutinho/tiacore/bun`                   | Test cases from isolated LCOV observations                         |
| Go (`go test`)                         | `tiacore go`, [Go SDK](sdks/go)                 | Packages from `go list`, including packages without tests          |
| Python (pytest)                        | [`tiacore-pytest`](sdks/python), `pytest --tia` | Test files from traced dependencies and static imports             |
| Cargo                                  | `tiacore cargo`                                 | Workspace packages and their dependencies from `cargo metadata`    |
| Gradle with JUnit                      | `tiacore gradle`                                | Java and Kotlin test classes, with outcomes from JUnit XML reports |
| Maestro                                | `tiacore maestro`                               | YAML flows that reference changed flows, scripts, or media         |
| k6                                     | `tiacore k6`                                    | Profiles that import changed local modules                         |
| Custom JavaScript or TypeScript runner | `@lucasacoutinho/tiacore/adapter`               | Test cases from the adapter's runtime observations                 |

For a custom suite-level adapter, use the
[runner-neutral protocol](docs/protocol/protocol-v1.md). Use
`@lucasacoutinho/tiacore/workspace` to schedule multiple commands or adapters.
Workspace lanes keep their own selection and can declare dependencies and
resource locks.

The optional peers are Vitest `>=4.1.0 <6.0.0`, Vite `>=6.0.0 <9.0.0`, and
Playwright `>=1.46.0 <2.0.0`. The Vitest plugin under Bun is best-effort.

## Runtime

The Rust workspace builds a napi-rs v3 native addon. Thin TypeScript shims
expose the ESM package API. The package has no Effect dependency. Its four
direct npm runtime dependencies are `istanbul-lib-coverage`,
`istanbul-lib-instrument`, `istanbul-lib-report`, and `istanbul-reports`.

Five optional npm packages supply the addon and CLI for Linux x64 and arm64 with
glibc, macOS arm64 and x64, and Windows x64 with MSVC. See
[native addon loading](docs/public-api.md#native-addon-loading) for the
`TIACORE_NATIVE_BINDING` override.

## Cache and CI

tiacore uses Git when available and falls back to filesystem snapshots. Each
worktree gets its own `.tia/` cache by default. The store updates a bounded
manifest and the content-addressed buckets that changed.

CI can restore an ancestral graph from filesystem downloads, GitHub Actions,
GitLab CI, an HTTP manifest, or a custom artifact provider. Shared artifacts
require a trusted Ed25519 producer attestation by default. See
[CI, parallelism, shards, and worktrees](docs/guides/ci-and-parallelism.md).

Finish async work before a test returns. A callback that runs during the next
test can give its evidence to that test and cause a verification mismatch.

## Development and verification

```sh
npm ci
npm run gate
```

`gate` runs format, lint, type, Vitest, and Archer architecture checks. The
[contributor guide](CONTRIBUTING.md) lists the toolchains. The
[architecture overview](docs/architecture/overview.md#verification-boundaries)
describes what each verification command covers.

| Command                | Checks                                                                                                                                                             |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `npm run check:rust`   | Rust formatting, workspace Clippy, and workspace tests excluding `tiacore-ephyra`                                                                                  |
| `npm run check:go`     | Builds the native `tiacore` CLI and runs the `sdks/go` test suite under `-race` and `go vet`                                                                       |
| `npm run check:python` | Builds the native `tiacore` CLI and runs the `sdks/python` unit, tracer, plugin, and verification test suite                                                       |
| `npm run check:anneal` | Anneal checks the Rust MIR of the `#![no_std]` `tiacore-scalar` crate against Lean 4 specs. CI requires an untainted Receipt v3 from `linux_bwrap`.                |
| `npm run check:verus`  | Verus checks `tiacore-core` with SMT. The gate reports 181 verified and 0 errors. CI rejects `external_body`, `admit()`, and `assume()` in the crate source.       |
| `npm run check:proofs` | Builds and audits the Lean 4 proofs in `proofs/Tia/`, checks 500 selection vectors, and compares Rust with Lean on 20,000 generated cases.                         |
| `npm run test:ephyra`  | Checks generators and runs 56 coverage-guided properties in `tiacore-ephyra`.                                                                                      |
| `npm run test:tear`    | Replays pinned tokens in `tear.pins.json` (`--twice`), then runs seven Rust suites and three TypeScript suites (including multi-process concurrent store commits). |

## Documentation

- [Configuration and safety](docs/guides/configuration.md)
- [TypeScript adapter contract](docs/guides/custom-adapters.md)
- [Adapter capability contract](docs/architecture/capability-contract.md)
- [Observability](docs/observability.md)
- [Public API](docs/public-api.md)
- [Architecture](docs/architecture/overview.md)
- [Protocol version 1](docs/protocol/protocol-v1.md)
- [Artifact attestation version 1](docs/protocol/artifact-attestation-v1.md)
- [Migrate from 2.x to 3.0](docs/migration/2.x-to-3.0.md)
- [Migrate from 1.x to 2.0](docs/migration/1.x-to-2.0.md)
- [Release process](docs/releasing.md)
- [Security policy](SECURITY.md)
- [Changelog](CHANGELOG.md)

## License

tiacore uses the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE)
for attribution.
