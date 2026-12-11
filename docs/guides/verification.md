# Differential verification

Use differential verification to check that a selective run agrees with a fresh
full run. The verifier compares evidence from every participating runner.

## Verify your test command

```sh
npx tiacore verify --output .tia/verification.json -- npm test
```

Arguments after `--` are passed to the command unchanged. Use `--cwd` when the
command belongs to another workspace.

```sh
npx tiacore verify \
  --cwd packages/web \
  --output ../../.tia/web-verification.json \
  -- npm test
```

To run the same comparison in a script, use the verification `tia()` factory.

```ts
import { tia } from '@lucasacoutinho/tiacore/verification'

const receipt = await tia({
  command: 'npm',
  arguments: ['test'],
  output: '.tia/verification.json',
}).run()

if (!receipt.success) process.exitCode = 1
```

## What is compared

Each runner records its final graph and plan in an isolated directory for each
phase. To pass verification, the command must meet all of these conditions.

- Both phases report the same runners and complete graphs.
- The selective phase executes every required test.
- Outcomes match, excluding timing.
- Test-to-file dependency evidence matches.
- Reconstructed coverage topology matches when coverage is complete.

Coverage hit counts are reduced to covered or uncovered before comparison. Exact
counters can vary with retries, polling, and worker scheduling while producing
the same report and threshold result. Per-test shards may also vary without
changing their merged report, so the gate compares the complete per-file
reconstruction used by native coverage output. When those topologies differ,
`coverage-mismatch` includes `differences`: the first 8 triples of test file,
source file, and counter kind (`statement`, `function`, or `branch`), in
code-unit order.

The selection audit is independent of the planner's selected IDs. It derives the
required tests from changed files, the prior baseline evidence, and the graphs
from both phases. The optional `baseline` field retains dependency edges and
cached failures from before the selective run updated the graph. The full graph
provides evidence for new dependencies. Structural or unexplained changes
require the full suite. Deleted test files do not select unrelated tests. A
strict verification run also treats configured unknown-file ignores as
unverified unless dependency evidence proves their scope.

The receipt distinguishes verification from command health. `verified` means
both phases agreed. `success` also requires both commands to exit with status
zero. Matching failures therefore prove equivalent selection without turning a
failing suite green.

The same receipt is the performance record. It includes wall time for each
phase, executed and replayed test counts per runner, execution reduction,
duration saved, measured speedup, and every selective runner that fell back to
record mode with its reason. Treat speedup as a measured value for that
repository state, not a universal package claim.

The `accuracy` section reports expected, executed, missed, and unnecessary test
counts, the false-negative rate, and selection precision. A verified receipt
always has zero missed tests and a zero false-negative rate. Unnecessary tests
reduce precision but do not fail the safety gate.

## Verify a custom protocol adapter

If your adapter selects suites through protocol version 1, write a
`TiaProtocolVerificationSnapshot` in each phase. Read
`TIA_VERIFICATION_DIRECTORY` and `TIA_VERIFICATION_PHASE` when the run starts.
Use a distinct runner ID for each lane. Honor `TIA_FRESH=1` by executing the
full authorized catalog.

Set `kind: 'protocol'` and include the impact graph, plan, executed suite IDs,
and `suiteOutcomes`. Write one `.json` file per runner in
`TIA_VERIFICATION_DIRECTORY`, even if execution fails. Use `unknown` if the
runner cannot identify a suite's outcome. A verification that depends on an
unknown outcome fails. The receipt sets `unit: 'suite'`. See the
[verification API](../public-api.md#lucasacoutinhotiacoreverification) for the
snapshot and receipt contracts.

## Use it during adapter development

Keep normal local and CI commands selective. Run differential verification for a
new runner, a new framework edge, or a representative changed-file matrix. For a
large repository, verify bounded lanes independently before scheduling a
periodic workspace-wide gate. The full phase sets `TIA_FRESH=1`; adapters built
on `TiaCore` inherit that behavior automatically.

Snapshots use temporary storage by default. The verifier removes them after it
writes the receipt. To keep them while debugging a mismatch, pass
`tiacore verify --artifacts <dir>` or the API option `artifactsDirectory`, and
retain that directory as a CI diagnostic artifact. With `keepArtifacts: true`
and no directory, the snapshots stay in a temporary directory. Either way, the
receipt's `artifactsDirectory` field holds the absolute path of the kept
snapshots.
