import { join } from 'node:path'
import { describe, expect, test } from 'vitest'

import {
  portableGraphBytes,
  readArtifactArchive,
  restoreGraphFromSourcesAsync,
  writeArtifactArchive,
} from '../../src/native/artifacts.ts'
import { purgeRuntimeGraph } from '../../src/native/store.ts'
import { temporaryRoot } from './support.ts'
import { assertNoLeak } from '../support/leak.ts'
import { coverageGraph } from '../engine/support/graphs.ts'

// Artifact restore and the archive codec hold nothing across runs.

describe('artifact memory', () => {
  test('restoring from a provider retains nothing', async () => {
    const graph = {
      ...coverageGraph(40),
      baseline: { sha: '', source: 'filesystem' as const, workingTree: {} },
    }
    const root = temporaryRoot()
    const cacheDir = join(root, '.tia')
    const result = await assertNoLeak(
      async () => {
        const outcome = await restoreGraphFromSourcesAsync(
          {
            cacheDir,
            fingerprint: graph.fingerprint,
            log: false,
            root,
            sources: [{ callbackIndex: 0, name: 'fixture' }],
            trust: { allowUnsigned: true },
          },
          async () => [{ id: 1, graph }],
        )
        expect(outcome.restored).toBe(true)
        purgeRuntimeGraph(cacheDir)
      },
      { bytesPerOperation: 4_096, iterations: 40 },
    )
    expect(result.bytesPerOperation).toBeLessThan(4_096)
  })

  test('reading and writing archives retains nothing', async () => {
    const graph = coverageGraph(40)
    const bytes = portableGraphBytes(graph, 20 * 1024 * 1024)
    const archive = writeArtifactArchive([{ name: 'graph.json', data: bytes }])
    const result = await assertNoLeak(
      () => {
        const read = readArtifactArchive(archive, undefined)
        if (read === null) throw new Error('archive unreadable')
        return writeArtifactArchive([{ name: 'graph.json', data: bytes }])
      },
      { bytesPerOperation: 4_096, iterations: 20 },
    )
    expect(result.bytesPerOperation).toBeLessThan(4_096)
  })
})
