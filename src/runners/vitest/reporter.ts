import { rmSync } from 'node:fs'
import { resolve } from 'node:path'

import type {
  Reporter,
  TestCase,
  TestModule,
  TestRunEndReason,
  Vitest,
} from 'vitest/node'

import type {
  CachedTestResult,
  TiaCoverageRecord,
  TiaTestEdge,
} from '../../core/runtime.ts'
import { formatRunPlanDetails } from '../../native/engine.ts'
import { resolveFrameworkEdges } from '../../native/framework.ts'
import { projectRelative, trackedFile } from '../../native/paths.ts'
import { notifyRunComplete, notifyRunStart } from '../../native/replay.ts'
import type { ProbeCounterMap } from '../../probe/types.ts'
import { renderCoverageReports } from '../shared/coverage-report.ts'
import { cachedTestCase } from './cached-test.ts'
import {
  assetLookup,
  directlyImportedAssetFiles,
  importedAssetFiles,
  skippedModuleFiles,
  type ModuleGraphLike,
} from './module-graph.ts'
import {
  TIA_META_KEY,
  TIA_REPLAY_META_KEY,
  TIA_TEST_META_KEY,
  type TiaModuleMeta,
  type TiaTestMeta,
} from './protocol.ts'
import type { TiaRuntime } from './state.ts'
import { errorMessage } from '../../native/errors.ts'
import {
  isModuleFailureId,
  moduleFailureResult,
} from '../shared/module-failure.ts'

function plural(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? '' : 's'}`
}

interface ModuleEvidence {
  readonly concurrent: boolean
  readonly graph: ModuleGraphLike | undefined
  readonly shared: ReadonlySet<string>
}

/**
 * Collects what each worker observed and, at the end of a complete run,
 * commits the updated graph, reconstructs coverage and notifies replay
 * adapters. Any doubt about the run's evidence (interruption, unhandled
 * errors, missing metadata, files changed during the run, a conflicting
 * writer) leaves the stored graph untouched.
 */
export class TiaReporter implements Reporter {
  private readonly collectionCoverage = new Map<string, TiaCoverageRecord>()
  private readonly edges = new Map<string, string[]>()
  private readonly executedFiles = new Set<string>()
  /** Test files with at least one result replayed from the cache this run. */
  private readonly replayedFiles = new Set<string>()
  /** Per test file, what its module load and hooks touched outside test bodies. */
  private readonly collectionFiles = new Map<string, string[]>()
  private readonly results = new Map<string, CachedTestResult>()
  private readonly testEdges = new Map<string, TiaTestEdge>()
  private readonly testCoverage = new Map<string, TiaCoverageRecord>()
  /** What each finished module adds to its tests' edges, applied at run end. */
  private readonly modules = new Map<string, ModuleEvidence>()
  private incomplete = false
  private uninstrumentedCoverage = false
  private vitest: Vitest | null = null

  constructor(private readonly runtime: TiaRuntime) {}

  onInit(vitest: Vitest): void {
    this.vitest = vitest
  }

  async onTestRunStart(): Promise<void> {
    const run = this.runtime.run
    if (run === null) return
    const plan = run.plan
    if (this.runtime.coverage.enabled && this.runtime.coverage.clean) {
      rmSync(this.runtime.coverage.reportsDirectory, {
        force: true,
        recursive: true,
      })
    }
    if (this.runtime.options.log) {
      this.log(
        plan.mode === 'record'
          ? `TIA recording full-suite baseline (${plan.reason}).`
          : `TIA replay: ${plan.reason}; ${plural(plan.replayedTests, 'cached test result')}.`,
      )
      for (const line of formatRunPlanDetails(plan)) this.log(line)
    }
    await notifyRunStart(
      this.runtime.options.replayAdapters,
      plan,
      run.replayedResults(),
      (message) => this.warn(message),
      (result) => this.notifyReplayReporters(result),
    )
  }

  onTestModuleEnd(module: TestModule): void {
    const testFile = projectRelative(this.runtime.root, module.moduleId)
    if (testFile === null || testFile === '') return
    const meta = module.meta()
    const value: TiaModuleMeta | undefined = meta[TIA_META_KEY]
    delete meta[TIA_META_KEY]
    if (value === undefined && module.state() !== 'skipped') {
      this.incomplete = true
      return
    }

    const dependencies = new Set<string>([testFile])
    const graph = module.viteEnvironment?.moduleGraph
    // Vitest skips beforeAll for a statically skipped file. Its imports can
    // still change whether the tests run the next time it is collected.
    if (value === undefined && graph !== undefined) {
      for (const file of skippedModuleFiles(
        graph,
        module.moduleId,
        this.runtime.root,
        this.runtime.repositoryRoot,
      )) {
        dependencies.add(file)
      }
    }
    const shared = new Set(dependencies)
    if (value !== undefined) {
      this.retainCoverage(
        this.collectionCoverage,
        testFile,
        value.collectionCoverage,
      )
    }
    for (const file of value?.files ?? []) {
      const dependency = trackedFile(
        this.runtime.root,
        file,
        this.runtime.repositoryRoot,
      )
      if (dependency !== null) dependencies.add(dependency)
    }
    for (const file of value?.collectionFiles ?? []) {
      const dependency = trackedFile(
        this.runtime.root,
        file,
        this.runtime.repositoryRoot,
      )
      if (dependency !== null) shared.add(dependency)
    }
    const frameworkEdges = resolveFrameworkEdges(
      this.runtime.options.frameworks,
      {
        files: [...dependencies],
        root: this.runtime.root,
        testFile,
      },
    )
    if (!frameworkEdges.complete) this.incomplete = true
    for (const file of frameworkEdges.files) {
      dependencies.add(file)
      shared.add(file)
    }

    if (graph !== undefined && value !== undefined) {
      const sharedAssets = new Set(
        directlyImportedAssetFiles(
          graph,
          module.moduleId,
          this.runtime.root,
          this.runtime.repositoryRoot,
        ),
      )
      for (const collectionFile of value.collectionFiles) {
        for (const asset of importedAssetFiles(
          graph,
          collectionFile,
          this.runtime.root,
          this.runtime.repositoryRoot,
        )) {
          sharedAssets.add(asset)
        }
      }
      for (const asset of sharedAssets) {
        dependencies.add(asset)
        shared.add(asset)
      }
    }

    const concurrent = value?.concurrent ?? false
    if (!concurrent) {
      this.collectionFiles.set(
        testFile,
        [...shared].filter((file) => file !== testFile).sort(),
      )
    }
    this.modules.set(testFile, {
      concurrent,
      graph,
      shared,
    })
    this.executedFiles.add(testFile)
    this.edges.set(testFile, [...dependencies].sort())
  }

  onTestCaseResult(testCase: TestCase): void {
    const result = testCase.result()
    if (result.state === 'pending') return
    const taskMeta = testCase.meta()
    const meta: TiaTestMeta | undefined = taskMeta[TIA_TEST_META_KEY]
    delete taskMeta[TIA_TEST_META_KEY]
    const file = projectRelative(this.runtime.root, testCase.module.moduleId)
    if (file === null || file === '') return
    if (taskMeta[TIA_REPLAY_META_KEY] === true) {
      this.replayedFiles.add(file)
      return
    }

    const diagnostic = testCase.diagnostic()
    this.results.set(testCase.id, {
      ...(diagnostic === undefined ? {} : { duration: diagnostic.duration }),
      file,
      fullName: testCase.fullName,
      id: testCase.id,
      state: result.state,
    })
    if (meta === undefined) {
      if (result.state !== 'skipped') this.incomplete = true
      return
    }
    const dependencies = new Set<string>([file])
    for (const dependencyFile of meta.files) {
      const dependency = trackedFile(
        this.runtime.root,
        dependencyFile,
        this.runtime.repositoryRoot,
      )
      if (dependency !== null) dependencies.add(dependency)
    }
    const frameworkEdges = resolveFrameworkEdges(
      this.runtime.options.frameworks,
      {
        files: [...dependencies],
        root: this.runtime.root,
        testFile: file,
      },
    )
    if (!frameworkEdges.complete) this.incomplete = true
    for (const dependency of frameworkEdges.files) dependencies.add(dependency)
    this.testEdges.set(testCase.id, { file, files: [...dependencies].sort() })
    this.retainCoverage(this.testCoverage, testCase.id, meta.coverage)
  }

  /**
   * Gives each test the evidence its module shares: assets its own
   * dependencies import, and the module's collection files. Tests of a module
   * recorded in concurrent mode lose their per-test edges and fall back to the
   * whole file. Done at run end, because Vitest may report a test case after
   * its module.
   */
  private mergeModuleEvidence(): void {
    const assetsFor = assetLookup(
      this.runtime.root,
      this.runtime.repositoryRoot,
    )
    const edgesByFile = new Map<string, Set<string>>()
    for (const [id, edge] of this.testEdges) {
      const evidence = this.modules.get(edge.file)
      if (evidence === undefined) continue
      if (evidence.concurrent) {
        this.testEdges.delete(id)
        this.testCoverage.delete(id)
        continue
      }
      const files = new Set([...edge.files, ...evidence.shared])
      if (evidence.graph !== undefined) {
        let moduleEdges = edgesByFile.get(edge.file)
        if (moduleEdges === undefined) {
          moduleEdges = new Set(this.edges.get(edge.file))
          edgesByFile.set(edge.file, moduleEdges)
        }
        for (const dependency of edge.files) {
          if (dependency === edge.file) continue
          const path = resolve(this.runtime.root, dependency)
          for (const asset of assetsFor(evidence.graph, path)) {
            files.add(asset)
            moduleEdges.add(asset)
          }
        }
      }
      this.testEdges.set(id, { file: edge.file, files: [...files].sort() })
    }
    for (const [file, edges] of edgesByFile) {
      this.edges.set(file, [...edges].sort())
    }
    this.modules.clear()
  }

  private retainCoverage(
    target: Map<string, TiaCoverageRecord>,
    key: string,
    counters: ProbeCounterMap,
  ): void {
    const unknown = this.runtime.coverageTemplates.unknownFiles(
      this.runtime.root,
      counters,
      this.runtime.repositoryRoot,
    )
    if (unknown.length > 0 && !this.uninstrumentedCoverage) {
      this.uninstrumentedCoverage = true
      this.incomplete = true
      this.warn(
        `TIA cannot reconstruct coverage for ${unknown[0]} because tiacore did not instrument it in this run, for example when Vitest's experimental.fsModuleCache served a cached transform.`,
      )
    }
    if (!this.runtime.coverage.enabled) return
    target.set(
      key,
      this.runtime.coverageTemplates.record(
        this.runtime.root,
        counters,
        this.runtime.repositoryRoot,
      ),
    )
  }

  async onTestRunEnd(
    modules: ReadonlyArray<TestModule>,
    unhandledErrors: ReadonlyArray<unknown>,
    reason: TestRunEndReason,
  ): Promise<void> {
    const telemetry = this.runtime.telemetry
    try {
      await this.finishRun(modules, unhandledErrors, reason)
      telemetry?.finish(
        reason === 'interrupted'
          ? 'interrupted'
          : unhandledErrors.length > 0 || modules.some((module) => !module.ok())
            ? 'failure'
            : 'success',
      )
    } catch (error) {
      telemetry?.finish('defect')
      throw error
    }
  }

  private async finishRun(
    modules: ReadonlyArray<TestModule>,
    unhandledErrors: ReadonlyArray<unknown>,
    reason: TestRunEndReason,
  ): Promise<void> {
    const plan = this.runtime.run?.plan
    if (plan === undefined) return
    if (reason === 'interrupted') {
      this.warn('TIA graph was not updated because the run was interrupted.')
      return
    }
    if (unhandledErrors.length > 0) {
      this.warn(
        'TIA graph was not updated because Vitest reported an unhandled error.',
      )
      return
    }
    if (this.incomplete) {
      this.warn(
        'TIA graph was not updated because dependency metadata was incomplete.',
      )
      return
    }
    this.mergeModuleEvidence()
    this.recordModuleFailures(modules)
    const recordComplete =
      plan.mode !== 'record' ||
      this.runtime.partition !== null ||
      (await this.recordIncludesEveryConfiguredTestFile(modules))
    const failedRun = modules.some((module) => !module.ok())
    const span = this.runtime.telemetry?.span('tia.vitest.commit')
    let shouldReportCoverage: boolean | undefined
    try {
      shouldReportCoverage = this.commit(recordComplete, failedRun)
      span?.('success')
    } catch (error) {
      span?.('failure', error)
      throw error
    }
    if (shouldReportCoverage === undefined) return

    await notifyRunComplete(
      this.runtime.options.replayAdapters,
      plan,
      {
        coverageReportDirectory: shouldReportCoverage
          ? this.runtime.coverage.reportsDirectory
          : null,
        executedTestFiles: this.executedFiles,
      },
      (message) => this.warn(message),
    )
  }

  /** Commits the run's graph; undefined when it was not committed, else whether coverage was reported. */
  private commit(recordComplete: boolean, failedRun: boolean) {
    const runtime = this.runtime
    const run = runtime.run
    if (run === null) return undefined
    const plan = run.plan
    const input = {
      complete: runtime.partition === null && recordComplete,
      coverageComplete:
        plan.mode === 'record'
          ? runtime.coverage.enabled && recordComplete
          : (runtime.coverage.enabled || this.executedFiles.size === 0) &&
            (plan.graph?.coverageComplete ?? false),
      ...(runtime.coverage.enabled && {
        collectionCoverage: Object.fromEntries(this.collectionCoverage),
        coverageMaps: runtime.coverageTemplates.maps([
          ...this.collectionCoverage.values(),
          ...this.testCoverage.values(),
        ]),
        testCoverage: Object.fromEntries(this.testCoverage),
      }),
      collectionFiles: Object.fromEntries(this.collectionFiles),
      executedFiles: [...this.executedFiles],
      executedTestIds: [...this.results.keys()],
      fallbackEdges: Object.fromEntries(this.edges),
      fullyExecutedFiles:
        plan.mode === 'record'
          ? [...this.executedFiles]
          : [...this.executedFiles].filter(
              (file) => !this.replayedFiles.has(file),
            ),
      presentFiles: [...this.executedFiles, ...this.replayedFiles],
      results: Object.fromEntries(this.results),
      success: !failedRun,
      testEdges: Object.fromEntries(this.testEdges),
    }
    const span = runtime.telemetry?.span('tia.store.commit')
    let outcome
    try {
      outcome = run.record(input)
      span?.(outcome.status === 'skipped' ? 'failure' : 'success')
    } catch (error) {
      span?.('failure', error)
      throw error
    }
    if (outcome.status === 'skipped') {
      this.warn(outcome.reason)
      return undefined
    }
    const saved = outcome.graph
    if (!recordComplete) {
      this.warn(
        'TIA saved an incomplete graph because Vitest did not execute every configured test file.',
      )
    }

    const coverageReady = runtime.partition === null || saved.complete
    const shouldReportCoverage =
      runtime.coverage.enabled &&
      coverageReady &&
      (!failedRun || runtime.coverage.reportOnFailure)
    if (shouldReportCoverage) {
      const canCheckThresholds = saved.complete && saved.coverageComplete
      const report = renderCoverageReports(
        saved,
        runtime.root,
        canCheckThresholds
          ? runtime.coverage
          : { ...runtime.coverage, thresholds: null },
      )
      if (runtime.coverage.thresholds !== null && !canCheckThresholds) {
        this.warn(
          'TIA coverage thresholds were deferred because this graph is a partial shard.',
        )
      }
      if (runtime.coverage.thresholds?.autoUpdate) {
        this.warn(
          'TIA enforced coverage thresholds but did not rewrite the Vitest config for thresholds.autoUpdate.',
        )
      }
      for (const warning of report.warnings) this.warn(warning)
      for (const failure of report.thresholdFailures) {
        process.exitCode = 1
        this.error(failure.message)
      }
      if (runtime.options.log) {
        this.log(
          `TIA coverage reconstructed: ${plural(report.files, 'source file')} in ${runtime.coverage.reportsDirectory}.`,
        )
      }
    }
    if (
      runtime.coverage.enabled &&
      !coverageReady &&
      runtime.coverage.thresholds !== null
    ) {
      this.warn(
        'TIA coverage thresholds were deferred because this graph is a partial shard.',
      )
    }
    if (runtime.options.log) {
      const replayed = plan.mode === 'replay' ? plan.replayedTests : 0
      this.log(
        `TIA graph saved: ${plural(this.executedFiles.size, 'executed file')}, ${plural(replayed, 'replayed result')}.`,
      )
    }
    return shouldReportCoverage
  }

  private async recordIncludesEveryConfiguredTestFile(
    modules: ReadonlyArray<TestModule>,
  ): Promise<boolean> {
    if (this.vitest === null) return false
    try {
      const expected = new Set<string>()
      for (const project of this.vitest.projects) {
        const files = await project.globTestFiles()
        for (const file of files.testFiles) {
          const relative = projectRelative(this.runtime.root, file)
          if (relative !== null && relative !== '') expected.add(relative)
        }
      }
      const observed = new Set(
        modules
          .map((module) => projectRelative(this.runtime.root, module.moduleId))
          .filter((file): file is string => file !== null && file !== ''),
      )
      return [...expected].every((file) => observed.has(file))
    } catch {
      return false
    }
  }

  private async notifyReplayReporters(result: CachedTestResult): Promise<void> {
    if (
      this.vitest === null ||
      this.runtime.options.replayReporters.length === 0
    )
      return
    const testCase = cachedTestCase(this.vitest, this.runtime.root, result)
    for (const reporter of this.runtime.options.replayReporters) {
      for (const method of ['onTestCaseReady', 'onTestCaseResult'] as const) {
        const handler = reporter[method] as
          | ((testCase: TestCase) => Promise<void> | void)
          | undefined
        if (handler === undefined) continue
        try {
          await handler.call(reporter, testCase)
        } catch (error) {
          this.warn(
            `TIA replay reporter ${method} failed: ${errorMessage(error)}`,
          )
        }
      }
    }
  }

  private recordModuleFailures(modules: ReadonlyArray<TestModule>): void {
    for (const module of modules) {
      if (module.state() !== 'failed') continue
      const file = projectRelative(this.runtime.root, module.moduleId)
      if (file === null || file === '') continue
      const hasFailedTestCase = [...this.results.values()].some(
        (result) =>
          result.file === file &&
          result.state === 'failed' &&
          !isModuleFailureId(result.id),
      )
      if (hasFailedTestCase) continue
      const failure = moduleFailureResult(file)
      this.results.set(failure.id, failure)
    }
  }

  private log(message: string): void {
    if (this.vitest !== null) this.vitest.logger.log(`\n ${message}`)
    else console.log(message)
  }

  private error(message: string): void {
    if (this.vitest !== null) this.vitest.logger.error(message)
    else console.error(message)
  }

  private warn(message: string): void {
    if (this.vitest !== null) this.vitest.logger.warn(message)
    else console.warn(message)
  }
}
