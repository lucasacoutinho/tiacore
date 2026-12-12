import type { ArchiveFile } from '../core/artifact-retention.ts'
import type { TiaArtifactSource } from '../core/artifacts.ts'
import type {
  TiaCoreEngineOptions,
  TiaCoreOptions,
  TiaObservation,
} from '../core/core-options.ts'
import {
  DEFAULT_CACHE_DIR,
  DEFAULT_EXCLUDE,
  DEFAULT_INCLUDE,
} from '../core/defaults.ts'
import type { RunPlan, TiaRuntimeGraph } from '../core/runtime.ts'
import { binding, nativeFunction } from './binding.ts'
import type {
  CommitOutcome,
  NativeCore,
  NativeCoreOptions,
  RecordInput,
} from './binding-types.ts'
import { freshRequested } from './env.ts'
import { fromNative, fromNativeAsync } from './errors.ts'
import { frameworkFingerprint, resolveFrameworkEdges } from './framework.ts'
import { projectFile, resolveCacheDir } from './paths.ts'
import { notifyRunComplete, notifyRunStart } from './replay.ts'

export const normalizePath = nativeFunction((addon) => addon.normalizePath)
export const isSafeRelativePath = nativeFunction(
  (addon) => addon.isSafeRelativePath,
)
export const isSafeRunner = nativeFunction((addon) => addon.isSafeRunner)
export const byCodeUnit = nativeFunction((addon) => addon.cmpUtf16)
export const select = nativeFunction((addon) => addon.select)
export const selectJson = nativeFunction((addon) => addon.selectJson)
export const findSuiteCycle = nativeFunction((addon) => addon.findSuiteCycle)
export const computeVerdict = nativeFunction((addon) => addon.computeVerdict)
export const suiteOutcomesEqual = nativeFunction(
  (addon) => addon.suiteOutcomesEqual,
)
export const archiveKey = nativeFunction((addon) => addon.archiveKey)
export const isArchiveKey = nativeFunction((addon) => addon.isArchiveKey)
export const retentionProblem = nativeFunction(
  (addon) => addon.retentionProblem,
)
export const resolveRetention = nativeFunction(
  (addon) => addon.resolveRetention,
)
export const gateDenial = nativeFunction((addon) => addon.gateDenial)
export const artifactPublishable = nativeFunction(
  (addon) => addon.artifactPublishable,
)
export const artifactPromotable = nativeFunction(
  (addon) => addon.artifactPromotable,
)
export const replayable = nativeFunction((addon) => addon.replayable)
export const mustRun = nativeFunction((addon) => addon.mustRun)
export const counterDelta = nativeFunction((addon) => addon.counterDelta)
export const archiveEntryAllowed = nativeFunction(
  (addon) => addon.archiveEntryAllowed,
)

export function pruneCandidates<T extends ArchiveFile>(
  archives: readonly T[],
  policy: Parameters<ReturnType<typeof binding>['pruneCandidates']>[1],
  nowMs: number,
  protectedKeys: readonly string[],
): T[] {
  return fromNative(() =>
    binding().pruneCandidates(archives, policy, nowMs, protectedKeys),
  )
}

export function createCoverageWindow(start: readonly number[]) {
  return fromNative(() => new (binding().NativeCoverageWindow)(start))
}

export function list<T>(value: T | T[] | undefined): T[] {
  return value === undefined ? [] : Array.isArray(value) ? value : [value]
}

function providerSources(sources: readonly TiaArtifactSource[]) {
  return sources.map((source, index) =>
    'load' in source ? { callbackIndex: index, name: source.name } : source,
  )
}

interface RunOptions extends TiaCoreOptions {
  extraFiles?: readonly string[]
  frameworkFingerprint?: string
  ignoredPrefixes?: readonly string[]
  partition?: NonNullable<NativeCoreOptions['partition']>
  projectCache?: boolean
  verificationRunner?: string
}

type PlanHeader = Omit<RunPlan, 'graph'> & {
  hasGraph: boolean
  graphCoverageComplete: boolean
}

export class CoreRun {
  readonly cacheDir: string
  readonly options: TiaCoreEngineOptions
  readonly root: string

  private readonly native: NativeCore
  private readonly frameworks: TiaCoreOptions['framework']
  private readonly coverage: boolean
  private readonly testFiles: readonly string[]
  private prepared: RunPlan | undefined
  private preparing: Promise<RunPlan> | undefined
  private finishPlanGraph: (() => void) | undefined
  private graphCoverageComplete = false

  constructor(options: RunOptions, env: NodeJS.ProcessEnv = process.env) {
    const {
      artifacts,
      coverage,
      framework,
      replayAdapters,
      frameworkFingerprint: fingerprint,
      ...configuration
    } = options
    this.frameworks = framework
    this.coverage = Boolean(coverage)
    this.testFiles = options.testFiles ?? []
    const frameworkKey =
      fingerprint ??
      (framework === undefined ? '' : frameworkFingerprint(framework))
    const fresh = options.fresh ?? freshRequested(env)
    const ignoredPrefixes = [...(configuration.ignoredPrefixes ?? [])]
    if (coverage && !configuration.projectCache) {
      const root = configuration.root ?? process.cwd()
      const directory =
        typeof coverage === 'object'
          ? (coverage.reportsDirectory ?? 'coverage')
          : 'coverage'
      const prefix = projectFile(root, resolveCacheDir(root, directory))
      if (prefix !== null) ignoredPrefixes.push(prefix)
    }
    this.native = fromNative(
      () =>
        new (binding().NativeTiaCore)({
          ...configuration,
          coverageRequested: this.coverage,
          env: Object.fromEntries(
            Object.entries(env).flatMap(([key, value]) =>
              value === undefined ? [] : [[key, value]],
            ),
          ),
          frameworkFingerprint: frameworkKey,
          fresh,
          ignoredPrefixes,
          runtime: {
            nodeVersion: process.version,
            ...(process.versions.bun === undefined
              ? {}
              : { bunVersion: process.versions.bun }),
          },
        }),
    )
    this.root = this.native.root
    this.cacheDir = this.native.cacheDir
    this.options = {
      artifacts: list(artifacts),
      artifactTrust: options.artifactTrust ?? {},
      cacheDir: resolveCacheDir(
        this.root,
        options.cacheDir ?? DEFAULT_CACHE_DIR,
      ),
      exclude: [...DEFAULT_EXCLUDE, ...(options.exclude ?? [])],
      frameworkFingerprint: frameworkKey,
      fresh,
      ignoreChanges: options.ignoreChanges ?? [],
      include: options.include ?? DEFAULT_INCLUDE,
      log: options.log ?? true,
      onUnknownChange: options.onUnknownChange ?? 'full',
      replayAdapters: list(replayAdapters),
    }
  }

  get plan(): RunPlan {
    return (this.prepared ??= this.readPlan())
  }

  private readPlan(): RunPlan {
    const { hasGraph, graphCoverageComplete, ...header } = JSON.parse(
      fromNative(() => this.native.planHeaderJson),
    ) as PlanHeader
    this.graphCoverageComplete = graphCoverageComplete

    const plan = header as RunPlan
    let graph: TiaRuntimeGraph | null | undefined = hasGraph ? undefined : null
    const loadGraph = () => {
      if (graph === undefined) {
        const json = fromNative(() => this.native.planGraphJson)
        graph = json === null ? null : (JSON.parse(json) as TiaRuntimeGraph)
      }
      return graph
    }
    Object.defineProperty(plan, 'graph', {
      configurable: true,
      enumerable: true,
      get: loadGraph,
      set: (value: TiaRuntimeGraph | null) => {
        graph = value
      },
    })
    if (hasGraph) this.finishPlanGraph = loadGraph
    return plan
  }

  get partition() {
    return fromNative(() => this.native.partition)
  }

  async prepare(notify = true): Promise<RunPlan> {
    const prepare = () => this.prepareNative()
    const pending = this.preparing?.then(prepare, prepare) ?? prepare()
    this.preparing = pending
    let plan: RunPlan
    try {
      plan = await pending
    } finally {
      if (this.preparing === pending) this.preparing = undefined
    }
    if (notify)
      await notifyRunStart(
        this.options.replayAdapters,
        plan,
        this.replayedResults(),
        console.warn,
      )
    return plan
  }

  private async prepareNative(): Promise<RunPlan> {
    // A previously returned plan still refers to the graph from its own run.
    this.finishPlanGraph?.()
    this.finishPlanGraph = undefined
    const artifacts = this.options.artifacts
    const providers = artifacts.some((source) => 'load' in source)
    await fromNativeAsync(() =>
      this.native.prepareAsync(
        providerSources(artifacts),
        providers
          ? async ({ index, context }) => {
              const provider = artifacts[index]
              if (provider === undefined || !('load' in provider)) return []
              const candidate = await provider.load(context)
              return candidate === null
                ? []
                : Array.isArray(candidate)
                  ? candidate
                  : [candidate]
            }
          : undefined,
      ),
    )
    return (this.prepared = this.readPlan())
  }

  async commitOutcome(
    observations: TiaObservation[],
    wholeTestFiles: string[],
    report?: (graph: TiaRuntimeGraph) => string | null,
  ): Promise<CommitOutcome> {
    let outcome: CommitOutcome
    const executedTestFiles = new Set([
      ...wholeTestFiles,
      ...observations.map(({ file }) => file),
    ])
    const success = observations.every((item) => item.state !== 'failed')
    if (this.frameworks === undefined && !this.coverage) {
      outcome = JSON.parse(
        fromNative(() =>
          this.native.commitOutcome(
            JSON.stringify(observations),
            wholeTestFiles,
          ),
        ),
      ) as CommitOutcome
    } else {
      const edges = observations.map((observation) =>
        resolveFrameworkEdges(this.frameworks, {
          files: [observation.file, ...observation.files],
          root: this.root,
          testFile: observation.file,
        }),
      )
      if (edges.some((edge) => !edge.complete)) {
        return {
          status: 'skipped',
          reason:
            'TIA graph was not updated because a framework edge adapter failed.',
        }
      }
      outcome = this.record({
        executedFiles: [...executedTestFiles],
        executedTestIds: observations.map(({ id }) => id),
        fullyExecutedFiles: wholeTestFiles,
        presentFiles: [...executedTestFiles, ...this.testFiles],
        results: Object.fromEntries(
          observations.map(({ files: _files, ...result }) => [
            result.id,
            result,
          ]),
        ),
        testEdges: Object.fromEntries(
          observations.map(({ file, files, id }, index) => [
            id,
            {
              file,
              files: [
                ...new Set([file, ...files, ...(edges[index]?.files ?? [])]),
              ].sort(),
            },
          ]),
        ),
        coverageComplete:
          this.coverage &&
          (this.plan.mode === 'record' || this.graphCoverageComplete),
        success,
      })
    }
    if (outcome.status === 'committed') {
      await notifyRunComplete(
        this.options.replayAdapters,
        this.plan,
        {
          coverageReportDirectory: report?.(outcome.graph) ?? null,
          executedTestFiles,
        },
        console.warn,
      )
    }
    return outcome
  }

  record(input: RecordInput): CommitOutcome {
    return JSON.parse(
      fromNative(() => this.native.record(JSON.stringify(input))),
    ) as CommitOutcome
  }

  replayedResults() {
    return fromNative(() => this.native.replayedResults())
  }
}
