import type { FileCoverageData } from 'istanbul-lib-coverage'
import { describe, expect, test } from 'vitest'

import type {
  TiaCoverageHits,
  TiaCoverageTemplate,
  TiaRuntimeGraph,
} from '../../../src/core/runtime.ts'
import { compactFileCoverage } from '../../../src/native/engine.ts'
import {
  mergeConcurrentGraphs,
  updateRuntimeGraph,
} from '../../../src/native/store.ts'
import {
  coverageMapId,
  coverageTemplate,
} from '../../../src/runners/shared/coverage-templates.ts'
import { expandCoverageHits } from '../support/coverage.ts'
import { legacy } from '../../support/legacy.ts'
import { baseGraph, coverageGraph } from '../support/graphs.ts'

// Graph-side coverage: every function is compared with 1.x directly.

const oracle = await legacy<{
  compactFileCoverage: typeof compactFileCoverage
  coverageMapId: typeof coverageMapId
  coverageTemplate: typeof coverageTemplate
  expandCoverageHits: typeof expandCoverageHits
}>('engine/state/coverage.js')

const location = (line: number) => ({
  end: { column: 10, line },
  start: { column: 0, line },
})

function fileCoverage(hits: [number, number]): FileCoverageData {
  return {
    b: { 0: hits, 1: [0, 0, 3] },
    branchMap: {
      0: {
        line: 1,
        loc: location(1),
        locations: [location(1), location(2)],
        type: 'if',
      },
      1: { line: 3, loc: location(3), locations: [], type: 'switch' },
    },
    f: { 0: hits[0], 1: 0 },
    fnMap: {
      0: { decl: location(1), line: 1, loc: location(1), name: 'example' },
    },
    path: '/project/src/a.ts',
    s: { 0: hits[0], 1: hits[1], 2: 0 },
    statementMap: { 0: location(1), 1: location(2), 2: location(3) },
  }
}

describe('coverage templates', () => {
  test('zero every counter and keep canonical key order, sharing the maps', () => {
    const file = fileCoverage([2, 0])
    const template = coverageTemplate(file)
    expect(Object.keys(template)).toEqual([
      'b',
      'branchMap',
      'f',
      'fnMap',
      's',
      'statementMap',
    ])
    expect(template.s).toEqual({ 0: 0, 1: 0, 2: 0 })
    expect(template.f).toEqual({ 0: 0, 1: 0 })
    expect(template.b).toEqual({ 0: [0, 0], 1: [0, 0, 0] })
    expect(template.statementMap).toBe(file.statementMap)
    expect(template.branchMap).toBe(file.branchMap)
    expect(template).toEqual(oracle.coverageTemplate(file))
  })

  test('are named by content, not by path', () => {
    const local = coverageTemplate(fileCoverage([1, 0]))
    const ci = coverageTemplate(fileCoverage([5, 5]))
    expect(coverageMapId(local)).toBe(coverageMapId(ci))
    expect(coverageMapId(local)).toMatch(/^[a-f0-9]{64}$/u)
    expect(coverageMapId(local)).toBe(oracle.coverageMapId(local))
    const other = coverageTemplate({ ...fileCoverage([1, 0]), s: { 0: 0 } })
    expect(coverageMapId(other)).not.toBe(coverageMapId(local))
  })

  test('compact into advanced counters and expand to the exact dense data', () => {
    const file = fileCoverage([3, 0])
    const { hits, template } = compactFileCoverage(file)
    expect(hits.map).toBe(coverageMapId(template))
    const { map: _map, ...counters } = hits
    expect(counters).toEqual({
      b: { 0: [3, 0], 1: [0, 0, 3] },
      f: { 0: 3 },
      s: { 0: 3 },
    })
    expect(counters).toEqual(oracle.compactFileCoverage(file).hits)
    const dense = expandCoverageHits(template, 'src/a.ts', hits)
    expect(dense).toEqual({ ...file, path: 'src/a.ts' })
    expect(dense).toEqual(oracle.expandCoverageHits(template, 'src/a.ts', hits))
    expect(dense.statementMap).toStrictEqual(template.statementMap)
    const untouched = compactFileCoverage(fileCoverage([0, 0]))
    expect(untouched.hits.b).toEqual({ 1: [0, 0, 3] })
  })

  test('expansion never mutates the template or the hits', () => {
    const template = coverageTemplate(fileCoverage([0, 0]))
    const frozen = structuredClone(template)
    const hits: Omit<TiaCoverageHits, 'map'> = {
      b: { 0: [1, 1] },
      f: { 0: 1 },
      s: { 1: 4 },
    }
    const dense = expandCoverageHits(template, 'x.ts', hits)
    dense.b[1]![0] = 99
    dense.s[0] = 99
    expect(template).toEqual(frozen)
    expect(hits.s).toEqual({ 1: 4 })
  })
})

describe('coverage map bookkeeping', () => {
  test('preserves referenced maps and prunes unreferenced maps on update', () => {
    const graph = coverageGraph(4)
    graph.collectionCoverage['test/a.test.ts'] = {
      'src/b.ts': { b: {}, f: {}, map: 'collection', s: {} },
    }
    graph.coverageMaps.collection = graph.coverageMaps
      .shared as TiaCoverageTemplate
    graph.coverageMaps.orphan = graph.coverageMaps.collection
    const updated = updateRuntimeGraph({
      root: process.cwd(),
      presentFiles: Object.keys(graph.edges),
      previous: graph,
      header: {
        baseline: graph.baseline,
        complete: graph.complete,
        coverageComplete: graph.coverageComplete,
        fingerprint: graph.fingerprint,
        updatedAt: graph.updatedAt,
      },
    })
    expect(Object.keys(updated.coverageMaps).sort()).toEqual([
      'collection',
      'shared',
    ])
    expect(Object.keys(graph.coverageMaps).sort()).toEqual([
      'collection',
      'orphan',
      'shared',
      'unused',
    ])
  })

  test('copying a native graph preserves detached records and maps', () => {
    const graph = coverageGraph(4)
    const copy = mergeConcurrentGraphs(graph, graph, graph)
    if (copy === null) throw new Error('Unchanged graphs did not merge')
    const { unused: _unused, ...referencedMaps } = graph.coverageMaps
    expect(copy).toEqual({ ...graph, coverageMaps: referencedMaps })
    expect(graph.coverageMaps.unused).toBeDefined()
    expect(copy.coverageMaps).not.toBe(graph.coverageMaps)
    expect(copy.coverageMaps.shared).toStrictEqual(graph.coverageMaps.shared)
    expect(copy.testCoverage).not.toBe(graph.testCoverage)
    expect(copy.testCoverage['case-000000']).not.toBe(
      graph.testCoverage['case-000000'],
    )
    delete copy.coverageMaps.shared
    copy.results['case-000000']!.state = 'failed'
    expect(graph.coverageMaps.shared).toBeDefined()
    expect(graph.results['case-000000']!.state).toBe('passed')
  })

  test('an empty graph references nothing', () => {
    const graph: TiaRuntimeGraph = baseGraph()
    expect(Object.keys(graph.coverageMaps)).toHaveLength(0)
  })
})
