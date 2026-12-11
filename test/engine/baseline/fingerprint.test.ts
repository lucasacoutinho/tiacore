import { symlinkSync, truncateSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

import { afterEach, describe, expect, test } from 'vitest'

import { VERSION } from '../../../src/core/version.ts'
import {
  fingerprintRuntime,
  fingerprintProject,
  hashFile,
} from '../../../src/native/engine.ts'
import { sha256Hex } from '../../../src/native/protocol.ts'
type FingerprintOptions = NonNullable<
  Parameters<typeof fingerprintProject>[0]['options']
>

const hashBytes = (value: string | Uint8Array) =>
  sha256Hex(typeof value === 'string' ? Buffer.from(value) : Buffer.from(value))
const DELETED_HASH = '<deleted>'
const UNAVAILABLE_HASH = '<unavailable>'
import { legacy } from '../../support/legacy.ts'
import { cleanupScratch, put, scratch } from '../support/repos.ts'

const oracle = await legacy<{
  hashBytes: typeof hashBytes
  hashFile: (path: string) => string
}>('engine/baseline/fingerprint.js')
const constants = await legacy<{ STRUCTURAL_FILE_PATTERN: RegExp }>(
  'shared/constants.js',
)

const options: FingerprintOptions = {
  exclude: ['**/dist/**'],
  frameworkFingerprint: 'vitest-5',
  ignoreChanges: ['docs/**'],
  include: ['**/*.ts'],
  onUnknownChange: 'full',
}

const fingerprint = (
  root: string,
  extra: string[] = [],
  opts = options,
  bunVersion?: string,
) =>
  fingerprintProject({
    root,
    options: opts,
    extraFiles: extra,
    environment: {
      nodeVersion: process.versions.node,
      ...(bunVersion === undefined ? {} : { bunVersion }),
    },
  })

afterEach(cleanupScratch)

describe('hashing', () => {
  test('hashBytes is sha256 hex of strings and bytes', () => {
    expect(hashBytes('abc')).toBe(oracle.hashBytes('abc'))
    expect(hashBytes(Buffer.from('abc'))).toBe(oracle.hashBytes('abc'))
    expect(hashBytes(new Uint8Array([97, 98, 99]))).toBe(
      oracle.hashBytes('abc'),
    )
  })

  test('hashFile agrees with 1.x and uses the sentinels', async () => {
    const root = scratch()
    put(root, 'a.ts', 'content')
    symlinkSync(join(root, 'missing'), join(root, 'broken'))
    symlinkSync(join(root, 'a.ts'), join(root, 'link'))
    const hash = (name: string) => hashFile(join(root, name))
    expect(await hash('a.ts')).toBe(oracle.hashFile(join(root, 'a.ts')))
    expect(await hash('link')).toBe(await hash('a.ts'))
    expect(await hash('nope.ts')).toBe(DELETED_HASH)
    expect(await hash('broken')).toBe(DELETED_HASH)
    expect(await hash('nope/under/missing.ts')).toBe(DELETED_HASH)
    expect(await hash('.')).toBe(UNAVAILABLE_HASH)
    expect(DELETED_HASH).toBe('<deleted>')
    expect(UNAVAILABLE_HASH).toBe('<unavailable>')
  })

  test('hashFile refuses files of 2 GiB and more without reading them', async () => {
    const root = scratch()
    const big = join(root, 'big')
    writeFileSync(big, '')
    truncateSync(big, 2 ** 31)
    expect(hashFile(big)).toBe(UNAVAILABLE_HASH)
  })

  test('hashes and closes files on either side of the stream buffer size', () => {
    const root = scratch()
    for (const size of [65535, 65537, 256 * 1024]) {
      const file = join(root, 'payload')
      const content = Buffer.alloc(size, 42)
      writeFileSync(file, content)
      expect(hashFile(file)).toBe(oracle.hashBytes(content))
    }
  })
})

describe('project fingerprint', () => {
  test('keeps the structural file pattern of 1.x', () => {
    for (const name of [
      'package.json',
      'package-lock.json',
      'pnpm-lock.yaml',
      'yarn.lock',
      'bun.lock',
      'bun.lockb',
      'tsconfig.json',
      'tsconfig.build.json',
      'jsconfig.json',
      'vite.config.ts',
      'vitest.config.mts',
      'vitest.config.js',
      'vitest.unit.config.ts',
      'sub/package.json',
      'vitest.workspace.ts',
      'xpackage.json',
    ]) {
      const root = scratch()
      const original = fingerprint(root)
      put(root, name)
      expect(fingerprint(root) !== original, name).toBe(
        constants.STRUCTURAL_FILE_PATTERN.test(name),
      )
    }
  })

  test('binds to structure, options, platform, Node major, runtime and version', async () => {
    const root = scratch()
    put(root, 'package.json', '{}\n')
    put(root, 'src/a.ts')
    const base = await fingerprint(root)
    expect(base).toMatch(/^[a-f0-9]{64}$/u)
    expect(await fingerprint(root)).toBe(base)

    const expected = hashBytes(
      JSON.stringify({
        arch: process.arch,
        exclude: options.exclude,
        frameworks: options.frameworkFingerprint,
        ignoreChanges: options.ignoreChanges,
        include: options.include,
        node: process.versions.node.split('.')[0],
        onUnknownChange: options.onUnknownChange,
        platform: process.platform,
        plugin: VERSION,
        runtime: fingerprintRuntime(),
        structural: [['package.json', hashBytes('{}\n')]],
      }),
    )
    expect(base).toBe(expected)

    for (const changed of [
      { ...options, exclude: [] },
      { ...options, include: ['**/*.js'] },
      { ...options, ignoreChanges: [] },
      { ...options, frameworkFingerprint: 'vitest-6' },
      { ...options, onUnknownChange: 'ignore' as const },
    ]) {
      expect(await fingerprint(root, [], changed)).not.toBe(base)
    }
  })

  test('names Bun by its major and Node.js otherwise', () => {
    expect(fingerprintRuntime()).toBe('node')
    expect(fingerprintRuntime(undefined)).toBe('node')
    expect(fingerprintRuntime('')).toBe('node')
    expect(fingerprintRuntime('.')).toBe('node')
    expect(fingerprintRuntime('1.4.4')).toBe('bun-1')
    expect(fingerprintRuntime('1.9.0')).toBe('bun-1')
    expect(fingerprintRuntime('2.0.0')).toBe('bun-2')
    expect(fingerprintRuntime('1.4.4')).toBe('bun-1')
  })

  test('a Bun fingerprint differs from Node when the Node major matches', async () => {
    const root = scratch()
    put(root, 'package.json', '{}\n')
    const nodeMajor = process.versions.node.split('.')[0]
    const payload = (runtime: string) =>
      hashBytes(
        JSON.stringify({
          arch: process.arch,
          exclude: options.exclude,
          frameworks: options.frameworkFingerprint,
          ignoreChanges: options.ignoreChanges,
          include: options.include,
          node: nodeMajor,
          onUnknownChange: options.onUnknownChange,
          platform: process.platform,
          plugin: VERSION,
          runtime,
          structural: [['package.json', hashBytes('{}\n')]],
        }),
      )

    const onNode = fingerprint(root, [], options, undefined)
    const onBun = fingerprint(root, [], options, '1.4.4')
    expect(onNode).toBe(payload('node'))
    expect(onBun).toBe(payload('bun-1'))
    expect(onBun).not.toBe(onNode)
    expect(fingerprint(root, [], options, '1.9.0')).toBe(onBun)
    expect(fingerprint(root, [], options, '2.0.0')).toBe(payload('bun-2'))
    expect(fingerprint(root, [], options, '')).toBe(onNode)
  })

  test('hashes structural files of the root only, and not through symlinks', async () => {
    const root = scratch()
    put(root, 'package.json', '{}\n')
    const base = await fingerprint(root)
    put(root, 'sub/package.json', 'nested\n')
    put(root, 'src/a.ts', 'source\n')
    expect(await fingerprint(root)).toBe(base)
    put(root, 'package.json', '{"changed":1}\n')
    const changed = await fingerprint(root)
    expect(changed).not.toBe(base)
    put(root, 'real-lock', 'x')
    symlinkSync(join(root, 'real-lock'), join(root, 'yarn.lock'))
    expect(await fingerprint(root)).toBe(changed)
    put(root, 'vitest.config.ts', 'export default {}\n')
    expect(await fingerprint(root)).not.toBe(changed)
  })

  test('adds extra files, sorted, with a deleted marker for missing ones', async () => {
    const root = scratch()
    put(root, 'package.json', '{}\n')
    const base = await fingerprint(root)
    const withMissing = await fingerprint(root, ['custom.config', ''])
    expect(withMissing).not.toBe(base)
    expect(await fingerprint(root, ['', 'custom.config'])).toBe(withMissing)
    put(root, 'custom.config', 'now present')
    expect(await fingerprint(root, ['custom.config'])).not.toBe(withMissing)
    expect(await fingerprint(root, ['custom.config', 'package.json'])).toBe(
      await fingerprint(root, ['package.json', 'custom.config']),
    )
  })

  test('fails with an I/O error when the root cannot be read', async () => {
    expect(() => fingerprint('/definitely/not/here')).toThrow(
      expect.objectContaining({ _tag: 'TiaIo' }),
    )
  })
})
