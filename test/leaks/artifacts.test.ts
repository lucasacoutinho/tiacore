import { readdirSync } from 'node:fs'
import { join } from 'node:path'

import { afterEach, describe, expect, test, vi } from 'vitest'

import { tia } from '../../src/entries/artifacts.ts'
import { assertNoLeak } from '../support/leak.ts'
import {
  graph,
  privateKeyPem,
  temporaryRoot,
  writeStored,
} from '../artifacts/support.ts'

// Publishing builds a zip, signs it and rewrites a manifest. A CI
// agent that publishes after every run must not grow, in memory or on disk.

describe('artifact publishing', () => {
  afterEach(() => vi.useRealTimers())

  test('publishing again retains nothing in memory and adds exactly one archive', async () => {
    const root = temporaryRoot('tiacore-publish-leak-')
    const cacheDir = join(root, '.tia/node')
    await writeStored(
      cacheDir,
      graph('node-22-linux', {
        baseline: { sha: 'baseline-abc', source: 'git', workingTree: {} },
      }),
    )
    const publisher = tia({
      artifactId: 'build-1',
      cacheDir: '.tia/node',
      filesystem: { baseUrl: 'https://artifacts.example/tia' },
      producer: 'leak-test',
      root,
      runId: 'run-1',
      runner: 'node',
      signing: { keyId: 'leak-key', privateKey: privateKeyPem },
    })
    const output = join(root, '.tia-artifacts')
    const started = Date.now()
    let publishes = 0
    vi.useFakeTimers({ toFake: ['Date'] })
    const promote = async () => {
      vi.setSystemTime(started + publishes)
      publishes += 1
      await publisher.promote()
    }
    await promote()
    const result = await assertNoLeak(promote, {
      batches: 3,
      bytesPerOperation: 32_768,
      iterations: 15,
    })
    expect(result.bytesPerOperation).toBeLessThan(32_768)
    // Each signing time gives the archive a distinct digest, and all writes
    // happen inside the retention grace window.
    const files = readdirSync(output)
    expect(files.filter((name) => name.endsWith('.zip'))).toHaveLength(
      publishes,
    )
    expect(files.filter((name) => name === 'manifest.json')).toHaveLength(1)
    expect(files).toHaveLength(publishes + 1)
  }, 120_000)
})
