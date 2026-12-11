import { existsSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, describe, expect, test } from 'vitest'

import { captureBaseline, changedSince } from '../../src/native/engine.ts'
import { commitRuntimeGraph, readRuntimeGraph } from '../../src/native/store.ts'
import { assertNoLeak } from '../support/leak.ts'
import { baseGraph, coverageGraph } from './support/graphs.ts'
import { cleanupScratch, put, repository, scratch } from './support/repos.ts'

afterEach(cleanupScratch)

describe('native engine memory', () => {
  test('graph reads and commits retain nothing', async () => {
    const cacheDir = scratch('tia-leak-')
    const graph = coverageGraph(60)
    commitRuntimeGraph(cacheDir, {
      expected: null,
      expectedDigest: null,
      graph,
    })
    let revision = 0
    const leak = await assertNoLeak(
      () => {
        const stored = readRuntimeGraph(cacheDir)
        const next = { ...(stored.graph ?? graph), updatedAt: `r${++revision}` }
        commitRuntimeGraph(cacheDir, {
          expected: stored.graph,
          expectedDigest: stored.digest,
          graph: next,
        })
      },
      { bytesPerOperation: 2_048, iterations: 60 },
    )
    expect(leak.bytesPerOperation).toBeLessThanOrEqual(2_048)
    expect(leak.handleGrowth).toBeLessThanOrEqual(3)
    expect(leak.descriptorGrowth === null || leak.descriptorGrowth <= 3).toBe(
      true,
    )
  }, 120_000)

  test('a failed commit releases its lock and holds nothing', async () => {
    const cacheDir = scratch('tia-leak-')
    const graph = { ...baseGraph(), bad: 1n }
    const leak = await assertNoLeak(
      () => {
        expect(() =>
          commitRuntimeGraph(cacheDir, {
            expected: null,
            expectedDigest: null,
            graph,
          }),
        ).toThrow(/^Do not know how to serialize a BigInt$/u)
      },
      { bytesPerOperation: 2_048, iterations: 40 },
    )
    expect(leak.bytesPerOperation).toBeLessThanOrEqual(2_048)
    expect(leak.handleGrowth).toBeLessThanOrEqual(3)
    expect(leak.descriptorGrowth === null || leak.descriptorGrowth <= 3).toBe(
      true,
    )
    expect(existsSync(join(cacheDir, 'state.lock'))).toBe(false)
  })

  test('baseline capture leaves no child processes or heap behind', async () => {
    const root = repository({ 'src/a.ts': 'a\n' })
    put(root, 'src/dirty.ts', 'dirty\n')
    const leak = await assertNoLeak(
      () => {
        const baseline = captureBaseline(root, [])
        if (baseline === null) throw new Error('Missing baseline')
        changedSince(root, baseline, [])
      },
      { bytesPerOperation: 4_096, iterations: 25 },
    )
    expect(leak.bytesPerOperation).toBeLessThanOrEqual(4_096)
    expect(leak.handleGrowth).toBeLessThanOrEqual(3)
    expect(leak.descriptorGrowth === null || leak.descriptorGrowth <= 3).toBe(
      true,
    )
  }, 120_000)
})
