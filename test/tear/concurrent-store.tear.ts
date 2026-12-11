import { fork } from 'node:child_process'
import { createHash } from 'node:crypto'
import { once } from 'node:events'
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from 'node:fs'
import { hostname, tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'
import { isDeepStrictEqual } from 'node:util'

import { assert, choice, host, test } from '@anomaly/tear/mbt'

import type { TiaRuntimeGraph } from '../../src/core/runtime.ts'
import {
  commitRuntimeGraph,
  readRuntimeGraph,
  type CommitRuntimeGraphResult,
} from '../../src/native/store.ts'
import { baseGraph } from '../engine/support/graphs.ts'

const workerPath = fileURLToPath(
  new URL('concurrent-worker.mjs', import.meta.url),
)
const scenarios = [
  'disjoint',
  'overlap',
  'dead',
  'expired',
  'malformed',
  'live',
] as const
type Scenario = (typeof scenarios)[number]
type Action = { scenario: Scenario; firstFile: 'a' | 'b' }
type Edits = Partial<Record<Action['firstFile'], string>>
type Request =
  | { type: 'prepare'; edits: Edits }
  | { type: 'commit'; timeoutMs: number }

function startWorker(cacheDir: string) {
  const child = fork(workerPath, [cacheDir], {
    execArgv: [],
    stdio: ['ignore', 'ignore', 'inherit', 'ipc'],
  })
  let failure: Error | undefined
  child.on('error', (error) => {
    failure = error
  })
  const closed = new Promise<void>((resolve) => child.once('close', resolve))

  return {
    pid: child.pid,
    async request<T>(request: Request): Promise<T> {
      const abort = new AbortController()
      const signal = AbortSignal.any([abort.signal, AbortSignal.timeout(3_000)])
      const response = once(child, 'message', { signal }) as Promise<
        [{ value: T } | { error: string }]
      >
      try {
        child.send(request)
        const [reply] = await Promise.race([
          response,
          closed.then(() => {
            throw failure ?? new Error(`worker exited during ${request.type}`)
          }),
        ])
        if ('error' in reply) throw new Error(reply.error)
        return reply.value
      } finally {
        abort.abort()
      }
    },
    async close() {
      child.kill()
      await closed
    },
  }
}

type Worker = ReturnType<typeof startWorker>
const commit = (worker: Worker, timeoutMs = 750) =>
  worker.request<CommitRuntimeGraphResult>({ type: 'commit', timeoutMs })

function injectLock(lock: string, scenario: 'dead' | 'expired' | 'malformed') {
  mkdirSync(lock)
  const old = new Date(0)
  const owner = join(lock, 'owner.json')
  writeFileSync(
    owner,
    scenario === 'malformed'
      ? '{'
      : JSON.stringify({
          createdAt:
            scenario === 'expired' || process.platform === 'win32'
              ? old.getTime()
              : Date.now(),
          hostname:
            scenario === 'expired' ? 'remote-writer.invalid' : hostname(),
          pid: scenario === 'dead' ? 2_147_483_647 : process.pid,
          token: `${scenario}-fixture`,
        }),
  )
  // Malformed owners fall back to the lock directory's mtime. A fresh
  // createdAt in a valid dead owner's record exercises PID-based reclaim.
  utimesSync(owner, old, old)
  if (scenario === 'malformed') utimesSync(lock, old, old)
}

const editGraph = (graph: TiaRuntimeGraph, edits: Edits) => {
  const edited = structuredClone(graph)
  for (const [id, name] of Object.entries(edits)) {
    const result = edited.results[id]
    assert(result !== undefined, 'missing-fixture-result', id)
    result.fullName = name
  }
  return edited
}

async function waitFor(condition: () => boolean, assertion: string) {
  const deadline = performance.now() + 1_000
  while (!condition()) {
    assert(performance.now() < deadline, assertion)
    await delay(5)
  }
}

async function commitWithLiveLock(
  cacheDir: string,
  [holder, contender]: readonly [Worker, Worker],
  holderGraph: TiaRuntimeGraph,
) {
  // The native lock's Drop waits for the reclaim guard. Hold the guard so the
  // first writer still owns its real state.lock when the contender commits.
  const lock = join(cacheDir, 'state.lock')
  const guard = `${lock}.reclaim`
  const ownerPath = join(lock, 'owner.json')
  mkdirSync(guard)
  const holding = commit(holder)
  let stoppedPid: number | undefined
  try {
    await Promise.race([
      waitFor(
        () =>
          existsSync(ownerPath) &&
          isDeepStrictEqual(readRuntimeGraph(cacheDir).graph, holderGraph),
        'live-lock-commit-not-published',
      ),
      holding.then(() => {
        throw new Error('holder returned before lock release')
      }),
    ])
    const owner = readFileSync(ownerPath, 'utf8')
    const { pid }: { pid: number } = JSON.parse(owner)
    assert(pid === holder.pid, 'live-lock-wrong-owner')
    if (process.platform === 'linux') {
      // Free the reclaim guard while the native owner is still alive and
      // paused in commit, so the guard cannot block an erroneous reclaim.
      process.kill(pid, 'SIGSTOP')
      stoppedPid = pid
      const tasks = `/proc/${pid}/task`
      await waitFor(
        () =>
          readdirSync(tasks).every((tid) =>
            /^State:\s+T\b/mu.test(
              readFileSync(join(tasks, tid, 'status'), 'utf8'),
            ),
          ),
        'live-lock-holder-not-stopped',
      )
      rmSync(guard, { force: true, recursive: true })
    }
    const blocked = await commit(contender, 120)
    assert(
      blocked.status === 'conflict' &&
        isDeepStrictEqual(blocked.graph, holderGraph),
      'live-lock-contender-was-not-blocked',
      blocked.status,
    )
    assert(
      existsSync(ownerPath) && readFileSync(ownerPath, 'utf8') === owner,
      'live-lock-owner-replaced',
    )
  } finally {
    try {
      rmSync(guard, { force: true, recursive: true })
    } finally {
      if (stoppedPid !== undefined) process.kill(stoppedPid, 'SIGCONT')
    }
  }
  return [await holding, await commit(contender)] as const
}

function checkPersistedGraph(cacheDir: string, expected: TiaRuntimeGraph) {
  const actual = readRuntimeGraph(cacheDir)
  assert(
    actual.digest !== null && isDeepStrictEqual(actual.graph, expected),
    'concurrent-persisted-graph',
    JSON.stringify({
      expected: expected.results,
      actual: actual.graph?.results,
    }),
  )
  const manifest: {
    generation: string
    segments: Record<string, { bytes: number; sha256: string }[]>
  } = JSON.parse(readFileSync(join(cacheDir, 'state.json'), 'utf8'))
  assert(
    manifest.generation === actual.digest,
    'concurrent-manifest-generation',
  )
  assert(
    (manifest.segments.results?.length ?? 0) > 0,
    'concurrent-missing-results-segment',
  )
  for (const { bytes, sha256 } of Object.values(manifest.segments).flat()) {
    const body = readFileSync(join(cacheDir, 'objects', `${sha256}.json`))
    assert(
      body.length === bytes &&
        createHash('sha256').update(body).digest('hex') === sha256,
      'concurrent-object-digest',
      sha256,
    )
  }
  assert(
    !readdirSync(cacheDir).some((file) => file.startsWith('state.lock')),
    'concurrent-lock-debris',
  )
}

interface Trial {
  root: string
  cacheDir: string
  workers: readonly [Worker, Worker]
}

const store = host<Trial, Action, Scenario>({
  async open() {
    const root = mkdtempSync(join(tmpdir(), 'tia-tear-concurrent-'))
    const cacheDir = join(root, '.tia')
    let left: Worker | undefined
    try {
      const graph = baseGraph()
      const seed = commitRuntimeGraph(cacheDir, {
        expected: null,
        expectedDigest: null,
        graph,
      })
      assert(seed.status === 'committed', 'concurrent-seed', seed.status)
      left = startWorker(cacheDir)
      return { root, cacheDir, workers: [left, startWorker(cacheDir)] }
    } catch (error) {
      try {
        await left?.close()
      } finally {
        rmSync(root, { recursive: true, force: true })
      }
      throw error
    }
  },
  async act({ cacheDir, workers }, { scenario, firstFile }) {
    const [left, right] = workers
    const baseline = readRuntimeGraph(cacheDir)
    assert(baseline.graph && baseline.digest, 'concurrent-missing-baseline')
    const secondFile =
      scenario === 'overlap' ? firstFile : firstFile === 'a' ? 'b' : 'a'
    const leftEdits = { [firstFile]: `${scenario}-left` }
    const rightEdits = { [secondFile]: `${scenario}-right` }
    const snapshots = await Promise.all([
      left.request<string>({ type: 'prepare', edits: leftEdits }),
      right.request<string>({ type: 'prepare', edits: rightEdits }),
    ])
    assert(
      snapshots.every((digest) => digest === baseline.digest),
      'concurrent-snapshot-mismatch',
    )

    const lock = join(cacheDir, 'state.lock')
    if (
      scenario === 'dead' ||
      scenario === 'expired' ||
      scenario === 'malformed'
    ) {
      injectLock(lock, scenario)
    }
    const leftGraph = editGraph(baseline.graph, leftEdits)
    const rightGraph = editGraph(baseline.graph, rightEdits)
    const outcomes =
      scenario === 'live'
        ? await commitWithLiveLock(cacheDir, workers, leftGraph)
        : await Promise.all([commit(left), commit(right)])

    // Either process may win the race. Its receipt identifies the only serial
    // order allowed by the statuses, and the loser must see the same graph.
    const leftWon = outcomes[0].status === 'committed'
    const [first, second] = leftWon ? outcomes : [outcomes[1], outcomes[0]]
    const firstGraph = leftWon ? leftGraph : rightGraph
    const finalGraph =
      scenario === 'overlap'
        ? firstGraph
        : editGraph(firstGraph, leftWon ? rightEdits : leftEdits)
    const statuses = outcomes.map(({ status }) => status).join(',')
    assert(
      first.status === 'committed' &&
        isDeepStrictEqual(first.graph, firstGraph),
      'concurrent-first-writer',
      `${scenario}: ${statuses}`,
    )
    assert(
      second.status === (scenario === 'overlap' ? 'conflict' : 'merged') &&
        isDeepStrictEqual(second.graph, finalGraph),
      'concurrent-second-writer',
      `${scenario}: ${statuses}`,
    )
    checkPersistedGraph(cacheDir, finalGraph)
    return scenario
  },
  async close({ root, workers }) {
    try {
      await Promise.all(workers.map((worker) => worker.close()))
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  },
})

const hosts = { store }

export default test<Action, undefined, typeof hosts>({
  id: 'concurrent_store_commits',
  hosts,
  maxSteps: scenarios.length,
  choices({ step }) {
    const scenario = scenarios[step - 1]
    return scenario === undefined
      ? []
      : [
          choice({ scenario, firstFile: 'a' }),
          choice({ scenario, firstFile: 'b' }),
        ]
  },
  act({ hosts: { store: target } }, action) {
    target.send(action)
  },
})
