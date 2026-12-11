import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { describe, expect, test } from 'vitest'

import {
  RECORD_FAMILIES,
  type RecordFamily,
  type TiaRuntimeGraph,
} from '../../../src/core/runtime.ts'
import {
  commitRuntimeGraph,
  mergeConcurrentGraphs,
  mergePartitionedFragments,
} from '../../../src/native/store.ts'
import { baseGraph, TEMPLATE } from '../support/graphs.ts'

const HEADER = [
  'baseline',
  'complete',
  'coverageComplete',
  'fingerprint',
  'partition',
  'schema',
  'updatedAt',
]
const KEYED = RECORD_FAMILIES.filter((family) => family !== 'coverageMaps')
const DOMAINS = [...RECORD_FAMILIES, 'workingTree']

function sample(family: RecordFamily, tag: 'a' | 'b'): unknown {
  switch (family) {
    case 'collectionCoverage':
    case 'testCoverage':
      return { 'src/a.ts': { b: {}, f: {}, map: tag, s: {} } }
    case 'collectionFiles':
    case 'edges':
      return [`src/${tag}.ts`]
    case 'results':
      return {
        file: `test/${tag}.ts`,
        fullName: tag,
        id: tag,
        state: tag === 'a' ? 'passed' : 'failed',
      }
    case 'testEdges':
      return { file: `test/${tag}.ts`, files: [`src/${tag}.ts`] }
    case 'coverageMaps':
      return TEMPLATE
  }
}

function withEntry(
  input: TiaRuntimeGraph,
  family: RecordFamily,
  key: string,
  tag: 'a' | 'b',
): TiaRuntimeGraph {
  const copy = structuredClone(input)
  Object.assign(copy[family], { [key]: sample(family, tag) })
  return copy
}

function graph(): TiaRuntimeGraph {
  return baseGraph({ coverageMaps: { a: TEMPLATE, b: TEMPLATE } })
}

function fragment(index: number): TiaRuntimeGraph {
  return { ...graph(), complete: false, partition: { index, total: 2 } }
}

describe('record families', () => {
  test('are every graph field that is not a header field', () => {
    expect([...RECORD_FAMILIES].sort()).toEqual(
      Object.keys(fragment(1))
        .filter((key) => !HEADER.includes(key))
        .sort(),
    )
  })

  test('are the segment domains, in order, plus the working tree, with header-only metadata', () => {
    const cacheDir = mkdtempSync(join(tmpdir(), 'tia-families-'))
    try {
      const committed = commitRuntimeGraph(cacheDir, {
        expected: null,
        expectedDigest: null,
        graph: fragment(1),
      })
      expect(committed.status).toBe('committed')
      const manifest = JSON.parse(
        readFileSync(join(cacheDir, 'state.json'), 'utf8'),
      ) as { version: number; metadata: object; segments: object }
      expect(manifest.version).toBe(4)
      expect(Object.keys(manifest.metadata)).toEqual(HEADER)
      expect(Object.keys(manifest.segments)).toEqual(DOMAINS)
    } finally {
      rmSync(cacheDir, { recursive: true, force: true })
    }
  })

  describe.each(KEYED)('%s', (family) => {
    test('merges partitions that add different keys', () => {
      const merged = mergePartitionedFragments([
        withEntry(fragment(1), family, 'one', 'a'),
        withEntry(fragment(2), family, 'two', 'b'),
      ])
      expect(merged?.used).toEqual([0, 1])
      expect(merged?.graph[family]).toMatchObject({
        one: sample(family, 'a'),
        two: sample(family, 'b'),
      })
    })

    test('refuses partitions that disagree on a key', () => {
      expect(
        mergePartitionedFragments([
          withEntry(fragment(1), family, 'key', 'a'),
          withEntry(fragment(2), family, 'key', 'b'),
        ]),
      ).toBeNull()
    })

    test('merges concurrent writers that add different keys', () => {
      const expected = graph()
      const merged = mergeConcurrentGraphs(
        expected,
        withEntry(expected, family, 'ours', 'a'),
        withEntry(expected, family, 'theirs', 'b'),
      )
      expect(merged?.[family]).toMatchObject({
        ours: sample(family, 'a'),
        theirs: sample(family, 'b'),
      })
    })

    test('refuses concurrent writers that change a key differently', () => {
      const expected = graph()
      expect(
        mergeConcurrentGraphs(
          expected,
          withEntry(expected, family, 'key', 'a'),
          withEntry(expected, family, 'key', 'b'),
        ),
      ).toBeNull()
    })
  })

  test('pools referenced content-addressed maps instead of conflict-checking them', () => {
    const left = fragment(1)
    const right = fragment(2)
    const alternate = { ...TEMPLATE, s: { 0: 0 } }
    left.coverageMaps = { same: TEMPLATE }
    right.coverageMaps = { same: alternate }
    left.collectionCoverage = {
      file: { 'src/a.ts': { b: {}, f: {}, map: 'same', s: {} } },
    }
    right.collectionCoverage = structuredClone(left.collectionCoverage)
    const merged = mergePartitionedFragments([left, right])
    expect(merged?.graph.coverageMaps).toEqual({ same: alternate })
    expect(merged?.graph.collectionCoverage).toEqual(left.collectionCoverage)
  })
})
