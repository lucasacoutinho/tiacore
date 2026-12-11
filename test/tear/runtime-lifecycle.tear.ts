import { isDeepStrictEqual } from 'node:util'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { assert, choice, host, test } from '@anomaly/tear/mbt'

import type { RunPlan } from '../../src/entries/core.ts'
import {
  core,
  createWorkspace,
  initialDependencies,
  observeSelection,
  sources,
  testFile,
  tests,
  writeConfig,
  writeSource,
  writeTest,
  type Source,
  type TestId,
} from './workspace.ts'

const { TiaVerifier }: typeof import('../../src/entries/verification.ts') =
  await import(
    new URL('../../dist/entries/verification.js', import.meta.url).href
  )
const verifierRunner = fileURLToPath(
  new URL('verification-runner.ts', import.meta.url),
)

type Action =
  | { type: 'editSource'; file: Source }
  | { type: 'editUntracked' }
  | { type: 'editConfig' }
  | { type: 'addOrRemoveTest'; id: TestId }
  | { type: 'rewireTest'; id: TestId; source: Source }
  | { type: 'runSelectiveAndRecord' }
  | { type: 'runFullAndRecord' }
  | { type: 'corruptState'; target: 'manifest' | 'segment' }
  | { type: 'verifyDifferential' }

interface Project {
  versions: Record<Source, number>
  dependencies: Partial<Record<TestId, Source[]>>
  config: number
  untracked: number
}

function initialProject(): Project {
  return {
    versions: { 'src/a.ts': 0, 'src/b.ts': 0, 'src/c.ts': 0 },
    dependencies: structuredClone(initialDependencies),
    config: 0,
    untracked: 0,
  }
}

function outcomes(project: Project) {
  return Object.fromEntries(
    tests.flatMap((id) => {
      const dependencies = project.dependencies[id]
      if (dependencies === undefined) return []
      const broken = dependencies.some(
        (file) => project.versions[file] % 2 === 1,
      )
      return [[id, broken ? 'failed' : 'passed'] as const]
    }),
  )
}

function expectedSelection(
  current: Project,
  recorded: Project | null,
  fresh = false,
) {
  const present = tests.filter((id) => current.dependencies[id] !== undefined)
  if (
    fresh ||
    recorded === null ||
    current.config !== recorded.config ||
    current.untracked !== recorded.untracked
  ) {
    return { mode: 'record', required: present } as const
  }
  const changed = sources.filter(
    (file) => current.versions[file] !== recorded.versions[file],
  )
  const recordedSources = new Set(Object.values(recorded.dependencies).flat())
  if (changed.some((file) => !recordedSources.has(file))) {
    return { mode: 'record', required: present } as const
  }
  const previousOutcomes = outcomes(recorded)
  const required = present.filter(
    (id) =>
      previousOutcomes[id] === 'failed' ||
      !isDeepStrictEqual(current.dependencies[id], recorded.dependencies[id]) ||
      current.dependencies[id]?.some((file) => changed.includes(file)),
  )
  return { mode: 'replay', required } as const
}

function assertSelection(
  plan: Pick<RunPlan, 'mode' | 'reason'>,
  expected: ReturnType<typeof expectedSelection>,
  selected: string[],
) {
  assert(
    plan.mode === expected.mode,
    'runtime-plan-mode',
    `expected ${expected.mode}, got ${plan.mode}: ${plan.reason}`,
  )
  const missed = expected.required.filter((id) => !selected.includes(id))
  assert(
    missed.length === 0,
    'runtime-selection-miss',
    `required ${expected.required.join(',')}; selected ${selected.join(',')}; missed ${missed.join(',')}`,
  )
}

function corrupt(root: string, target: 'manifest' | 'segment'): void {
  const cache = core(root).cacheDir
  const manifest = join(cache, 'state.json')
  if (target === 'manifest') {
    writeFileSync(manifest, '{')
    return
  }
  const state: { segments: { results: { sha256: string }[] } } = JSON.parse(
    readFileSync(manifest, 'utf8'),
  )
  const result = state.segments.results[0]
  assert(result !== undefined, 'missing-results-segment')
  writeFileSync(join(cache, 'objects', `${result.sha256}.json`), '{')
}

async function verify(
  root: string,
  current: Project,
  recorded: Project | null,
) {
  const receipt = await new TiaVerifier({
    arguments: [verifierRunner],
    command: process.execPath,
    cwd: root,
  }).run()
  const selection = receipt.runners[0]?.selection
  assert(
    receipt.runners.length === 1 && selection,
    'verification-missing-selection',
    JSON.stringify(receipt.issues),
  )

  const expected = outcomes(current)
  const failures = Object.entries(expected).filter(
    ([, outcome]) => outcome === 'failed',
  )
  assert(
    failures.every(([id]) => selection.executedTestIds.includes(id)),
    'verification-missed-failure',
    JSON.stringify(failures),
  )
  assert(
    receipt.performance.fullExecutedTests === Object.keys(expected).length,
    'verification-full-inventory',
  )
  const status = failures.length > 0 ? 1 : 0
  assert(
    receipt.phases.selective.status === status &&
      receipt.phases.full.status === status,
    'verification-phase-outcome',
    JSON.stringify(receipt.issues),
  )
  const metric = receipt.phases.selective.metrics[0]
  assert(metric !== undefined, 'verification-missing-selective-metric')
  assertSelection(
    metric,
    expectedSelection(current, recorded),
    selection.executedTestIds,
  )
  assert(
    receipt.verified &&
      receipt.success === (status === 0) &&
      receipt.accuracy.missedTests === 0 &&
      selection.missedTestIds.length === 0,
    'verification-disagreement',
    JSON.stringify({
      issues: receipt.issues,
      changed: selection.changedFiles,
      selected: selection.executedTestIds,
      missed: selection.missedTestIds,
      failing: failures.map(([id]) => id),
    }),
  )
  return { mode: metric.mode, selected: selection.executedTestIds }
}

type Reply =
  | {
      kind: 'recorded'
      mode: RunPlan['mode']
      selected: string[]
      results: Record<string, string>
    }
  | { kind: 'verified'; mode: RunPlan['mode']; selected: string[] }
  | { kind: 'edited' }

const workspace = host<
  string,
  Action & { project: Project; recorded: Project | null },
  Reply
>({
  open() {
    const root = mkdtempSync(join(tmpdir(), 'tia-tear-runtime-'))
    try {
      createWorkspace(root)
      return root
    } catch (error) {
      rmSync(root, { recursive: true, force: true })
      throw error
    }
  },
  async act(root, action) {
    const project = action.project
    switch (action.type) {
      case 'editSource':
        writeSource(root, action.file, project.versions[action.file])
        break
      case 'editUntracked':
        writeSource(root, 'src/untracked.ts', project.untracked)
        break
      case 'editConfig':
        writeConfig(root, project.config)
        break
      case 'rewireTest':
      case 'addOrRemoveTest': {
        const dependencies = project.dependencies[action.id]
        if (dependencies === undefined) rmSync(join(root, testFile(action.id)))
        else writeTest(root, action.id, dependencies)
        break
      }
      case 'corruptState': {
        corrupt(root, action.target)
        const plan = await core(root).prepare()
        assert(
          plan.mode === 'record' && plan.graph === null,
          'runtime-corrupt-state-admitted',
          `${action.target}: ${plan.reason}`,
        )
        break
      }
      case 'verifyDifferential':
        return {
          kind: 'verified',
          ...(await verify(root, project, action.recorded)),
        }
      case 'runSelectiveAndRecord':
      case 'runFullAndRecord': {
        const runtime = core(root, {
          fresh: action.type === 'runFullAndRecord',
        })
        const plan = await runtime.prepare()
        const { observations, whole } = observeSelection(root, plan)
        const selected = observations.map(({ id }) => id)
        assertSelection(
          plan,
          expectedSelection(
            project,
            action.recorded,
            action.type === 'runFullAndRecord',
          ),
          selected,
        )
        const graph = await runtime.commit(observations, whole)
        assert(graph?.complete, 'runtime-commit-did-not-save-complete-graph')
        const results = Object.fromEntries(
          Object.entries(graph.results).map(([id, result]) => [
            id,
            result.state,
          ]),
        )
        assert(
          isDeepStrictEqual(results, outcomes(project)),
          'runtime-recorded-outcomes',
          `got ${JSON.stringify(results)}, expected ${JSON.stringify(outcomes(project))}`,
        )
        return { kind: 'recorded', mode: plan.mode, selected, results }
      }
    }
    return { kind: 'edited' }
  },
  close(root) {
    rmSync(root, { recursive: true, force: true })
  },
})

interface State {
  current: Project
  recorded: Project | null
  verifications: number
}

const hosts = { workspace }

export default test<Action, State, typeof hosts>({
  id: 'runtime_selection_lifecycle',
  hosts,
  maxSteps: 26,
  state: () => ({
    current: initialProject(),
    recorded: null,
    verifications: 0,
  }),
  choices({ state, step }) {
    const edits = sources.map((file) => choice({ type: 'editSource', file }))
    // Every trial starts with a cold record and a genuine selective comparison
    // with at least one failure and at least one unaffected test.
    if (step === 1) return [choice({ type: 'runSelectiveAndRecord' })]
    if (step === 2) return edits
    if (step === 3) return [choice({ type: 'verifyDifferential' })]

    const present = tests.filter(
      (id) => state.current.dependencies[id] !== undefined,
    )
    return [
      ...edits,
      choice({ type: 'editUntracked' }),
      choice({ type: 'editConfig' }),
      ...tests
        .filter((id) => present.length > 1 || !present.includes(id))
        .map((id) => choice({ type: 'addOrRemoveTest', id })),
      ...present.flatMap((id) =>
        sources.map((source) => choice({ type: 'rewireTest', id, source })),
      ),
      choice({ type: 'runSelectiveAndRecord' }, 12),
      choice({ type: 'runFullAndRecord' }, 2),
      ...(state.recorded === null
        ? []
        : [
            choice({ type: 'corruptState', target: 'manifest' }),
            choice({ type: 'corruptState', target: 'segment' }),
          ]),
      ...(state.verifications < 2
        ? [choice({ type: 'verifyDifferential' }, 2)]
        : []),
    ]
  },
  act({ state, hosts: { workspace: target } }, action) {
    const { current } = state
    switch (action.type) {
      case 'editSource':
        current.versions[action.file] += 1
        break
      case 'editUntracked':
        current.untracked += 1
        break
      case 'editConfig':
        current.config += 1
        break
      case 'addOrRemoveTest':
        if (current.dependencies[action.id] === undefined) {
          current.dependencies[action.id] = [...initialDependencies[action.id]]
        } else {
          delete current.dependencies[action.id]
        }
        break
      case 'rewireTest': {
        const dependencies = current.dependencies[action.id] ?? []
        current.dependencies[action.id] = dependencies.includes(action.source)
          ? dependencies.filter((file) => file !== action.source)
          : [...dependencies, action.source].sort()
        break
      }
      case 'corruptState':
        state.recorded = null
        break
      case 'verifyDifferential':
        state.verifications += 1
        break
    }
    target.send({ ...action, project: current, recorded: state.recorded })
  },
  reply({ state, emit }, _sent, value) {
    const reply = value as Reply
    if (reply.kind === 'recorded') {
      state.recorded = structuredClone(state.current)
      emit('recorded', {
        mode: reply.mode,
        selected: reply.selected,
        results: reply.results,
      })
    }
    if (reply.kind === 'verified') emit('verified', reply)
  },
})
