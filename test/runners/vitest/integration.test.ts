import { writeFileSync } from 'node:fs'
import { join } from 'node:path'

import { afterEach, describe, expect, test } from 'vitest'

import {
  cleanupProjects,
  createProject,
  executions,
  readGraph,
  resetExecutions,
  runVitest,
} from '../../support/integration-project.ts'

afterEach(() => {
  cleanupProjects()
})

describe('Vitest integration', () => {
  test('replays a statically skipped module until its imported condition changes', async () => {
    const root = createProject({
      extraFiles: {
        'src/flag.ts': 'export const enabled = false\n',
        'src/condition.ts': "export { enabled } from './flag'\n",
      },
      testB: `import { test, expect } from 'vitest'
import { enabled } from '../src/condition'
test.runIf(enabled).each([1, 2])('conditional %i', () => expect(enabled).toBe(true))
`,
    })
    const first = runVitest(root)
    expect(first.status, first.output).toBe(0)
    expect(first.output).toContain('TIA graph saved')
    const graph = await readGraph(root)
    expect(graph.edges['test/b.test.ts']).toContain('src/flag.ts')
    expect(
      Object.values(graph.results).filter(
        (result) => result.state === 'skipped',
      ),
    ).toHaveLength(2)

    resetExecutions(root)
    const replay = runVitest(root)
    expect(replay.status, replay.output).toBe(0)
    expect(replay.output).toContain('0 executed files, 3 replayed results')
    writeFileSync(join(root, 'src/flag.ts'), 'export const enabled = true\n')
    const changed = runVitest(root)
    expect(changed.status, changed.output).toBe(0)
    expect(executions(root)).toEqual([])
    const updated = await readGraph(root)
    expect(
      Object.values(updated.results).map((result) => result.state),
    ).toEqual(['passed', 'passed', 'passed'])
  })

  test('records and replays large counter sets with coverage off and on', async () => {
    const root = createProject({
      include: "['test/a.test.ts']",
      extraFiles: {
        'src/a.ts': `export function sum(x: number) {
${'x += 1\n'.repeat(1100)}
return x
}`,
      },
      testA: `import { test, expect } from 'vitest'
import { sum } from '../src/a'
test.each(Array.from({ length: 1050 }, (_, i) => i))('sum %i', x => expect(sum(x)).toBe(x + 1100))
`,
    })
    const first = runVitest(root)
    expect(first.status, first.output).toBe(0)
    const plain = await readGraph(root)
    expect(plain.coverageComplete).toBe(false)
    expect(plain.testCoverage).toEqual({})
    expect(plain.collectionCoverage).toEqual({})
    expect(plain.coverageMaps).toEqual({})
    expect(plain.edges['test/a.test.ts']).toContain('src/a.ts')
    const replay = runVitest(root)
    expect(replay.status, replay.output).toBe(0)
    expect(replay.output).toContain('0 executed files, 1050 replayed results')

    const enabled = runVitest(root, ['run', '--coverage'], 60_000)
    expect(enabled.status, enabled.output).toBe(0)
    expect(enabled.output).toContain('recording full-suite baseline')
    expect((await readGraph(root)).coverageComplete).toBe(true)
    const cached = runVitest(root, ['run', '--coverage'], 60_000)
    expect(cached.status, cached.output).toBe(0)
    expect(cached.output).toContain('0 executed files, 1050 replayed results')
    expect(cached.output).toContain('TIA coverage reconstructed: 1 source file')
  })

  test('records runtime edges, selects a dynamic-import consumer, and replays the rest', async () => {
    const root = createProject({ pluginOptions: '{ coverage: true }' })

    const first = runVitest(root)
    expect(first.status, first.output).toBe(0)
    expect(executions(root).sort()).toEqual(['a', 'b'])
    expect(first.output).toContain('TIA recording full-suite baseline')

    const graph = await readGraph(root)
    expect(graph.edges['test/a.test.ts']).toContain('src/a.ts')
    expect(graph.coverageComplete).toBe(true)
    expect(
      Object.values(graph.testCoverage).flatMap((coverage) =>
        Object.keys(coverage),
      ),
    ).toEqual(expect.arrayContaining(['src/a.ts', 'src/b.ts']))

    resetExecutions(root)
    writeFileSync(join(root, 'src/a.ts'), "export const a = () => 'a'\n\n")

    const second = runVitest(root)
    expect(second.status, second.output).toBe(0)
    expect(executions(root)).toEqual(['a'])
    expect(second.output).toContain(
      'TIA replay: 1 affected test case in 1 test file',
    )
    expect(second.output).toContain('1 cached test result')

    resetExecutions(root)
    const third = runVitest(root)
    expect(third.status, third.output).toBe(0)
    expect(executions(root)).toEqual([])
    expect(third.output).toContain('TIA replay: no affected test files')
  })
})
