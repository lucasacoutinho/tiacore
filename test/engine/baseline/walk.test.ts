import { join } from 'node:path'
import { afterEach, describe, expect, test } from 'vitest'

import { captureBaseline } from '../../../src/native/engine.ts'
import { cleanupScratch, init, put, scratch, vcs } from '../support/repos.ts'

afterEach(cleanupScratch)

function walk(root: string): string[] | null {
  const baseline = captureBaseline(root, [])
  return baseline === null ? null : Object.keys(baseline.workingTree).sort()
}

describe('filesystem baseline walking', () => {
  test('a directory-only rule ignores directories of that name, never a file, as git does', () => {
    const root = scratch()
    put(root, '.gitignore', 'out/\n/gen/\n')
    put(root, 'out')
    put(root, 'src/out')
    put(root, 'lib/out/x.ts')
    put(root, 'gen')
    put(root, 'src/gen/y.ts')
    put(root, 'src/a.ts')
    const expected = [
      '.gitignore',
      'gen',
      'out',
      'src/a.ts',
      'src/gen/y.ts',
      'src/out',
    ]
    expect(walk(root)).toEqual(expected)
    init(root)
    const listed = vcs(
      root,
      '-c',
      'core.excludesFile=/dev/null',
      'ls-files',
      '-z',
      '--others',
      '--exclude-standard',
    )
    expect(listed.split('\0').filter(Boolean)).toEqual(expected)
  })

  test('a missing root fails the walk', () => {
    const root = scratch()
    expect(walk(join(root, 'missing'))).toBeNull()
  })

  test('collects every file from a wide and deep project', () => {
    const root = scratch()
    const expected: string[] = []
    const fill = (prefix: string, depth: number) => {
      const file = `${prefix}f.ts`
      put(root, file)
      expected.push(file)
      if (depth === 3) return
      for (let index = 0; index < 8; index += 1)
        fill(`${prefix}d${index}/`, depth + 1)
    }
    fill('', 0)
    expect(walk(root)).toEqual(expected.sort())
  })
})
