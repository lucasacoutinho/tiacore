import { readFile } from 'node:fs/promises'
import { join, relative, resolve } from 'node:path'

import type { CachedTestResult } from '../../core/runtime.ts'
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
import { parseBunJunit, parseBunLcov, type BunCase } from './report.ts'

/** A bun child that outlives this is killed and its file counts as failed. */
const EXECUTION_TIMEOUT_MS = 30_000

export interface BunContext {
  readonly binary: string
  readonly concurrency: number
  readonly root: string
  /** Child time limit; defaults to 30 seconds. */
  readonly timeoutMs?: number
}

interface BunExecution {
  cases: BunCase[]
  coverageFiles: string[]
  output: string
  success: boolean
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/gu, '\\$&')
}

/**
 * Runs `bun test` over `files` filtered by `pattern`. Anything that leaves no
 * usable report (spawn error, missing or malformed results.xml, missing
 * lcov.info when coverage is requested) is a failed execution with no cases.
 */
async function executeBun(
  context: BunContext,
  files: readonly string[],
  pattern: string,
  coverage: boolean,
): Promise<BunExecution> {
  try {
    return await temporaryDirectory('tiacore-bun-run-', async (temporary) => {
      const junitPath = join(temporary, 'results.xml')
      const outcome = await runProcess({
        args: [
          'test',
          `--test-name-pattern=${pattern}`,
          '--reporter=junit',
          `--reporter-outfile=${junitPath}`,
          ...(coverage
            ? [
                '--coverage',
                '--coverage-reporter=lcov',
                `--coverage-dir=${temporary}`,
              ]
            : []),
          ...files,
        ],
        command: context.binary,
        cwd: context.root,
        env: childEnvironment({ NO_COLOR: '1' }),
        stdio: 'capture',
        timeoutMs: context.timeoutMs ?? EXECUTION_TIMEOUT_MS,
      })
      const cases = parseBunJunit(
        context.root,
        await readFile(junitPath, 'utf8'),
      )
      const coverageFiles = coverage
        ? parseBunLcov(
            context.root,
            await readFile(join(temporary, 'lcov.info'), 'utf8').catch(
              (error: unknown) => {
                if (
                  error instanceof Error &&
                  'code' in error &&
                  error.code === 'ENOENT'
                )
                  return ''
                throw error
              },
            ),
          )
        : []
      return {
        cases,
        coverageFiles,
        output: outcome.output,
        success: outcome.code === 0,
      }
    })
  } catch {
    return {
      cases: [],
      coverageFiles: [],
      output: 'bun produced no usable report',
      success: false,
    }
  }
}

/**
 * What a run that selected one case shows about it. Only the case's own entry
 * counts: Bun lists every case the pattern left out as skipped, and a run that
 * selects nothing still exits 0 when the file has a describe.skip or
 * describe.todo group. Because skipped/todo cases look identical in JUnit XML
 * to unmatched cases, they stay fail-closed as module failures. A passed entry
 * counts only from a clean run. Anything else (the file did not load, the run
 * failed outside the case, the case never ran) is a module failure, so the
 * file runs whole next time.
 */
function selectedCaseObservation(
  execution: BunExecution,
  selected: { readonly file: string; readonly id: string },
): TiaObservation {
  const result = execution.cases.find((item) => item.id === selected.id)
  if (
    result === undefined ||
    result.state === 'skipped' ||
    (!execution.success && result.state !== 'failed')
  ) {
    return moduleFailureObservation(selected.file)
  }
  return observationOf(result, [selected.file, ...execution.coverageFiles])
}

async function observeCandidate(context: BunContext, candidate: BunCase) {
  const execution = await executeBun(
    context,
    [resolve(context.root, candidate.file)],
    `^${escapeRegExp(candidate.fullName)}$`,
    true,
  )
  return selectedCaseObservation(execution, candidate)
}

/**
 * Observes test files: one discovery process per file (a pattern that matches
 * nothing makes Bun list the file's tests without running them), then one
 * process per discovered case. Files run in parallel, the cases of one file in
 * order.
 */
export async function observeBunFiles(
  context: BunContext,
  files: readonly string[],
) {
  if (files.length === 0) {
    return { complete: true, observations: [] } satisfies FileObservations
  }
  const discoveries = await mapConcurrent(
    files,
    context.concurrency,
    async (file) => ({
      execution: await executeBun(context, [file], 'a^', false),
      file: slash(relative(context.root, file)),
    }),
  )
  const discovered: BunCase[] = []
  const observations: TiaObservation[] = []
  for (const { execution, file } of discoveries) {
    if (
      !execution.success &&
      !(
        execution.cases.length > 0 &&
        execution.output.includes('matched 0 tests')
      )
    ) {
      observations.push(moduleFailureObservation(file))
    } else {
      discovered.push(...execution.cases)
    }
  }

  const groups = groupBy(discovered, (candidate) => candidate.file)
  const perFile = await mapConcurrent(
    [...groups.values()],
    context.concurrency,
    async (candidates) => {
      const fileObservations: TiaObservation[] = []
      for (const candidate of candidates) {
        fileObservations.push(await observeCandidate(context, candidate))
      }
      return fileObservations
    },
  )
  observations.push(...perFile.flat())
  return {
    complete: true,
    observations: withSingleModuleFailures(observations),
  } satisfies FileObservations
}

async function observeCachedCase(
  context: BunContext,
  cached: CachedTestResult,
) {
  const execution = await executeBun(
    context,
    [resolve(context.root, cached.file)],
    `^${escapeRegExp(cached.fullName)}$`,
    true,
  )
  return selectedCaseObservation(execution, cached)
}

/** Re-runs affected cached cases, grouped by file: files in parallel, cases in order. */
export async function observeBunCachedCases(
  context: BunContext,
  cached: readonly CachedTestResult[],
) {
  const groups = groupBy(cached, (result) => result.file)
  const perFile = await mapConcurrent(
    [...groups.values()],
    context.concurrency,
    async (results) => {
      const observations: TiaObservation[] = []
      for (const result of results) {
        observations.push(await observeCachedCase(context, result))
      }
      return observations
    },
  )
  return {
    complete: true,
    observations: withSingleModuleFailures(perFile.flat()),
  } satisfies FileObservations
}
