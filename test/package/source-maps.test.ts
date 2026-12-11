import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs'
import { SourceMap } from 'node:module'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

import { describe, expect, test } from 'vitest'

const root = fileURLToPath(new URL('../../', import.meta.url))
const dist = join(root, 'dist')

function distFiles(suffix: string): string[] {
  return readdirSync(dist, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(suffix))
    .map((entry) => join(entry.parentPath, entry.name))
}

/** The zero-based line and column of the first `needle` in `text`. */
function positionOf(
  text: string,
  needle: string,
): { column: number; line: number } {
  const lines = text.slice(0, text.indexOf(needle)).split('\n')
  return { column: lines.at(-1)?.length ?? 0, line: lines.length - 1 }
}

describe('built source maps', () => {
  test('the CLI bin starts with a hashbang and its map still points at the source', () => {
    const cli = join(dist, 'entries/cli.js')
    const source = join(root, 'src/entries/cli.ts')
    const code = readFileSync(cli, 'utf8')
    expect(code.startsWith('#!/usr/bin/env node\n')).toBe(true)
    expect(statSync(cli).mode & 0o111).toBe(0o111)

    const map = `${cli}.map`
    const mapping = new SourceMap(JSON.parse(readFileSync(map, 'utf8')))
    const generated = positionOf(code, '"--version"')
    const original = mapping.findEntry(generated.line, generated.column)
    if (!('originalSource' in original)) throw new Error('Missing CLI mapping')
    expect(new URL(original.originalSource, pathToFileURL(map)).href).toBe(
      pathToFileURL(source).href,
    )
    const line =
      readFileSync(source, 'utf8').split('\n')[original.originalLine] ?? ''
    expect(line.slice(original.originalColumn)).toMatch(/^'--version'/u)
  })

  // The package ships dist/ but not src/: a declaration map or embedded
  // source would only add size.
  test('maps every script by position only and ships no declaration maps', () => {
    const scripts = distFiles('.js')
    expect(scripts.length).toBeGreaterThan(0)
    for (const script of scripts) {
      const map: { sourcesContent?: unknown } = JSON.parse(
        readFileSync(`${script}.map`, 'utf8'),
      )
      expect(map.sourcesContent, script).toBeUndefined()
    }
    expect(distFiles('.d.ts.map')).toEqual([])
    expect(
      distFiles('.d.ts').filter((declaration) =>
        readFileSync(declaration, 'utf8').includes('sourceMappingURL'),
      ),
    ).toEqual([])
    expect(existsSync(join(dist, 'entries/index.d.ts'))).toBe(true)
  })
})
