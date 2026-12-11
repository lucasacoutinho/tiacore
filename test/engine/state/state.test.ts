import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from 'node:fs'
import { hostname, tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterEach, describe, expect, test } from 'vitest'
import type { TiaRuntimeGraph } from '../../../src/core/runtime.ts'
import {
  commitRuntimeGraph,
  commitRuntimeGraphAsync,
  graphGeneration,
  purgeRuntimeGraph,
  readRuntimeGraph,
} from '../../../src/native/store.ts'
import { baseGraph } from '../support/graphs.ts'

const dirs: string[] = []
function directory(): string {
  const dir = mkdtempSync(join(tmpdir(), 'tia-state-'))
  dirs.push(dir)
  return dir
}
afterEach(() => {
  for (const dir of dirs.splice(0))
    rmSync(dir, { recursive: true, force: true })
})
const store = {
  commit: commitRuntimeGraph,
  read: readRuntimeGraph,
  purge: purgeRuntimeGraph,
}
const seed = (cacheDir: string, graph: TiaRuntimeGraph) => {
  const result = store.commit(cacheDir, {
    expected: null,
    expectedDigest: null,
    graph,
  })
  expect(result.status).toBe('committed')
}
const propose = (
  expected: TiaRuntimeGraph,
  edit: (graph: TiaRuntimeGraph) => void,
  millis: number,
) => {
  const graph = structuredClone(expected)
  graph.baseline.sha = 'next'
  edit(graph)
  graph.updatedAt = new Date(millis).toISOString()
  return graph
}

const commitFrom = (
  cacheDir: string,
  expected: TiaRuntimeGraph,
  graph: TiaRuntimeGraph,
  extra: { lockTimeoutMs?: number; staleLockMs?: number } = {},
) =>
  store.commit(cacheDir, {
    expected,
    expectedDigest: graphGeneration(expected),
    graph,
    ...extra,
  })
const commitFromAsync = (
  cacheDir: string,
  expected: TiaRuntimeGraph,
  graph: TiaRuntimeGraph,
  extra: { lockTimeoutMs?: number; staleLockMs?: number } = {},
) =>
  commitRuntimeGraphAsync(cacheDir, {
    expected,
    expectedDigest: graphGeneration(expected),
    graph,
    ...extra,
  })

describe('graph state, live store', () => {
  test('merges disjoint updates from processes that planned the same graph', () => {
    const cacheDir = directory()
    const expected = baseGraph()
    seed(cacheDir, expected)
    const first = propose(
      expected,
      (graph) => {
        graph.results.a!.fullName = 'a updated'
      },
      1,
    )
    const second = propose(
      expected,
      (graph) => {
        graph.results.b!.fullName = 'b updated'
      },
      2,
    )
    expect(commitFrom(cacheDir, expected, first).status).toBe('committed')
    const merged = commitFrom(cacheDir, expected, second)
    expect(merged.status).toBe('merged')
    const stored = store.read(cacheDir).graph
    expect(stored?.results).toMatchObject({
      a: { fullName: 'a updated' },
      b: { fullName: 'b updated' },
    })
    expect(stored?.updatedAt).toBe(new Date(2).toISOString())
  })

  test('fails closed when concurrent writers change the same value differently', () => {
    const cacheDir = directory()
    const expected = baseGraph()
    seed(cacheDir, expected)
    commitFrom(
      cacheDir,
      expected,
      propose(expected, (g) => (g.results.a!.state = 'failed'), 1),
    )
    const conflict = commitFrom(
      cacheDir,
      expected,
      propose(expected, (g) => (g.results.a!.state = 'skipped'), 2),
    )
    expect(conflict.status).toBe('conflict')
    expect(conflict.graph?.results.a?.state).toBe('failed')
    const stored = store.read(cacheDir).graph
    expect(stored?.results.a?.state).toBe('failed')
  })

  test('agrees on a result that differs only in duration', () => {
    const cacheDir = directory()
    const expected = baseGraph()
    seed(cacheDir, expected)
    commitFrom(
      cacheDir,
      expected,
      propose(expected, (g) => (g.results.a!.duration = 5), 1),
    )
    const second = commitFrom(
      cacheDir,
      expected,
      propose(expected, (g) => (g.results.a!.duration = 9), 2),
    )
    expect(second.status).toBe('merged')
    expect(second.graph?.results.a?.duration).toBe(5)
  })

  test('applies a deletion the other writer did not touch', () => {
    const cacheDir = directory()
    const expected = baseGraph()
    seed(cacheDir, expected)
    commitFrom(
      cacheDir,
      expected,
      propose(expected, (g) => (g.results.a!.state = 'failed'), 1),
    )
    const merged = commitFrom(
      cacheDir,
      expected,
      propose(expected, (g) => delete g.results.b, 2),
    )
    expect(merged.status).toBe('merged')
    expect(Object.keys(merged.graph?.results ?? {})).toEqual(['a'])
  })

  test('refuses to merge writers that disagree on identity', () => {
    const cacheDir = directory()
    const expected = baseGraph()
    seed(cacheDir, expected)
    commitFrom(
      cacheDir,
      expected,
      propose(expected, () => {}, 1),
    )
    const other = propose(
      expected,
      (g) => {
        g.fingerprint = 'other'
        g.results.b!.state = 'failed'
      },
      2,
    )
    const result = commitFrom(cacheDir, expected, other)
    expect(result.status).toBe('conflict')
    expect(store.read(cacheDir).graph?.fingerprint).toBe('fingerprint')
  })

  test('reports a conflict without locking when the expected digest is wrong', () => {
    const cacheDir = directory()
    const expected = baseGraph()
    seed(cacheDir, expected)
    const result = store.commit(cacheDir, {
      expected,
      expectedDigest: 'f'.repeat(64),
      graph: propose(expected, () => {}, 1),
    })
    expect(result.status).toBe('conflict')
    expect(result.graph).toEqual(expected)
  })

  test('conflicts with no graph when one existed at plan time and vanished', () => {
    const cacheDir = directory()
    const expected = baseGraph()
    seed(cacheDir, expected)
    store.purge(cacheDir)
    const result = commitFrom(
      cacheDir,
      expected,
      propose(expected, () => {}, 1),
    )
    expect(result).toEqual({ graph: null, status: 'conflict' })
    expect(store.read(cacheDir).graph).toBeNull()
  })

  test('commits a first graph when nothing is stored', () => {
    const cacheDir = directory()
    expect(store.read(cacheDir)).toEqual({
      digest: null,
      graph: null,
    })
    seed(cacheDir, baseGraph())
    const stored = store.read(cacheDir)
    expect(stored.graph).toEqual(baseGraph())
    expect(stored.digest).toBe(graphGeneration(baseGraph()))
  })

  test('reads a schema-4 graph as no graph', () => {
    const cacheDir = directory()
    writeFileSync(
      join(cacheDir, 'state.json'),
      JSON.stringify(baseGraph({ schema: 4 })),
    )
    expect(store.read(cacheDir).graph).toBeNull()
  })

  test('purge removes the graph and a missing graph purges quietly', () => {
    const cacheDir = directory()
    store.purge(cacheDir)
    seed(cacheDir, baseGraph())
    store.purge(cacheDir)
    expect(store.read(cacheDir).graph).toBeNull()
  })

  test('serializes concurrent in-process commits and keeps every disjoint edit', async () => {
    const cacheDir = directory()
    const expected = baseGraph()
    for (let index = 0; index < 8; index += 1) {
      expected.results[`case-${index}`] = {
        file: `test/${index}.test.ts`,
        fullName: `case-${index}`,
        id: `case-${index}`,
        state: 'passed',
      }
    }
    seed(cacheDir, expected)
    const results = await Promise.all(
      Array.from({ length: 8 }, (_, index) =>
        commitFromAsync(
          cacheDir,
          expected,
          propose(
            expected,
            (graph) => {
              graph.results[`case-${index}`]!.fullName = `updated-${index}`
            },
            index + 1,
          ),
        ),
      ),
    )
    expect(results.map((result) => result.status)).not.toContain('conflict')
    const stored = store.read(cacheDir).graph
    expect(
      Array.from(
        { length: 8 },
        (_, index) => stored?.results[`case-${index}`]?.fullName,
      ),
    ).toEqual(Array.from({ length: 8 }, (_, index) => `updated-${index}`))
  })
})

describe('graph state, live store files', () => {
  test('rejects unsupported schemas and rebuilds safely', () => {
    const cacheDir = directory()
    for (const schema of [99, '3', 4, 5]) {
      writeFileSync(
        join(cacheDir, 'state.json'),
        `${JSON.stringify({ ...baseGraph(), schema })}\n`,
      )
      expect(store.read(cacheDir).graph).toBeNull()
    }
  })

  test('recovers a lock left by a dead local writer', () => {
    const cacheDir = directory()
    const expected = baseGraph()
    seed(cacheDir, expected)
    mkdirSync(join(cacheDir, 'state.lock'))
    writeFileSync(
      join(cacheDir, 'state.lock/owner.json'),
      `${JSON.stringify({
        createdAt: Date.now(),
        hostname: hostname(),
        pid: 2_147_483_647,
        token: 'dead-writer',
      })}\n`,
    )
    const proposed = propose(expected, () => {}, 1)
    const result = commitFrom(cacheDir, expected, proposed, {
      lockTimeoutMs: 1_000,
    })
    expect(result.status).toBe('committed')
    expect(existsSync(join(cacheDir, 'state.lock'))).toBe(false)
    expect(store.read(cacheDir).graph?.updatedAt).toBe(proposed.updatedAt)
  })

  test('releases its lock and preserves the graph when serialization fails', () => {
    const cacheDir = directory()
    const expected = baseGraph()
    seed(cacheDir, expected)
    const invalid: TiaRuntimeGraph & { invalid?: bigint } =
      structuredClone(expected)
    invalid.invalid = 1n
    let failure: unknown
    try {
      commitFrom(cacheDir, expected, invalid)
    } catch (error) {
      failure = error
    }
    expect(failure).toMatchObject({ _tag: 'TiaIo' })
    expect((failure as Error).message).toMatch(/BigInt/)
    expect(store.read(cacheDir).graph).toEqual(expected)
    expect(existsSync(join(cacheDir, 'state.lock'))).toBe(false)
    for (const dir of [cacheDir, join(cacheDir, 'objects')]) {
      expect(readdirSync(dir).filter((file) => file.endsWith('.tmp'))).toEqual(
        [],
      )
    }
  })

  test('times out on a young lock from another host and reports a conflict', () => {
    const cacheDir = directory()
    const expected = baseGraph()
    seed(cacheDir, expected)
    mkdirSync(join(cacheDir, 'state.lock'))
    writeFileSync(
      join(cacheDir, 'state.lock/owner.json'),
      `${JSON.stringify({
        createdAt: Date.now(),
        hostname: 'another-host.invalid',
        pid: 1,
        token: 'remote',
      })}\n`,
    )
    const started = Date.now()
    const result = commitFrom(
      cacheDir,
      expected,
      propose(expected, () => {}, 1),
      { lockTimeoutMs: 300 },
    )
    expect(result.status).toBe('conflict')
    expect(result.graph).toEqual(expected)
    expect(Date.now() - started).toBeGreaterThanOrEqual(250)
    expect(existsSync(join(cacheDir, 'state.lock/owner.json'))).toBe(true)
  })

  test('reclaims a lock older than the stale threshold, even from another host or without an owner', async () => {
    const expected = baseGraph()
    for (const owner of [
      JSON.stringify({
        createdAt: Date.now() - 10_000,
        hostname: 'another-host.invalid',
        pid: 1,
        token: 'remote',
      }),
      'garbage',
      null,
    ]) {
      const cacheDir = directory()
      seed(cacheDir, expected)
      mkdirSync(join(cacheDir, 'state.lock'))
      if (owner !== null) {
        writeFileSync(join(cacheDir, 'state.lock/owner.json'), owner)
      }
      await new Promise((resolve) => setTimeout(resolve, 30))
      const result = commitFrom(
        cacheDir,
        expected,
        propose(expected, () => {}, 1),
        { lockTimeoutMs: 2_000, staleLockMs: 20 },
      )
      expect(result.status).toBe('committed')
      expect(existsSync(join(cacheDir, 'state.lock'))).toBe(false)
    }
  })

  test('keeps mutual exclusion when several waiters find the same lock stale', async () => {
    const cacheDir = directory()
    const expected = baseGraph()
    for (let index = 0; index < 12; index += 1) {
      expected.results[`case-${index}`] = {
        file: `test/${index}.test.ts`,
        fullName: `case-${index}`,
        id: `case-${index}`,
        state: 'passed',
      }
    }
    seed(cacheDir, expected)
    mkdirSync(join(cacheDir, 'state.lock'))
    writeFileSync(
      join(cacheDir, 'state.lock/owner.json'),
      `${JSON.stringify({
        createdAt: Date.now(),
        hostname: hostname(),
        pid: 2_147_483_647,
        token: 'dead-writer',
      })}\n`,
    )
    const results = await Promise.all(
      Array.from({ length: 12 }, (_, index) =>
        commitFromAsync(
          cacheDir,
          expected,
          propose(
            expected,
            (graph) => {
              graph.results[`case-${index}`]!.fullName = `updated-${index}`
            },
            index + 1,
          ),
          { lockTimeoutMs: 20_000 },
        ),
      ),
    )
    expect(results.map((result) => result.status)).not.toContain('conflict')
    const stored = store.read(cacheDir).graph
    for (let index = 0; index < 12; index += 1) {
      expect(stored?.results[`case-${index}`]?.fullName).toBe(
        `updated-${index}`,
      )
    }
    expect(existsSync(join(cacheDir, 'state.lock'))).toBe(false)
  })

  test('reclaims a stale lock past a reclaim guard left by a crashed reclaimer', () => {
    const cacheDir = directory()
    const expected = baseGraph()
    seed(cacheDir, expected)
    mkdirSync(join(cacheDir, 'state.lock'))
    writeFileSync(
      join(cacheDir, 'state.lock/owner.json'),
      `${JSON.stringify({
        createdAt: Date.now(),
        hostname: hostname(),
        pid: 2_147_483_647,
        token: 'dead-writer',
      })}\n`,
    )
    const guard = join(cacheDir, 'state.lock.reclaim')
    mkdirSync(guard)
    const old = new Date(Date.now() - 60_000)
    utimesSync(guard, old, old)
    const result = commitFrom(
      cacheDir,
      expected,
      propose(expected, () => {}, 1),
      { lockTimeoutMs: 5_000 },
    )
    expect(result.status).not.toBe('conflict')
    expect(existsSync(join(cacheDir, 'state.lock'))).toBe(false)
    expect(existsSync(guard)).toBe(false)
  })
})
