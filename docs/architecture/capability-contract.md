# Adapter capability contract

An adapter's capability level specifies the evidence it collects, what it can
select, and what it can replay.

## Supported adapters

The Rust engine selects work at the granularity each adapter supports. Only the
runtime adapters replay cached test outcomes.

| Runner            | Entry point                                      | Selection and evidence                                                             |
| ----------------- | ------------------------------------------------ | ---------------------------------------------------------------------------------- |
| Vitest            | `@lucasacoutinho/tiacore/vitest`                 | Test cases with runtime dependencies. Concurrent cases can require a whole file.   |
| Playwright        | `@lucasacoutinho/tiacore/playwright`             | Spec files with browser and fixture dependencies.                                  |
| `node:test`       | `@lucasacoutinho/tiacore/node`                   | Named cases with per-case or file-level runtime dependencies.                      |
| `bun:test`        | `@lucasacoutinho/tiacore/bun`                    | Test cases with isolated LCOV observations.                                        |
| Go                | `tiacore go`, `sdks/go`                          | Packages, including compile-only packages, from `go list` and local imports.       |
| Python (pytest)   | `tiacore-pytest`, `pytest --tia`                 | Test files with traced dependencies and static imports.                            |
| Cargo             | `tiacore cargo`                                  | Workspace packages with transitive dependencies from `cargo metadata`.             |
| Gradle with JUnit | `tiacore gradle`                                 | Test classes linked to Java and Kotlin sources. JUnit XML reports supply outcomes. |
| Maestro           | `tiacore maestro`                                | Flows linked by `runFlow`, `runScript`, and `addMedia` references.                 |
| k6                | `tiacore k6`                                     | Profiles and their transitive local imports.                                       |
| Custom adapters   | `@lucasacoutinho/tiacore/adapter` or protocol v1 | Test cases with runtime observations or suites with declared dependencies.         |

## Runtime TIA

A runtime TIA adapter records executed dependencies per test case, selects
affected cases, reruns previous failures, and reuses cached outcomes. Coverage
reconstruction is a separate capability.

Vitest, `node:test`, and `bun:test` implement this level. Node.js 22.12 through
22.14 records a shared dependency set for cases in the same file. Selection on
those versions uses the shared evidence, while replay still addresses named
cases.

A custom JavaScript or TypeScript runner can use
[`@lucasacoutinho/tiacore/adapter`](../guides/custom-adapters.md). Certification
requires evidence from the adapter's own test runs.

## Observed file TIA

An observed-file adapter records runtime evidence and selects whole test files.
It can supplement that evidence with fixture or import relationships.
Observed-file selection alone provides neither test-case replay nor
reconstructed full-suite coverage.

Playwright and pytest select whole files. Chromium records executed JavaScript
ranges through source maps. Other browser engines use broader source-map
evidence. The pytest SDK traces collection, setup, test execution, and teardown.
It merges these observations with imports found in the Python source.

## Static impact selection

The Go, Cargo, Gradle, Maestro, and k6 adapters map sources and configuration
files to suites without running the tests. Gradle passes selected class names to
`--tests`. If k6 cannot resolve the local import graph, it runs all allowed
profiles.

A custom adapter can supply the same kind of graph through
[protocol version 1](../protocol/protocol-v1.md). A cached suite in a static
plan has reusable dependency evidence. The plan carries no cached runner
outcome.

## Unsupported runners

tiacore ships no Jest adapter. A workspace lane can schedule Jest as a command.
A custom adapter can provide runtime selection and replay if it meets the
[TypeScript adapter contract](../guides/custom-adapters.md).

## Rules shared by every level

- An unknown executable change selects the full authorized suite by default.
- Failed tests and suites cannot count as cached successes.
- Incomplete, corrupt, incompatible, or conflicting graphs cannot authorize a
  skip.
- Runtime adapters that own baseline discovery use a filesystem snapshot when
  Git cannot provide a usable commit.
- Resource locks constrain scheduling. Dependency edges require separate
  evidence.

The machine-readable contract for Vitest, Playwright, `node:test`, and
`bun:test` is
[`adapter-capabilities-v1.json`](../protocol/capabilities/adapter-capabilities-v1.json).
The schema is
[`tiacore-adapter-capabilities-v1.schema.json`](../protocol/schemas/tiacore-adapter-capabilities-v1.schema.json).

## Qualification

The Vitest suite exercises Node.js, jsdom, React Testing Library, Browser Mode,
coverage, reporters, and shards. Playwright tests use Chromium to exercise
browser dependencies, cross-process evidence, and selective spec execution. The
Node and Bun suites exercise the native test runners.

The [CI workflow](../../.github/workflows/ci.yml) runs the JavaScript test
matrix on Ubuntu with Node.js 22.12, 24, and 26. It also builds the addon for
five targets. A native build demonstrates that the addon compiles for that
target. Runner behavior requires record and replay evidence on the target.
