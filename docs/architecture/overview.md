# Architecture

The Rust engine plans which tests to run and owns the graph it uses to make that
decision. TypeScript adapters call the engine through the napi-rs v3 addon. The
standalone CLI runs the native adapters. The pytest SDK sends dependency graphs
to the CLI through the JSON protocol. If the evidence cannot justify a skip, the
engine selects more work.

## Rust workspace

[`Cargo.toml`](../../Cargo.toml) lists 13 workspace crates.
`cargo metadata --no-deps --format-version 1 | jq '.workspace_members | length'`
reports the count.

| Crate               | Responsibility                                                                                     |
| ------------------- | -------------------------------------------------------------------------------------------------- |
| `tiacore-scalar`    | Dependency-free `#![no_std]` scalar decision functions.                                            |
| `tiacore-core`      | Runtime and protocol selection, replay, coverage windows, graph merge, and verification decisions. |
| `tiacore-wire`      | Runtime and protocol graph types, wire validation, and errors.                                     |
| `tiacore-store`     | Segmented graph storage and updates from runner observations.                                      |
| `tiacore-artifacts` | Archive encoding, attestations, publication, and artifact restore.                                 |
| `tiacore-observe`   | Spans, metrics, exporters, devtools, and crash reports.                                            |
| `tiacore-engine`    | Baseline capture, graph restore, prepare and commit, and framework dependency edges.               |
| `tiacore-adapters`  | Discovery, selection, and execution for Go, Cargo, Gradle with JUnit, Maestro, and k6.             |
| `tiacore-assurance` | Differential verification, adapter certification, and workspace scheduling.                        |
| `tiacore-cli`       | Command parsing and execution.                                                                     |
| `tiacore-napi`      | Node-API bindings for the native engine and CLI.                                                   |
| `tiacore-ephyra`    | Coverage-guided generators and properties for Rust APIs.                                           |
| `tiacore-tear-host` | Rust suites for deterministic simulation with Tear.                                                |

## TypeScript layers

Archer enforces local imports with [`archer.config.ts`](../../archer.config.ts).

| Directory      | Responsibility                                                          | Other local layers it can import                        |
| -------------- | ----------------------------------------------------------------------- | ------------------------------------------------------- |
| `src/core`     | Public types, contract constants, and shared helpers.                   | None                                                    |
| `src/evidence` | Cross-process correlation and dependency evidence for application code. | None                                                    |
| `src/probe`    | In-worker instrumentation and per-test coverage windows.                | `core`                                                  |
| `src/native`   | Addon loading, native calls, and error translation.                     | `core`                                                  |
| `src/runners`  | Vitest, Playwright, Node, Bun, and custom runtime adapters.             | `core`, `native`, `probe`, `evidence`                   |
| `src/entries`  | ESM re-exports and the CLI launcher.                                    | Public entry modules and the implementation they expose |

Archer rejects cycles and imports from implementation modules back into
`src/entries`. The native loader can resolve platform-dependent paths at
runtime. The public API exposes plain values, interfaces, and Promises.

## A run

1. The engine reads the stored graph and captures a Git or filesystem baseline.
   A configured artifact provider can supply a reusable graph.
2. The engine compares the change set and the structural fingerprint against the
   baseline. Changed dependencies and previous failures select tests. Unknown or
   structural changes can select the full suite.
3. The adapter runs the selected tests and replays cached outcomes where its
   [capability contract](capability-contract.md) allows.
4. The adapter sends normalized observations to the engine. A complete file run
   replaces its evidence. A partial file run preserves evidence for replayed
   cases. Incomplete results prevent commit.
5. The store locks the commit, checks the current generation, and merges
   compatible updates. A conflicting commit leaves the valid graph in place.

## The graph store

The store writes `state.json` and content-addressed objects under `objects/` in
the runner's cache. Each record family has 64 key buckets. The store limits each
bucket to 20 MiB and names the object by its SHA-256 digest. A small update
writes the affected buckets and atomically replaces the manifest.

Readers check the manifest and each object's size, digest, and entry count.
Missing or inconsistent data triggers a full run. The store keeps unreferenced
objects for 24 hours so concurrent readers can finish with the previous
manifest.

Each static Istanbul map appears once in `coverageMaps`, keyed by digest.
Per-test and collection coverage record the counters that advanced. Vitest keeps
dependency edges on every run. It saves counters only when coverage is enabled.
A later coverage request rebuilds the baseline if the graph lacks complete
counters.

## Portable graphs

The [protocol version 1 reference](../protocol/protocol-v1.md) specifies the
runner-neutral impact graph. Applications exchange suite dependencies and impact
plans through this format. JavaScript coverage and cached test outcomes belong
to the runtime graph. `npm run check:vectors` checks the protocol vectors.
`tiacore certify` checks the evidence behind an adapter's declared capabilities.

## Verification boundaries

| Command                | Boundary                                                                                                                                                                                                                                          |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `npm run check:anneal` | Anneal verifies the MIR of `tiacore-scalar` against the Lean 4 specs in [`proofs/anneal`](../../proofs/anneal). CI checks Receipt v3 for `crate_verified`, an empty `taint_reasons` array, and `linux_bwrap` elaboration.                         |
| `npm run check:verus`  | Verus checks specifications and proofs in `tiacore-core` with SMT. It reports 181 verified and 0 errors. CI rejects `external_body`, `admit()`, and `assume()` in the crate source.                                                               |
| `npm run check:proofs` | Lean 4 proves properties of the models in [`proofs/Tia`](../../proofs/Tia). The command audits theorem axioms and checks 500 committed vectors against the Lean model and compares the Rust selection kernel with Lean on 20,000 generated cases. |
| `npm run test:ephyra`  | Ephyra validates generators and explores Rust API behavior with coverage-guided properties, including store, wire, artifact, engine, and assurance behavior.                                                                                      |
| `npm run test:tear`    | Tear simulates multi-step lifecycles across the Rust host and TypeScript runner suites. A pinned replay exercises the verification bug where a change removes the last dependency edge.                                                           |

Anneal and Verus check code within their proof boundaries. The Lean model
supplies an independent selection implementation for differential checks. Ephyra
exercises Rust API inputs, while Tear varies sequences of operations across
storage and runner boundaries. `tiacore verify` compares a real project's
selective run with a fresh full run. See
[Differential verification](../guides/verification.md).
