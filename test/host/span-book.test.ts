import { describe, expect, test } from 'vitest'

import type { FinishedSpan } from '../../src/native/binding-types.ts'
import {
  createObserver,
  renderSpanTree,
  renderSpanTimeline,
} from '../../src/native/observe.ts'
import { assertNoLeak } from '../support/leak.ts'

function span(
  id: number,
  name: string,
  durationMs: number,
  status: FinishedSpan['status'] = 'success',
): FinishedSpan {
  return {
    attributes: {},
    durationMs,
    name,
    spanId: String(id),
    startUnixNanos: '0',
    status,
    traceId: 'trace',
    ...(status === 'failure' ? { errorMessage: 'store is locked\nstack' } : {}),
  }
}

describe('native span book', () => {
  test('totals spans by name and keeps failures distinct from interruptions', () => {
    const observer = createObserver({})
    observer.recordSpan(span(1, 'tia.prepare', 30))
    observer.recordSpan(span(2, 'tia.prepare', 10))
    observer.recordSpan(span(3, 'tia.commit', 5, 'failure'))
    observer.recordSpan(span(4, 'tia.commit', 7, 'interrupted'))
    expect(observer.snapshot()[2]?.errorMessage).toBe('store is locked\nstack')
    const result = observer.summary()
    expect(result).toMatchObject({ ended: 4, open: 0, errors: 1 })
    expect(
      result.names.find((row) => row.name === 'tia.prepare'),
    ).toMatchObject({ count: 2, errors: 0, maxMs: 30, totalMs: 40 })
    expect(result.names.find((row) => row.name === 'tia.commit')).toMatchObject(
      { count: 2, errors: 1 },
    )
    expect(result.failed[0]).toMatchObject({
      name: 'tia.commit',
      message: 'store is locked',
    })
    expect(result.slowest.map((row) => row.durationMs)).toEqual([30, 10, 7, 5])
  })

  test('bounds retained spans, names, failures and slowest rows', () => {
    const observer = createObserver({})
    for (let index = 0; index < 10_050; index++) {
      observer.recordSpan(span(index, `name-${index}`, index % 90, 'failure'))
    }
    const summary = observer.summary()
    expect(observer.snapshot()).toHaveLength(10_000)
    expect(observer.snapshot()[0]?.spanId).toBe('50')
    expect(summary.names).toHaveLength(501)
    expect(summary.names.some((row) => row.name === '(other spans)')).toBe(true)
    expect(summary.slowest).toHaveLength(20)
    expect(summary.failed).toHaveLength(20)
    expect(summary.errors).toBe(10_050)
  })

  test('retains no JavaScript memory per span once bounds are full', async () => {
    const observer = createObserver({})
    let index = 0
    const result = await assertNoLeak(
      () => {
        observer.recordSpan(span(index++, `name-${index % 700}`, index % 50))
      },
      { bytesPerOperation: 64, iterations: 5_000 },
    )
    expect(result.bytesPerOperation).toBeLessThan(64)
    expect(observer.snapshot()).toHaveLength(10_000)
  }, 120_000)
})

describe('native span rendering', () => {
  test('lists slowest spans, totals, failures and the full error count', () => {
    const spans = [
      span(0, 'tia.prepare', 1500),
      ...Array.from({ length: 25 }, (_, index) =>
        span(index + 1, 'tia.commit', 3, 'failure'),
      ),
    ]
    const text = renderSpanTree(spans, {
      title: 'devtools',
      footer: 'Press Ctrl-C to stop.',
    })
    expect(text).toContain('Slowest spans')
    expect(text).toContain('1.50 s  tia.prepare')
    expect(text).toContain('Time by span name')
    expect(text).toContain('Failed spans')
    expect(text).toContain('store is locked')
    expect(text).toContain('errors 25')
    expect(text.endsWith('Press Ctrl-C to stop.\n')).toBe(true)
  })

  test('renders the waiting state and a parent-child timeline', () => {
    expect(renderSpanTree([], { title: 'devtools' })).toContain(
      'Waiting for spans.',
    )
    const parent = span(1, 'tia.prepare', 10)
    const child = { ...span(2, 'tia.commit', 2), parentSpanId: parent.spanId }
    const timeline = renderSpanTimeline([child, parent])
    expect(timeline).toContain('tia.prepare')
    expect(timeline).toMatch(/\s+tia.commit/u)
  })
})
