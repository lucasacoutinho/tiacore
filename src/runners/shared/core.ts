import type {
  TiaCoreEngineOptions,
  TiaCoreOptions,
  TiaObservation,
} from '../../core/core-options.ts'
import type {
  CachedTestResult,
  RunPlan,
  TiaRuntimeGraph,
} from '../../core/runtime.ts'
import { CoreRun } from '../../native/core.ts'
import { RunTelemetry } from '../../native/observe.ts'
import { coverageReport } from './coverage-report.ts'

/** Plans runs and saves observed results to the runner's graph. */
export class TiaCore {
  readonly cacheDir: string
  readonly options: TiaCoreEngineOptions
  readonly root: string

  private readonly run: CoreRun
  private readonly requestedCoverage: TiaCoreOptions['coverage']

  constructor(options: TiaCoreOptions) {
    this.run = new CoreRun(options)
    this.cacheDir = this.run.cacheDir
    this.options = this.run.options
    this.root = this.run.root
    this.requestedCoverage = options.coverage
  }

  get plan(): RunPlan {
    return this.run.plan
  }

  async prepare(): Promise<RunPlan> {
    const telemetry = RunTelemetry.configured()
    const span = telemetry?.span('tia.prepare')
    try {
      const plan = await this.run.prepare()
      span?.('success')
      telemetry?.finish('success')
      return plan
    } catch (error) {
      span?.('failure', error)
      telemetry?.finish('failure')
      throw error
    }
  }

  async commit(
    observations: TiaObservation[],
    wholeTestFiles: string[],
  ): Promise<TiaRuntimeGraph | null> {
    const outcome = await this.run.commitOutcome(
      observations,
      wholeTestFiles,
      coverageReport(this.root, this.requestedCoverage, this.options.log),
    )
    return outcome.status === 'committed' ? outcome.graph : null
  }

  replayedResults(): CachedTestResult[] {
    return this.run.replayedResults()
  }
}
