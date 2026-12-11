import { spawn } from 'node:child_process'
import { createServer, type IncomingMessage } from 'node:http'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { afterEach, describe, expect, test } from 'vitest'

import { startDevtools } from '../../src/native/observe.ts'
import type { SpanSummary } from '../../src/native/binding-types.ts'

// The CLI and its prepare and commit operations share one observability client.

const cli = fileURLToPath(new URL('../../dist/entries/cli.js', import.meta.url))

const directories: string[] = []
const servers: (() => void)[] = []

afterEach(() => {
  for (const stop of servers.splice(0)) stop()
  for (const path of directories.splice(0))
    rmSync(path, { force: true, recursive: true })
})

function scratch(): string {
  const path = mkdtempSync(join(tmpdir(), 'tiacore-single-client-'))
  directories.push(path)
  return path
}

function listen(): { port: number; summary: () => Promise<SpanSummary> } {
  const server = startDevtools(0, 50)
  servers.push(() => server.close())
  const port = Number(new URL(server.url()).port)
  return {
    port,
    summary: async () =>
      (
        await fetch(`http://127.0.0.1:${port}/summary`)
      ).json() as Promise<SpanSummary>,
  }
}

interface Finished {
  readonly code: number | null
  readonly stderr: string
}

/** Runs `tiacore <args>` as a real process and waits for it to end. */
function tiacore(
  cwd: string,
  args: readonly string[],
  env: Record<string, string>,
): Promise<Finished> {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [cli, ...args], {
      cwd,
      env: { ...process.env, ...env },
      stdio: ['ignore', 'ignore', 'pipe'],
    })
    let stderr = ''
    child.stderr.on('data', (chunk: Buffer) => (stderr += chunk))
    child.once('error', reject)
    child.once('close', (code) => resolve({ code, stderr }))
  })
}

describe('one client per process', () => {
  test('a command and the engine runs it starts share one devtools connection', async () => {
    const server = listen()
    const port = server.port
    const finished = await tiacore(scratch(), ['doctor', '--perf', '--json'], {
      TIACORE_DEVTOOLS: `ws://localhost:${port}`,
    })
    expect(finished.code, finished.stderr).toBe(0)
    expect(finished.stderr).toBe('')
    const summary = await server.summary()
    // Both layers of the program reported: the CLI command and the engine.
    expect(summary.names.map((stats) => stats.name)).toEqual(
      expect.arrayContaining(['tia.cli.doctor', 'tia.prepare', 'tia.commit']),
    )
    expect(summary.connections).toBe(1)
    expect(new Set(summary.slowest.map((span) => span.client))).toEqual(
      new Set([1]),
    )
  }, 60_000)

  test('a command and the engine runs it starts share one OTLP exporter stack', async () => {
    const requests: string[] = []
    const collector = createServer((request: IncomingMessage, response) => {
      request.resume()
      request.once('end', () => {
        requests.push(request.url ?? '')
        response.writeHead(200, { 'content-type': 'application/json' })
        response.end('{}')
      })
    })
    await new Promise<void>((resolve) =>
      collector.listen(0, '127.0.0.1', resolve),
    )
    try {
      const address = collector.address()
      if (address === null || typeof address === 'string')
        throw new Error('the collector has no port')
      const finished = await tiacore(
        scratch(),
        ['doctor', '--perf', '--json'],
        { TIACORE_OTLP_URL: `http://127.0.0.1:${address.port}` },
      )
      expect(finished.code, finished.stderr).toBe(0)
      // One exporter stack sends one request per signal on shutdown.
      expect(requests.filter((url) => url.endsWith('/v1/traces'))).toHaveLength(
        1,
      )
      expect(
        requests.filter((url) => url.endsWith('/v1/metrics')),
      ).toHaveLength(1)
    } finally {
      await new Promise((resolve) => collector.close(resolve))
    }
  }, 60_000)
})
