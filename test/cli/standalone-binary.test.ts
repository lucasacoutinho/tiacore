import { spawnSync } from 'node:child_process'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'

import plans from '../../docs/protocol/conformance/protocol/v1/plans.json' with { type: 'json' }
import { VERSION } from '../../src/core/version.ts'
import { resolveNativeCliPath } from '../../src/entries/core.ts'

describe('standalone native CLI', () => {
  let directory: string

  beforeEach(() => {
    directory = mkdtempSync(join(tmpdir(), 'tiacore-standalone-'))
    vi.stubEnv('TIACORE_NATIVE_CLI', undefined)
  })

  afterEach(() => {
    vi.unstubAllEnvs()
    rmSync(directory, { recursive: true, force: true })
  })

  function invoke(...args: string[]): string {
    const result = spawnSync(resolveNativeCliPath(), args, {
      cwd: directory,
      encoding: 'utf8',
      env: { ...process.env, PATH: '' },
    })
    expect(result.error).toBeUndefined()
    expect(result.status, result.stderr).toBe(0)
    return result.stdout.trim()
  }

  test('prints the release version and help when executed directly', () => {
    expect(invoke('--version')).toBe(VERSION)
    expect(invoke('--help')).toContain('tiacore')
  })

  test('passes doctor with Node.js absent', () => {
    const report = JSON.parse(invoke('doctor', '--json'))
    expect(report).toMatchObject({ ok: true, tiacore: VERSION })
    expect(report.checks).toContainEqual(
      expect.objectContaining({
        id: 'node',
        status: 'warn',
        detail: 'Node.js was not found on PATH',
      }),
    )
  })

  test('plans from a protocol fixture with Node.js absent', () => {
    const vector = plans.vectors.find(
      ({ name }) => name === 'selects an observed suite and its dependency',
    )
    if (vector === undefined) throw new Error('Missing selective plan fixture')
    for (const [file, data] of [
      ['graph.json', plans.graph],
      ['catalog.json', plans.catalog],
      ['changes.json', { files: vector.changes }],
    ] as const) {
      writeFileSync(join(directory, file), JSON.stringify(data))
    }
    const result = invoke(
      'protocol',
      'plan',
      '--graph',
      'graph.json',
      '--catalog',
      'catalog.json',
      '--changes',
      'changes.json',
      '--environment-fingerprint',
      vector.environmentFingerprint,
      '--fingerprint',
      vector.fingerprint,
    )
    expect(JSON.parse(result)).toEqual(vector.expected)
  })

  test('resolves an explicit CLI override relative to the working directory', () => {
    vi.stubEnv('TIACORE_NATIVE_CLI', 'custom/tiacore')
    expect(resolveNativeCliPath()).toBe(resolve('custom/tiacore'))
  })
})
