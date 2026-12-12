import { readFileSync, readdirSync } from 'node:fs'
import { join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'

import { describe, expect, test } from 'vitest'

const root = fileURLToPath(new URL('../../', import.meta.url))
const specifierPattern =
  /(?:from\s+|import\s+|import\s*\()\s*['"]([^'"]+)['"]/gu

function sourceFiles(directory: string): string[] {
  let entries
  try {
    entries = readdirSync(join(root, directory), {
      recursive: true,
      withFileTypes: true,
    })
  } catch {
    return []
  }
  return entries
    .filter((entry) => entry.isFile() && entry.name.endsWith('.ts'))
    .map((entry) => join(entry.parentPath, entry.name))
}

function forbiddenImports(
  directory: string,
  forbidden: (specifier: string) => boolean,
): string[] {
  return sourceFiles(directory).flatMap((file) =>
    [...readFileSync(file, 'utf8').matchAll(specifierPattern)]
      .map((match) => match[1] ?? '')
      .filter(forbidden)
      .map((specifier) => `${relative(root, file)} -> ${specifier}`),
  )
}

const isEffect = (specifier: string) =>
  specifier === 'effect' ||
  specifier.startsWith('effect/') ||
  specifier.startsWith('@effect/')
const isNode = (specifier: string) => specifier.startsWith('node:')

const isNative = (specifier: string) => /(?:^|\/)native\//u.test(specifier)

describe('module purity', () => {
  test('production TypeScript has no Effect imports', () => {
    expect(forbiddenImports('src', isEffect)).toEqual([])
  })

  test.each(['src/core', 'src/probe', 'src/evidence'])(
    '%s has no native binding imports',
    (directory) => {
      expect(forbiddenImports(directory, isNative)).toEqual([])
    },
  )

  test.each(['src/core', 'src/probe'])(
    '%s has no Node built-in imports',
    (directory) => {
      expect(forbiddenImports(directory, isNode)).toEqual([])
    },
  )
})
