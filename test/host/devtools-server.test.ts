import { describe, expect, test } from 'vitest'

import type {
  FinishedSpan,
  SpanSummary,
} from '../../src/native/binding-types.ts'
import {
  createObserver,
  probeDevtoolsReachable,
  startDevtools,
} from '../../src/native/observe.ts'
import { assertNoLeak } from '../support/leak.ts'

const span = (name: string, status: FinishedSpan['status']): FinishedSpan => ({
  attributes: {},
  durationMs: 2,
  name,
  spanId: name,
  startUnixNanos: '0',
  status,
  traceId: '0123456789abcdef0123456789abcdef',
  ...(status === 'failure' ? { errorMessage: 'store is locked' } : {}),
})

async function summary(url: string): Promise<SpanSummary> {
  return (
    await fetch(`http://127.0.0.1:${new URL(url).port}/summary`)
  ).json() as Promise<SpanSummary>
}

describe('tiacore devtools server', () => {
  test('receives spans and metrics over a real WebSocket', async () => {
    const server = startDevtools(0, 50)
    try {
      const client = createObserver({ devtools: server.url() })
      client.recordSpan(span('tia.test.stage', 'success'))
      client.recordSpan(span('tia.test.failing', 'failure'))
      client.recordRun('success', 2)
      client.flush()
      const result = await summary(server.url())
      expect(result.names.map((row) => row.name).sort()).toEqual([
        'tia.test.failing',
        'tia.test.stage',
      ])
      expect(result.failed[0]).toMatchObject({
        name: 'tia.test.failing',
        message: 'store is locked',
      })
      expect(result.slowest[0]?.durationMs).toBeGreaterThan(0)
      expect(result.metrics).toEqual(
        expect.arrayContaining([
          expect.objectContaining({ name: 'tia_runs_total', value: '1' }),
        ]),
      )
      expect(result.clients).toBe(0)
      expect(result.connections).toBe(1)
    } finally {
      server.close()
    }
  })

  test('detects a closed server and releases the listener', () => {
    const server = startDevtools(0)
    const url = server.url()
    expect(probeDevtoolsReachable(url, 1000)).toBe(true)
    server.close()
    expect(probeDevtoolsReachable(url, 100)).toBe(false)
    const replacement = startDevtools(Number(new URL(url).port))
    replacement.close()
  })

  test('reports a port that is already in use', () => {
    const server = startDevtools(0)
    try {
      expect(() => startDevtools(Number(new URL(server.url()).port))).toThrow(
        /cannot listen/,
      )
    } finally {
      server.close()
    }
  })

  test('retains nothing across client connects and disconnects', async () => {
    const server = startDevtools(0)
    try {
      const result = await assertNoLeak(
        () => {
          const client = createObserver({ devtools: server.url() })
          client.recordSpan(span('tia.test.stage', 'success'))
          client.flush()
        },
        { batches: 3, bytesPerOperation: 16_384, iterations: 12 },
      )
      expect(result.bytesPerOperation).toBeLessThan(16_384)
      const book = await summary(server.url())
      expect(book.connections).toBeGreaterThanOrEqual(48)
      expect(book.clients).toBe(0)
      expect(book.open).toBe(0)
    } finally {
      server.close()
    }
  }, 120_000)
})
