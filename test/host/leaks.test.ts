import { spawn } from 'node:child_process'
import {
  closeSync,
  mkdtempSync,
  openSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'
import { afterEach, describe, expect, test } from 'vitest'

import type { FinishedSpan } from '../../src/native/binding-types.ts'
import { createObserver, writeCrashReport } from '../../src/native/observe.ts'
import { assertNoLeak } from '../support/leak.ts'
import { TYPESCRIPT_FLAGS } from '../support/node-version.ts'

const directories: string[] = []
function scratch(): string {
  const path = mkdtempSync(join(tmpdir(), 'tiacore-host-leak-'))
  directories.push(path)
  return path
}
afterEach(() => {
  for (const path of directories.splice(0))
    rmSync(path, { force: true, recursive: true })
})
function span(id: number): FinishedSpan {
  return {
    attributes: {},
    durationMs: 1,
    name: 'tia.test.stage',
    spanId: String(id),
    startUnixNanos: '0',
    status: 'success',
    traceId: 'trace',
  }
}

describe('native observers', () => {
  test('repeated creation and flush with file exporters retains no JavaScript state', async () => {
    const dir = scratch()
    let index = 0
    const result = await assertNoLeak(
      () => {
        const observer = createObserver({
          traceFile: join(dir, 'trace.json'),
          metricsFile: join(dir, 'metrics.prom'),
        })
        observer.recordSpan(span(index++))
        observer.recordRun('success', 1)
        observer.flush()
      },
      { bytesPerOperation: 16_384, iterations: 30 },
    )
    expect(result.bytesPerOperation).toBeLessThan(16_384)
    expect(readdirSync(dir).sort()).toEqual(['metrics.prom', 'trace.json'])
  }, 120_000)

  test('keeps one metric series per outcome however many runs report', async () => {
    const observer = createObserver({})
    observer.recordRun('success', 1)
    observer.recordRun('failure', 1)
    const series = () =>
      observer
        .metricsText()
        .split('\n')
        .filter((line) => line.startsWith('tia_runs_total'))
    const before = series().map((line) => line.split(' ')[0])
    const result = await assertNoLeak(() => observer.recordRun('success', 1), {
      bytesPerOperation: 256,
      iterations: 2_000,
    })
    expect(result.bytesPerOperation).toBeLessThan(256)
    expect(series().map((line) => line.split(' ')[0])).toEqual(before)
    expect(before).toHaveLength(2)
  })

  test('bounds buffered spans when the collector is unavailable', async () => {
    const observer = createObserver({ otlpUrl: 'http://127.0.0.1:1' })
    let index = 0
    const result = await assertNoLeak(
      () => observer.recordSpan(span(index++)),
      { batches: 3, bytesPerOperation: 2048, iterations: 2500 },
    )
    expect(result.bytesPerOperation).toBeLessThan(2048)
    expect(observer.snapshot()).toHaveLength(10_000)
  }, 120_000)
})

describe('crash reports', () => {
  test('retain the newest reports and leave other files alone', async () => {
    const directory = scratch()
    writeFileSync(join(directory, 'other.json'), 'preserve')
    let tick = 0
    const result = await assertNoLeak(
      () => {
        writeCrashReport('boom', {
          argv: ['verify'],
          directory,
          now: new Date(Date.UTC(2026, 0, 1, 0, 0, ++tick)).toISOString(),
        })
      },
      { bytesPerOperation: 2048, iterations: 60 },
    )
    expect(result.bytesPerOperation).toBeLessThan(2048)
    const names = readdirSync(directory)
      .filter((name) => name.startsWith('crash-'))
      .sort()
    expect(names).toHaveLength(20)
    expect(names.at(-1)).toContain(
      new Date(Date.UTC(2026, 0, 1, 0, 0, tick))
        .toISOString()
        .replaceAll(':', '-'),
    )
    expect(readdirSync(directory)).toContain('other.json')
  })
})

describe('the OTLP exporter', () => {
  test('sends finished spans and configured headers to a real collector', async () => {
    const received: {
      body: string
      authorization: string | undefined
      tenant: string | undefined
      url: string | undefined
    }[] = []
    const server = createServer((request, response) => {
      const chunks: Buffer[] = []
      request.on('data', (chunk: Buffer) => chunks.push(chunk))
      request.on('end', () => {
        received.push({
          body: Buffer.concat(chunks).toString('utf8'),
          authorization: request.headers.authorization,
          tenant: request.headers['x-tenant'] as string | undefined,
          url: request.url,
        })
        response.end('{}')
      })
    })
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
    try {
      const address = server.address()
      if (address === null || typeof address === 'string')
        throw new Error('collector has no port')
      const module = pathToFileURL(
        join(process.cwd(), 'src/native/observe.ts'),
      ).href
      const program = `import { createObserver } from ${JSON.stringify(module)};
        const observer = createObserver({ otlpUrl: ${JSON.stringify(`http://127.0.0.1:${address.port}`)}, otlpHeaders: { authorization: 'Bearer abc', 'x-tenant': 'team a' } });
        observer.recordSpan(${JSON.stringify(span(5))}); observer.flush();`
      const child = spawn(
        process.execPath,
        [...TYPESCRIPT_FLAGS, '--input-type=module', '-e', program],
        { stdio: ['ignore', 'ignore', 'pipe'] },
      )
      let stderr = ''
      child.stderr.on('data', (chunk: Buffer) => {
        stderr += chunk
      })
      const code = await new Promise<number | null>((resolve, reject) => {
        child.once('error', reject)
        child.once('close', resolve)
      })
      expect(code, stderr).toBe(0)
      const traces = received.filter((request) => request.url === '/v1/traces')
      expect(traces).toHaveLength(1)
      expect(traces[0]).toMatchObject({
        authorization: 'Bearer abc',
        tenant: 'team a',
      })
      expect(traces[0]?.body).toContain('tia.test.stage')
      expect(traces[0]?.body).toContain('tiacore')
    } finally {
      server.closeAllConnections()
      await new Promise<void>((resolve) => server.close(() => resolve()))
    }
  })
})

describe('the leak check itself', () => {
  test('fails on timers that are never cleared', async () => {
    const timers: NodeJS.Timeout[] = []
    try {
      await expect(
        assertNoLeak(() => timers.push(setInterval(() => undefined, 1e6)), {
          bytesPerOperation: 1e6,
          iterations: 10,
        }),
      ).rejects.toThrow(/active handles grew/u)
    } finally {
      for (const timer of timers) clearInterval(timer)
    }
  })

  test('fails on file descriptors that are never closed', async () => {
    if (process.platform === 'win32') return
    const opened: number[] = []
    try {
      await expect(
        assertNoLeak(() => opened.push(openSync(process.execPath, 'r')), {
          bytesPerOperation: 1e6,
          iterations: 10,
        }),
      ).rejects.toThrow(/file descriptors grew/u)
    } finally {
      for (const descriptor of opened) closeSync(descriptor)
    }
  })
})
