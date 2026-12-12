import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from 'node:fs'
import { hostname, tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterEach, describe, expect, test } from 'vitest'
import { commitRuntimeGraph } from '../../../src/native/store.ts'
import { baseGraph } from '../support/graphs.ts'

const dirs: string[] = []
function directory() {
  const dir = mkdtempSync(join(tmpdir(), 'tia-lock-'))
  dirs.push(dir)
  return dir
}
afterEach(() => {
  for (const dir of dirs.splice(0))
    rmSync(dir, { recursive: true, force: true })
})
const entries = (dir: string) =>
  readdirSync(dir).filter((entry) => entry.startsWith('state.lock'))
function writeLock(dir: string, owner: string, ageMs = 0) {
  const path = join(dir, 'state.lock')
  mkdirSync(path)
  writeFileSync(join(path, 'owner.json'), owner)
  if (ageMs > 0) {
    const time = new Date(Date.now() - ageMs)
    utimesSync(path, time, time)
  }
}
function commit(dir: string, lockTimeoutMs = 1_000, staleLockMs = 10_000) {
  return commitRuntimeGraph(dir, {
    expected: null,
    expectedDigest: null,
    graph: baseGraph(),
    lockTimeoutMs,
    staleLockMs,
  })
}

describe('commit lock', () => {
  test('waits while another reclaimer works', () => {
    const dir = directory()
    writeLock(
      dir,
      JSON.stringify({
        createdAt: Date.now() - 60_000,
        hostname: 'another-host.invalid',
        pid: 1,
        token: 'stale',
      }),
    )
    mkdirSync(join(dir, 'state.lock.reclaim'))
    const started = Date.now()
    expect(commit(dir, 300, 1_000).status).toBe('conflict')
    expect(Date.now() - started).toBeGreaterThanOrEqual(250)
    expect(existsSync(join(dir, 'state.lock', 'owner.json'))).toBe(true)
  })

  test('judges a lock with an impossible pid or creation time by its age', () => {
    for (const owner of [
      '{"createdAt":1e999,"hostname":"another-host.invalid","pid":1,"token":"x"}',
      JSON.stringify({
        createdAt: Date.now(),
        hostname: hostname(),
        pid: 0,
        token: 'x',
      }),
      JSON.stringify({
        createdAt: Date.now(),
        hostname: hostname(),
        pid: -1,
        token: 'x',
      }),
    ]) {
      const dir = directory()
      writeLock(dir, owner, 60_000)
      expect(commit(dir).status).toBe('committed')
      expect(entries(dir)).toEqual([])
    }
  })

  test('deletes locks a crashed release left renamed aside', () => {
    const dir = directory()
    const leftover = join(dir, 'state.lock.releasing.crashed')
    mkdirSync(leftover)
    writeFileSync(join(leftover, 'owner.json'), '{}')
    expect(commit(dir).status).toBe('committed')
    expect(entries(dir)).toEqual([])
  })
})
