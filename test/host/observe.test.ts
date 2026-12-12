import { spawnSync } from 'node:child_process'
import { pathToFileURL } from 'node:url'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterEach, describe, expect, test } from 'vitest'

import type { FinishedSpan } from '../../src/native/binding-types.ts'
import { createObserver, writeCrashReport } from '../../src/native/observe.ts'
import { assertNoLeak } from '../support/leak.ts'
import { TYPESCRIPT_FLAGS } from '../support/node-version.ts'

const directories: string[] = []
function directory(): string {
  const path = mkdtempSync(join(tmpdir(), 'tiacore-observe-'))
  directories.push(path)
  return path
}
afterEach(() => {
  for (const path of directories.splice(0))
    rmSync(path, { force: true, recursive: true })
})
function span(value: number): FinishedSpan {
  return {
    attributes: { value },
    durationMs: 1,
    name: 'tia.test.stage',
    spanId: String(value),
    startUnixNanos: '0',
    status: 'success',
    traceId: 'trace',
  }
}
function values(path: string): number[] {
  const trace: { spans: FinishedSpan[] } = JSON.parse(
    readFileSync(path, 'utf8'),
  )
  return trace.spans.map((entry) => entry.attributes['value'] as number)
}

describe('native observability exporters', () => {
  test.skipIf(process.platform === 'win32')(
    'flushes without blocking when an output is a named pipe',
    () => {
      const pipe = join(directory(), 'output')
      expect(spawnSync('mkfifo', [pipe]).status).toBe(0)
      const module = pathToFileURL(
        join(process.cwd(), 'src/native/observe.ts'),
      ).href
      const program = `import { createObserver } from ${JSON.stringify(module)};
      const observer = createObserver({ traceFile: process.argv[1], metricsFile: process.argv[1] });
      observer.recordSpan(${JSON.stringify(span(1))}); observer.flush();`
      const child = spawnSync(
        process.execPath,
        [...TYPESCRIPT_FLAGS, '--input-type=module', '-e', program, pipe],
        { encoding: 'utf8', timeout: 8000 },
      )
      expect(child.error).toBeUndefined()
      expect(child.status, child.stderr).toBe(0)
    },
  )

  test('flushes spans and Prometheus metrics to files', () => {
    const dir = directory()
    const traceFile = join(dir, 'trace.json')
    const metricsFile = join(dir, 'metrics.prom')
    const observer = createObserver({ traceFile, metricsFile })
    observer.recordSpan(span(21))
    observer.recordRun('success', 2, 700)
    observer.flush()
    expect(values(traceFile)).toEqual([21])
    const metrics = readFileSync(metricsFile, 'utf8')
    expect(metrics).toContain('tia_runs_total{outcome="success"} 1')
    expect(metrics).toContain('tia_heap_used_bytes 700')
  })

  test('shares trace history across concurrent and reopened observers', () => {
    const traceFile = join(directory(), 'trace.json')
    const first = createObserver({ traceFile })
    const second = createObserver({ traceFile })
    first.recordSpan(span(0))
    second.recordSpan(span(1))
    first.flush()
    second.recordSpan(span(2))
    second.flush()
    const reopened = createObserver({ traceFile })
    reopened.recordSpan(span(3))
    reopened.flush()
    expect(values(traceFile)).toEqual([0, 1, 2, 3])
  })

  test('keeps the newest spans across reopenings', () => {
    const traceFile = join(directory(), 'trace.json')
    const first = createObserver({ traceFile })
    for (let index = 0; index < 10_000; index++) first.recordSpan(span(index))
    first.flush()
    const second = createObserver({ traceFile })
    second.recordSpan(span(10_000))
    second.flush()
    const recorded = values(traceFile)
    expect(recorded).toHaveLength(10_000)
    expect(recorded[0]).toBe(1)
    expect(recorded.at(-1)).toBe(10_000)
  })

  test('reuses the most recent trace if its file is removed', () => {
    const traceFile = join(directory(), 'trace.json')
    const first = createObserver({ traceFile })
    first.recordSpan(span(1))
    first.flush()
    rmSync(traceFile)
    const second = createObserver({ traceFile })
    second.recordSpan(span(2))
    second.flush()
    expect(values(traceFile)).toEqual([1, 2])
  })

  test('releases JavaScript state as output paths change', async () => {
    const dir = directory()
    let index = 0
    const result = await assertNoLeak(
      () => {
        const id = index++
        const observer = createObserver({
          traceFile: join(dir, `trace-${id}.json`),
          metricsFile: join(dir, `metrics-${id}.prom`),
        })
        observer.recordSpan(span(id))
        observer.flush()
      },
      { iterations: 100, batches: 3, bytesPerOperation: 1000 },
    )
    expect(result.bytesPerOperation).toBeLessThanOrEqual(1000)
  }, 30_000)
})

describe('crash reports', () => {
  test('records cause, runtime and redacted arguments', () => {
    const path = writeCrashReport('RangeError: boom', {
      argv: ['plan', '--token', 'abc', '--api-key=xyz', '--graph', 'g.json'],
      directory: directory(),
      now: '2026-10-25T01:02:03.000Z',
    })
    expect(path).not.toBeNull()
    const report = JSON.parse(readFileSync(path ?? '', 'utf8'))
    expect(report).toMatchObject({
      argv: [
        'plan',
        '--token',
        '<redacted>',
        '--api-key=<redacted>',
        '--graph',
        'g.json',
      ],
      runtime: 'rust',
      time: '2026-10-25T01:02:03.000Z',
    })
    expect(report.cause).toContain('RangeError: boom')
    expect(JSON.stringify(report)).not.toContain('xyz')
  })
  test('does not throw when a report cannot be written', () => {
    expect(writeCrashReport('x', { directory: '\0invalid' })).toBeNull()
  })
})
