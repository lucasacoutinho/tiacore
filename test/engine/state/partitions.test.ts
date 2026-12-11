import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { afterEach, describe, expect, test } from 'vitest'

import type {
  Baseline,
  TiaRuntimeGraph,
  TiaRuntimeGraphPartition,
} from '../../../src/core/runtime.ts'
import {
  aggregateLocalPartitions,
  partitionCacheDir,
  partitionGroup,
  commitRuntimeGraph,
  readRuntimeGraph,
} from '../../../src/native/store.ts'
import { legacy } from '../../support/legacy.ts'
import { baseGraph } from '../support/graphs.ts'

const oracle = await legacy<{
  partitionCacheDir: (
    cacheDir: string,
    partition: TiaRuntimeGraphPartition,
  ) => string
  partitionGroup: (
    baseline: Baseline | null,
    fingerprint: string,
    total: number,
    requested?: string,
  ) => string
}>('engine/state/partitions.js')

function fragment(partition: TiaRuntimeGraphPartition): TiaRuntimeGraph {
  const id = `case-${partition.index}`
  const file = `test/${partition.index}.test.ts`
  return baseGraph({
    baseline: { sha: 'abc', workingTree: {} },
    collectionCoverage: { [file]: {} },
    complete: false,
    coverageComplete: true,
    edges: { [file]: [file, `src/${partition.index}.ts`] },
    fingerprint: 'partition-failure-injection',
    partition,
    results: { [id]: { file, fullName: id, id, state: 'passed' } },
    testCoverage: { [id]: {} },
    testEdges: { [id]: { file, files: [file, `src/${partition.index}.ts`] } },
    updatedAt: `2026-07-${20 + partition.index}T00:00:00.000Z`,
  })
}

const directories: string[] = []
const tempDirectory = () => {
  const directory = mkdtempSync(join(tmpdir(), 'tia-parts-'))
  directories.push(directory)
  return directory
}
afterEach(() => {
  for (const directory of directories.splice(0)) {
    rmSync(directory, { force: true, recursive: true })
  }
})

const save = (cacheDir: string, graph: TiaRuntimeGraph) =>
  commitRuntimeGraph(cacheDir, { expected: null, expectedDigest: null, graph })
const readMain = (cacheDir: string) => readRuntimeGraph(cacheDir).graph

describe('partition naming', () => {
  test('matches 1.x group and directory names', () => {
    const baseline: Baseline = {
      sha: 'abc',
      source: 'git',
      workingTree: { 'a.ts': 'h' },
    }
    for (const requested of [undefined, '', '   ', ' ci-run ', 'ci']) {
      expect(partitionGroup(baseline, 'fp', 3, requested)).toBe(
        oracle.partitionGroup(baseline, 'fp', 3, requested),
      )
    }
    expect(partitionGroup(null, 'fp', 2)).toBe(
      oracle.partitionGroup(null, 'fp', 2),
    )
    expect(partitionGroup(baseline, 'fp', 3, ' ci-run ')).toBe('ci-run')
    expect(partitionGroup(baseline, 'fp', 3)).toMatch(/^local-[a-f0-9]{20}$/u)
    for (const group of [undefined, 'g', 'local-1']) {
      const partition = {
        ...(group === undefined ? {} : { group }),
        index: 2,
        total: 3,
      }
      expect(partitionCacheDir('/cache', partition)).toBe(
        oracle.partitionCacheDir('/cache', partition),
      )
    }
  })

  test('local groups differ when the dirty tree differs', () => {
    const a: Baseline = { sha: 'abc', source: 'git', workingTree: {} }
    const b: Baseline = {
      sha: 'abc',
      source: 'git',
      workingTree: { 'x.ts': 'h' },
    }
    expect(partitionGroup(a, 'fp', 2)).not.toBe(partitionGroup(b, 'fp', 2))
    expect(partitionGroup(a, 'fp', 2)).not.toBe(partitionGroup(a, 'fp', 3))
  })
})

describe('local partition aggregation, live store', () => {
  test('leaves no promoted graph for a missing shard and promotes on retry', () => {
    const cacheDir = tempDirectory()
    const partition: TiaRuntimeGraphPartition = {
      group: 'retryable-run',
      index: 1,
      total: 2,
    }
    save(partitionCacheDir(cacheDir, partition), fragment(partition))
    const second = { ...partition, index: 2 }

    expect(aggregateLocalPartitions(cacheDir, partition)).toBeNull()
    expect(readMain(cacheDir)).toBeNull()
    save(partitionCacheDir(cacheDir, second), fragment(second))
    expect(aggregateLocalPartitions(cacheDir, partition)).toMatchObject({
      complete: true,
      coverageComplete: true,
      coverageMaps: {},
    })
    expect(Object.keys(readMain(cacheDir)?.results ?? {})).toEqual([
      'case-1',
      'case-2',
    ])
  })

  test('never combines shards of another group or total', () => {
    const cacheDir = tempDirectory()
    const one: TiaRuntimeGraphPartition = { group: 'one', index: 1, total: 2 }
    const other: TiaRuntimeGraphPartition = { group: 'two', index: 2, total: 2 }
    save(partitionCacheDir(cacheDir, one), fragment(one))
    save(partitionCacheDir(cacheDir, { ...one, index: 2 }), fragment(other))
    expect(aggregateLocalPartitions(cacheDir, one)).toBeNull()
    expect(readMain(cacheDir)).toBeNull()
  })

  test('leaves no promoted graph for a truncated shard and succeeds on retry', () => {
    const cacheDir = tempDirectory()
    const partition: TiaRuntimeGraphPartition = {
      group: 'retryable-run',
      index: 1,
      total: 2,
    }
    save(partitionCacheDir(cacheDir, partition), fragment(partition))
    const second = { ...partition, index: 2 }
    const directory = partitionCacheDir(cacheDir, second)
    mkdirSync(directory, { recursive: true })
    writeFileSync(join(directory, 'state.json'), '{"schema":3')
    expect(aggregateLocalPartitions(cacheDir, partition)).toBeNull()
    expect(readMain(cacheDir)).toBeNull()
    rmSync(directory, { force: true, recursive: true })
    save(directory, fragment(second))
    expect(aggregateLocalPartitions(cacheDir, partition)).toMatchObject({
      complete: true,
      coverageComplete: true,
      coverageMaps: {},
    })
    expect(Object.keys(readMain(cacheDir)?.results ?? {})).toEqual([
      'case-1',
      'case-2',
    ])
  })
})
