# Adapter capability contract

An adapter's capability level specifies the evidence it collects, what it can
select, and what it can replay.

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

Playwright implements this level. Chromium records executed JavaScript ranges
through source maps. Other browser engines use broader source-map evidence.

## Static impact selection

A custom protocol adapter can discover suites and map source or configuration
files to them without running those suites. In a static impact plan, a cached
suite has reusable graph relationships. The plan carries no cached runner
outcome. See [protocol version 1](../protocol/protocol-v1.md).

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

The machine-readable contract is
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
