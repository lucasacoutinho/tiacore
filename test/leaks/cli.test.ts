import { mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { afterAll, beforeAll, describe, expect, test } from 'vitest'

import { runCliAsync } from '../../src/native/cli.ts'
import { startDevtools } from '../../src/native/observe.ts'
import { assertNoLeak } from '../support/leak.ts'

// A process that runs the CLI in-process again and again (a test
// suite, an editor integration, `runCli` from a script) retains nothing per
// invocation, including observability exporters and devtools sockets.

let directory = ''
let graph = ''

beforeAll(() => {
  directory = mkdtempSync(join(tmpdir(), 'tiacore-cli-leak-'))
  graph = join(directory, 'graph.json')
  writeFileSync(
    graph,
    JSON.stringify({
      complete: true,
      environmentFingerprint: 'local',
      fingerprint: 'project',
      observations: [],
      protocolVersion: 1,
      suites: [],
    }),
  )
})

afterAll(() => {
  rmSync(directory, { force: true, recursive: true })
})

describe('CLI invocations', () => {
  test('commands that read a graph retain nothing', async () => {
    const output = join(directory, 'out.json')
    const result = await assertNoLeak(
      async () => {
        expect(
          await runCliAsync(['inspect', '--graph', graph, '--output', output], {
            capture: true,
          }),
        ).toMatchObject({ exitCode: 0 })
        expect(
          await runCliAsync(['doctor', '--graph', graph, '--output', output], {
            capture: true,
          }),
        ).toMatchObject({ exitCode: 0 })
      },
      { bytesPerOperation: 16_384, iterations: 60 },
    )
    expect(result.bytesPerOperation).toBeLessThan(16_384)
  }, 120_000)

  test('a failing command retains nothing either', async () => {
    const result = await assertNoLeak(
      async () => {
        const outcome = await runCliAsync(
          ['inspect', '--graph', join(directory, 'missing.json')],
          { capture: true },
        )
        expect(outcome.exitCode).toBe(1)
      },
      { bytesPerOperation: 16_384, iterations: 60 },
    )
    expect(result.bytesPerOperation).toBeLessThan(16_384)
  }, 120_000)

  test('the install check retains nothing and leaves the project alone', async () => {
    const project = mkdtempSync(join(tmpdir(), 'tiacore-doctor-leak-'))
    const output = join(directory, 'doctor.json')
    try {
      const result = await assertNoLeak(
        async () => {
          expect(
            await runCliAsync(['doctor', '--output', output], {
              capture: true,
              cwd: project,
            }),
          ).toMatchObject({
            exitCode: 0,
          })
        },
        { bytesPerOperation: 32_768, iterations: 30 },
      )
      expect(result.bytesPerOperation).toBeLessThan(32_768)
      expect(readdirSync(project)).toEqual([])
    } finally {
      rmSync(project, { force: true, recursive: true })
    }
  }, 120_000)

  test('starting and stopping the devtools server leaves no listener or socket', async () => {
    const result = await assertNoLeak(
      () => {
        const server = startDevtools(0, 60_000)
        const url = server.url()
        server.close()
        const replacement = startDevtools(Number(new URL(url).port), 60_000)
        replacement.close()
      },
      { batches: 3, bytesPerOperation: 32_768, iterations: 10 },
    )
    expect(result.bytesPerOperation).toBeLessThan(32_768)
  }, 120_000)
})
