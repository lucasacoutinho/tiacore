import { mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { basename, join } from 'node:path'

import type {
  RunPlan,
  TiaCoreOptions,
  TiaObservation,
} from '../../src/entries/core.ts'

export const { TiaCore }: typeof import('../../src/entries/core.ts') =
  await import(new URL('../../dist/entries/core.js', import.meta.url).href)
const {
  normalizeProtocolPath,
}: typeof import('../../src/entries/protocol.ts') = await import(
  new URL('../../dist/entries/protocol.js', import.meta.url).href
)

export const sources = ['src/a.ts', 'src/b.ts', 'src/c.ts'] as const
export const tests = ['t1', 't2', 't3'] as const
export const runner = 'tear-fixture'
export type Source = (typeof sources)[number]
export type TestId = (typeof tests)[number]

export const initialDependencies = {
  t1: ['src/a.ts'],
  t2: ['src/b.ts', 'src/c.ts'],
  t3: ['src/c.ts'],
} satisfies Record<TestId, Source[]>

export function testFile(id: string): string {
  return `tests/${id}.test.ts`
}

export function writeSource(root: string, file: string, value: number): void {
  writeFileSync(join(root, file), `export default ${value}\n`)
}

export function writeTest(
  root: string,
  id: TestId,
  dependencies: Source[],
): void {
  writeFileSync(
    join(root, testFile(id)),
    `export default ${JSON.stringify(dependencies)}\n`,
  )
}

export function writeConfig(root: string, revision: number): void {
  writeFileSync(
    join(root, 'package.json'),
    JSON.stringify({ type: 'module', revision }),
  )
}

export function createWorkspace(root: string): void {
  mkdirSync(join(root, 'src'), { recursive: true })
  mkdirSync(join(root, 'tests'))
  writeConfig(root, 0)
  writeFileSync(join(root, '.gitignore'), '.tia/\n')
  for (const file of sources) writeSource(root, file, 0)
  for (const id of tests) writeTest(root, id, initialDependencies[id])
}

function testId(file: string): string {
  return basename(file, '.test.ts')
}

function testFiles(root: string): string[] {
  return readdirSync(join(root, 'tests'))
    .filter((file) => file.endsWith('.test.ts'))
    .map((file) => {
      const path = normalizeProtocolPath(`./tests/${file}`)
      if (path === null) throw new Error(`invalid fixture test path: ${file}`)
      return path
    })
    .sort()
}

export function core(root: string, options: Partial<TiaCoreOptions> = {}) {
  return new TiaCore({
    cacheDir: '.tia',
    files: ['tests/*.test.ts'],
    fresh: false,
    log: false,
    root,
    runner,
    ...options,
  })
}

function readExport(root: string, file: string): unknown {
  return JSON.parse(
    readFileSync(join(root, file), 'utf8').slice('export default '.length),
  )
}

// The fixture runner reads the files selected by TiaCore and resolves their
// dependencies from disk. The shadow model is never passed to the runner.
function observeTest(root: string, file: string): TiaObservation {
  const dependencies = readExport(root, file)
  if (
    !Array.isArray(dependencies) ||
    dependencies.some((path) => typeof path !== 'string')
  ) {
    throw new Error(`invalid fixture dependencies: ${file}`)
  }
  const failed = dependencies.some((path: string) => {
    const value = readExport(root, path)
    if (typeof value !== 'number')
      throw new Error(`invalid fixture source: ${path}`)
    return value % 2 === 1
  })
  const id = testId(file)
  return {
    file,
    files: dependencies,
    fullName: id,
    id,
    state: failed ? 'failed' : 'passed',
  }
}

export function observeSelection(root: string, plan: RunPlan) {
  const files = testFiles(root)
  const whole = plan.mode === 'record' ? files : plan.wholeTestFiles
  const ids = new Set(plan.affectedTestIds)
  const observations = files
    .filter((file) => whole.includes(file) || ids.has(testId(file)))
    .map((file) => observeTest(root, file))
  return { observations, whole }
}
