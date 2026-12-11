import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { afterEach, expect, test, vi } from 'vitest'

import { TiaCore } from '../../src/entries/core.ts'
import { initRepository } from '../support/runner-project.ts'

const directories: string[] = []

afterEach(() => {
  vi.unstubAllEnvs()
  for (const directory of directories.splice(0)) {
    rmSync(directory, { force: true, recursive: true })
  }
})

test('leaves no partial file behind when writing fails', async () => {
  const root = mkdtempSync(join(tmpdir(), 'tia-snapshot-'))
  directories.push(root)
  mkdirSync(join(root, 'test'))
  writeFileSync(join(root, 'test/example.test.ts'), '// test\n')
  writeFileSync(join(root, 'package.json'), '{"type":"module"}\n')
  writeFileSync(join(root, '.gitignore'), '.tia/\nverification/\n')
  initRepository(root)
  const directory = join(root, 'verification')
  vi.stubEnv('TIA_VERIFICATION_DIRECTORY', directory)
  vi.stubEnv('TIA_VERIFICATION_PHASE', 'full')
  const options = {
    files: ['test/**/*.test.ts'],
    log: false,
    root,
    runner: 'snapshot',
  }
  const observation = {
    file: 'test/example.test.ts',
    files: [],
    fullName: 'example',
    id: 'example',
    state: 'passed' as const,
  }
  const writeSnapshot = async () => {
    const core = new TiaCore(options)
    await core.prepare()
    await core.commit([observation], ['test/example.test.ts'])
  }
  await writeSnapshot()
  const phaseDirectory = join(directory, 'full')
  const written = readdirSync(phaseDirectory)
  expect(written).toHaveLength(1)
  const path = join(phaseDirectory, written[0]!)
  const original = readFileSync(path)
  const backup = `${path}.backup`
  renameSync(path, backup)
  mkdirSync(path)
  const before = readdirSync(phaseDirectory).sort()
  await expect(writeSnapshot()).rejects.toThrow(/is a directory|os error 21/iu)
  expect(readdirSync(phaseDirectory).sort()).toEqual(before)
  expect(readFileSync(backup)).toEqual(original)
})
