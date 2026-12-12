import { readFile, writeFile } from 'node:fs/promises'
import { join, relative, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

import { isRecord } from '../shared/record.ts'
import { type CachedTestResult } from '../../core/runtime.ts'
import { moduleFailureId } from '../shared/module-failure.ts'
import type { TiaObservation } from '../../core/core-options.ts'
import { slash } from '../../native/paths.ts'
import {
  mapConcurrent,
  runProcess,
  temporaryDirectory,
} from '../shared/process.ts'
import {
  childEnvironment,
  groupBy,
  moduleFailureObservation,
  observationOf,
  withSingleModuleFailures,
} from '../shared/observations.ts'
import type { FileObservations } from '../shared/run.ts'
import {
  nodeDiscoveryHooksSupported,
  parseNodeDiscoveryRecords,
  type NodeCase,
  type NodeExecution,
} from './discovery.ts'

/** An execution child that outlives this is killed and counted as a crash. */
const EXECUTION_TIMEOUT_MS = 30_000

export interface NodeHelpers {
  readonly execution: string
  readonly register: string
}

export interface NodeContext {
  readonly concurrency: number
  readonly helpers: NodeHelpers
  readonly log: boolean
  readonly root: string
  /** Execution child time limit; defaults to 30 seconds. */
  readonly timeoutMs?: number
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/gu, '\\$&')
}

function stringArray(value: unknown): value is string[] {
  return Array.isArray(value) && value.every((item) => typeof item === 'string')
}

function isNodeCase(value: unknown): value is NodeCase {
  return (
    isRecord(value) &&
    typeof value['file'] === 'string' &&
    typeof value['fullName'] === 'string' &&
    typeof value['id'] === 'string' &&
    typeof value['name'] === 'string' &&
    typeof value['line'] === 'number' &&
    typeof value['column'] === 'number' &&
    (value['state'] === 'failed' ||
      value['state'] === 'passed' ||
      value['state'] === 'skipped')
  )
}

/** The child's result file, or null when it is not a complete result. */
export function parseNodeExecution(source: string): NodeExecution | null {
  const value: unknown = JSON.parse(source)
  if (!isRecord(value)) return null
  const { cases, coverageFiles, moduleFailures, success } = value
  if (
    !Array.isArray(cases) ||
    !cases.every(isNodeCase) ||
    !stringArray(coverageFiles) ||
    !stringArray(moduleFailures) ||
    typeof success !== 'boolean'
  ) {
    return null
  }
  return { cases, coverageFiles, moduleFailures, success }
}

function failedExecution(
  context: NodeContext,
  files: readonly string[],
): NodeExecution {
  return {
    cases: [],
    coverageFiles: [],
    moduleFailures: files.map((file) => slash(relative(context.root, file))),
    success: false,
  }
}

/**
 * Runs node:test over `files` in one child with V8 and native coverage. Any
 * failure to produce a valid result (spawn error, crash, the timeout) is a
 * synthetic execution that fails every requested file.
 */
export async function executeNode(
  context: NodeContext,
  files: readonly string[],
  pattern: RegExp | undefined,
): Promise<NodeExecution> {
  try {
    return await temporaryDirectory(
      'tiacore-node-execution-',
      async (temporary) => {
        const coverageDirectory = join(temporary, 'v8-coverage')
        const request = join(temporary, 'request.json')
        const output = join(temporary, 'result.json')
        await writeFile(
          request,
          JSON.stringify({
            coverage: true,
            coverageDirectory,
            files,
            ...(pattern === undefined
              ? {}
              : { pattern: { flags: pattern.flags, source: pattern.source } }),
            root: context.root,
          }),
        )
        await runProcess({
          args: [context.helpers.execution, request, output],
          command: process.execPath,
          cwd: context.root,
          env: childEnvironment({
            NODE_V8_COVERAGE: coverageDirectory,
            ...(context.log ? { TIACORE_NODE_DEBUG: '1' } : {}),
          }),
          stdio: context.log ? 'forward' : 'discard',
          timeoutMs: context.timeoutMs ?? EXECUTION_TIMEOUT_MS,
        })
        const execution = parseNodeExecution(await readFile(output, 'utf8'))
        return execution ?? failedExecution(context, files)
      },
    )
  } catch {
    return failedExecution(context, files)
  }
}

/** The relative file when its discovery child failed, null when it is clean. */
async function discoverFile(
  context: NodeContext,
  file: string,
  output: string,
) {
  // Loading a test file can hang (a top-level await, a handle that only an
  // `after` hook closes); past the execution limit it is a module failure.
  try {
    const outcome = await runProcess({
      args: ['--import', pathToFileURL(context.helpers.register).href, file],
      command: process.execPath,
      cwd: context.root,
      env: childEnvironment({ TIACORE_NODE_DISCOVERY_FILE: output }),
      stdio: context.log ? 'forward' : 'discard',
      timeoutMs: context.timeoutMs ?? EXECUTION_TIMEOUT_MS,
    })
    if (outcome.code === 0) return null
  } catch (error) {
    if (context.log) console.error(error)
  }
  return slash(relative(context.root, file))
}

/**
 * Precise discovery: one child per file loads it with `node:test` replaced by
 * a recording shim. Null when it found nothing at all (no cases, no failures),
 * which sends the caller to running each file whole.
 */
async function discoverWithHooks(
  context: NodeContext,
  files: readonly string[],
): Promise<NodeExecution | null> {
  try {
    return await temporaryDirectory(
      'tiacore-node-discovery-',
      async (temporary) => {
        const discovered = await mapConcurrent(
          files,
          context.concurrency,
          async (file, index) => {
            const output = join(temporary, `${index}.jsonl`)
            await writeFile(output, '')
            const failure = await discoverFile(context, file, output)
            return { failure, records: await readFile(output, 'utf8') }
          },
        )
        const moduleFailures = discovered.flatMap(({ failure }) =>
          failure === null ? [] : [failure],
        )
        const cases = discovered.flatMap(({ records }) =>
          parseNodeDiscoveryRecords(context.root, records),
        )
        if (cases.length === 0 && moduleFailures.length === 0) return null
        return {
          cases,
          coverageFiles: [],
          moduleFailures,
          success: moduleFailures.length === 0,
        }
      },
    )
  } catch {
    return failedExecution(context, files)
  }
}

/**
 * Runs each file whole in its own child and charges every case with what its
 * file's run touched. One child per file keeps a case's evidence independent
 * of which other files ran, so selective and full runs record the same.
 */
async function observeFilesWhole(
  context: NodeContext,
  files: readonly string[],
): Promise<FileObservations> {
  const runs = await mapConcurrent(files, context.concurrency, (file) =>
    executeNode(context, [file], undefined),
  )
  return {
    complete: runs.every((run) => run.moduleFailures.length === 0),
    observations: runs.flatMap((run) =>
      run.cases.map((testCase) =>
        observationOf(testCase, [testCase.file, ...run.coverageFiles]),
      ),
    ),
  }
}

function matchesCandidate(candidate: NodeCase, item: NodeCase): boolean {
  return (
    item.id === candidate.id ||
    item.fullName === candidate.fullName ||
    item.fullName === candidate.name ||
    candidate.fullName.endsWith(` ${item.fullName}`)
  )
}

/**
 * A case that passed in a child whose test process then failed (it crashed or
 * was killed after reporting) has evidence that process never finished
 * writing. It counts as failed, so it runs again next time.
 */
function vouched(execution: NodeExecution, testCase: NodeCase): NodeCase {
  return execution.moduleFailures.length > 0 && testCase.state === 'passed'
    ? { ...testCase, state: 'failed' }
    : testCase
}

async function observeCandidate(context: NodeContext, candidate: NodeCase) {
  if (candidate.state === 'skipped') {
    return observationOf(candidate, [candidate.file])
  }
  const execution = await executeNode(
    context,
    [resolve(context.root, candidate.file)],
    new RegExp(`^${escapeRegExp(candidate.fullName)}$`, 'u'),
  )
  const executed = execution.cases.find((item) =>
    matchesCandidate(candidate, item),
  )
  if (executed === undefined && context.log) {
    console.error(
      `TIA node could not match ${JSON.stringify(candidate)} against ${JSON.stringify(execution)}.`,
    )
  }
  const result: NodeCase =
    executed === undefined
      ? { ...candidate, state: 'failed' }
      : vouched(execution, {
          ...executed,
          column: candidate.column,
          file: candidate.file,
          fullName: candidate.fullName,
          id: candidate.id,
          line: candidate.line,
        })
  return observationOf(result, [candidate.file, ...execution.coverageFiles])
}

/**
 * Observes test files. With discovery hooks each discovered case runs alone in
 * its own child (cases of one file in order, files in parallel); without them
 * each file runs whole in its own child and its cases depend on everything
 * that file's run touched. That path cannot vouch for the run when any file
 * failed to load, crashed or timed out: it reports `complete: false`.
 */
export async function observeNodeFiles(
  context: NodeContext,
  files: readonly string[],
) {
  if (files.length === 0) {
    return { complete: true, observations: [] } satisfies FileObservations
  }
  const discovery = nodeDiscoveryHooksSupported()
    ? await discoverWithHooks(context, files)
    : null
  if (discovery === null) return await observeFilesWhole(context, files)

  const groups = groupBy(discovery.cases, (candidate) => candidate.file)
  const perFile = await mapConcurrent(
    [...groups.values()],
    context.concurrency,
    async (candidates) => {
      const observations: TiaObservation[] = []
      for (const candidate of candidates) {
        observations.push(await observeCandidate(context, candidate))
      }
      return observations
    },
  )
  const observations = perFile.flat()
  const observedFiles = new Set(observations.map((item) => item.file))
  for (const file of discovery.moduleFailures) {
    if (!observedFiles.has(file)) {
      observations.push(moduleFailureObservation(file))
    }
  }
  return { complete: true, observations } satisfies FileObservations
}

/**
 * Re-runs one cached case. Null when its file ran cleanly without it: the file
 * no longer has that case.
 */
async function observeCachedCase(
  context: NodeContext,
  cached: CachedTestResult,
) {
  const moduleFailure = cached.id === moduleFailureId(cached.file)
  const execution = await executeNode(
    context,
    [resolve(context.root, cached.file)],
    moduleFailure
      ? undefined
      : new RegExp(`^${escapeRegExp(cached.fullName)}$`, 'u'),
  )
  if (moduleFailure && execution.cases.length > 0) {
    return execution.cases.map((testCase) =>
      observationOf(vouched(execution, testCase), [
        cached.file,
        ...execution.coverageFiles,
      ]),
    )
  }
  const executed = execution.cases.find(
    (item) =>
      item.id === cached.id ||
      item.fullName === cached.fullName ||
      cached.fullName.endsWith(` ${item.fullName}`),
  )
  if (executed !== undefined) {
    return [
      observationOf(
        vouched(execution, {
          ...executed,
          fullName: cached.fullName,
          id: cached.id,
        }),
        [cached.file, ...execution.coverageFiles],
      ),
    ]
  }
  if (
    !moduleFailure &&
    execution.success &&
    execution.moduleFailures.length === 0
  ) {
    return null
  }
  return execution.moduleFailures.map(moduleFailureObservation)
}

/**
 * Observes a test file as a whole-file fallback does, and declares it fully
 * executed: every case it has now is observed, so its cached cases that it no
 * longer has are dropped.
 */
async function observeWholeFile(
  context: NodeContext,
  file: string,
): Promise<FileObservations> {
  return {
    ...(await observeNodeFiles(context, [resolve(context.root, file)])),
    fullyExecuted: [file],
  }
}

/**
 * Re-runs affected cached cases, grouped by file: files in parallel, cases in
 * order. A file that ran cleanly without one of its cached cases no longer has
 * it (a data-driven test lost a row), so that file runs whole instead. Without
 * discovery hooks a fresh run cannot run cases alone, so this runs each
 * affected file whole too: both paths then record the same evidence.
 */
export async function observeNodeCachedCases(
  context: NodeContext,
  cached: readonly CachedTestResult[],
) {
  if (!nodeDiscoveryHooksSupported()) {
    const files = [...new Set(cached.map((result) => result.file))]
    const { complete, observations } = await observeFilesWhole(
      context,
      files.map((file) => resolve(context.root, file)),
    )
    const observed = new Set(observations.map((item) => item.file))
    return {
      complete,
      fullyExecuted: files,
      observations: [
        ...observations,
        ...files
          .filter((file) => !observed.has(file))
          .map(moduleFailureObservation),
      ],
    } satisfies FileObservations
  }
  const groups = groupBy(cached, (result) => result.file)
  const perFile = await mapConcurrent(
    [...groups],
    context.concurrency,
    async ([file, results]) => {
      const observations: TiaObservation[] = []
      for (const result of results) {
        const observed = await observeCachedCase(context, result)
        if (observed === null) return await observeWholeFile(context, file)
        observations.push(...observed)
      }
      return { complete: true, observations } satisfies FileObservations
    },
  )
  return {
    complete: perFile.every((batch) => batch.complete),
    fullyExecuted: perFile.flatMap((batch) => batch.fullyExecuted ?? []),
    observations: withSingleModuleFailures(
      perFile.flatMap((batch) => batch.observations),
    ),
  } satisfies FileObservations
}
