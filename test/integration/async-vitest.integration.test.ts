import {
  appendFileSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { afterAll, beforeAll, expect, test } from 'vitest'

import type { TiaRuntimeGraph } from '../../src/core/runtime.ts'
import {
  cleanupProjects,
  cloneProjectWithGraph,
  createProject,
  executions,
  readGraph,
  resetExecutions,
  runVitest,
} from '../support/integration-project.ts'

const labels = ['inside', 'after', 'fork', 'neighbour', 'scoped']
const projectTest = String.raw`
import { AsyncResource } from 'node:async_hooks'
import { appendFileSync } from 'node:fs'
import { afterEach, beforeEach, describe, expect, test } from 'vitest'
import { hit as inside } from '../src/inside.ts'
import { hit as after } from '../src/after.ts'
import { hit as later } from '../src/later.ts'
import { hit as neighbour } from '../src/neighbour.ts'
import { hit as setup } from '../src/setup.ts'
import { hit as cleanup } from '../src/cleanup.ts'

function deferred() {
  return Promise.withResolvers()
}

function log(name) {
  appendFileSync('executions.log', name + '\n')
}

function startTask(released, work) {
  const origin = new AsyncResource('fixture task')
  return released.then(() => {
    try {
      origin.runInAsyncScope(work)
    } finally {
      origin.emitDestroy()
    }
  })
}

test('inside', async () => {
  log('inside')
  await startTask(Promise.resolve(), inside)
})

describe('finishes between tests', () => {
  const release = deferred()
  let detached
  afterEach(async () => {
    release.resolve()
    await detached
  })
  test('after', () => {
    log('after')
    detached = startTask(release.promise, after)
  })
})

const release = deferred()
let detached
test('fork', () => {
  log('fork')
  detached = startTask(release.promise, later)
})
test('neighbour', async () => {
  log('neighbour')
  release.resolve()
  await detached
  expect(neighbour()).toBe('neighbour')
})

describe('scoped resource', () => {
  beforeEach(() => {
    expect(setup()).toBe('setup')
    return () => expect(cleanup()).toBe('cleanup')
  })
  test('scoped', () => log('scoped'))
})
`

let root: string
let graph: TiaRuntimeGraph

beforeAll(async () => {
  root = createProject({
    extraFiles: Object.fromEntries(
      ['inside', 'after', 'later', 'neighbour', 'setup', 'cleanup'].map(
        (name) => [
          `src/${name}.ts`,
          `export function hit() { return ${JSON.stringify(name)} }\n`,
        ],
      ),
    ),
    include: "['test/a.test.ts']",
    testA: projectTest,
  })
  const run = runVitest(root, ['run'])
  if (run.status !== 0) throw new Error(run.output)
  graph = await readGraph(root)
})

afterAll(cleanupProjects)

function edges(name: string): readonly string[] {
  const result = Object.values(graph.results).find(({ fullName }) =>
    fullName.endsWith(name),
  )
  return result === undefined ? [] : (graph.testEdges[result.id]?.files ?? [])
}

test('attributes detached work and scoped setup and cleanup in a real Vitest run', () => {
  expect(executions(root)).toEqual(labels)
  expect(graph.collectionFiles['test/a.test.ts']).toEqual(
    expect.arrayContaining([
      'src/after.ts',
      'src/later.ts',
      'src/setup.ts',
      'src/cleanup.ts',
    ]),
  )
  for (const name of labels) {
    expect(edges(name)).toContain('src/after.ts')
    expect(edges(name)).toContain('src/later.ts')
    if (name === 'inside') expect(edges(name)).toContain('src/inside.ts')
    else expect(edges(name)).not.toContain('src/inside.ts')
    if (name === 'neighbour') expect(edges(name)).toContain('src/neighbour.ts')
    else expect(edges(name)).not.toContain('src/neighbour.ts')
  }
})

test('keeps detached dependencies when their originating test is replayed', () => {
  const checkout = cloneProjectWithGraph(root)
  const verification = mkdtempSync(join(tmpdir(), 'tiacore-async-snapshot-'))
  try {
    const touch = (name: string) => {
      const path = join(checkout, 'src', `${name}.ts`)
      appendFileSync(path, '\n')
    }
    touch('neighbour')
    const first = runVitest(checkout, ['run'])
    expect(first.status, first.output).toBe(0)
    expect(executions(checkout)).toEqual(['neighbour'])
    resetExecutions(checkout)

    touch('later')
    const second = runVitest(checkout, ['run'], 120_000, {
      TIA_VERIFICATION_DIRECTORY: verification,
      TIA_VERIFICATION_PHASE: 'selective',
    })
    expect(second.status, second.output).toBe(0)
    const directory = join(verification, 'selective')
    const snapshots = readdirSync(directory)
    expect(snapshots).toHaveLength(1)
    const { plan } = JSON.parse(
      readFileSync(join(directory, snapshots[0]!), 'utf8'),
    )
    expect(plan.mode).toBe('replay')
    expect(plan.reason).not.toContain('unknown to the graph')
    expect(executions(checkout)).toEqual(labels)
  } finally {
    rmSync(verification, { force: true, recursive: true })
  }
})
