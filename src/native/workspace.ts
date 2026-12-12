import type {
  TiaWorkspaceLane,
  TiaWorkspaceLaneRunner,
  TiaWorkspaceOptions,
  TiaWorkspaceResult,
} from '../core/workspace.ts'
import { runWorkspaceAsync } from './assurance.ts'
import { binding } from './binding.ts'
import type { NativeWorkspaceOptions } from './binding-types.ts'
import { fromNative } from './errors.ts'

function nativeLane(
  lane: TiaWorkspaceLane,
): NativeWorkspaceOptions['lanes'][number] {
  const { command, environment, runner, ...configuration } = lane
  if ((command === undefined) === (runner === undefined)) {
    throw new Error(
      `TIA workspace lane ${lane.id} must define exactly one command or runner`,
    )
  }
  if (runner !== undefined && typeof runner?.run !== 'function') {
    throw new Error(
      'TIA workspace options: expected an object with a run() method',
    )
  }
  return {
    ...configuration,
    command: command ?? lane.id,
    ...(environment === undefined
      ? {}
      : {
          environment: Object.fromEntries(
            Object.entries(environment).map(([key, value]) => [
              key,
              value ?? null,
            ]),
          ),
        }),
  }
}

function laneSucceeded(result: unknown): boolean {
  if (
    result === null ||
    (typeof result !== 'object' && typeof result !== 'function')
  )
    return true
  if ('success' in result && result.success === false) return false
  return !('status' in result && result.status !== 0)
}

export class TiaWorkspaceRunner {
  private readonly options: NativeWorkspaceOptions
  private readonly callbacks = new Map<string, TiaWorkspaceLaneRunner>()

  constructor(options: TiaWorkspaceOptions) {
    if (
      options.concurrency !== undefined &&
      !Number.isFinite(options.concurrency)
    ) {
      throw new Error(
        'TIA workspace options concurrency Expected a finite number',
      )
    }
    this.options = { ...options, lanes: options.lanes.map(nativeLane) }
    fromNative(() => binding().validateWorkspace(this.options))
    for (const lane of options.lanes) {
      if (lane.runner !== undefined) this.callbacks.set(lane.id, lane.runner)
    }
  }

  async run(): Promise<TiaWorkspaceResult> {
    if (this.callbacks.size === 0) return runWorkspaceAsync(this.options)
    const results = new Map<string, unknown>()
    const receipt = await runWorkspaceAsync(
      this.options,
      [...this.callbacks.keys()],
      async (id) => {
        const runner = this.callbacks.get(id)
        if (runner === undefined)
          throw new Error(`TIA workspace lane ${id} has no runner`)
        const result = await runner.run()
        results.set(id, result)
        return { success: laneSucceeded(result) }
      },
    )
    return {
      ...receipt,
      lanes: receipt.lanes.map((lane) =>
        results.has(lane.id) ? { ...lane, result: results.get(lane.id) } : lane,
      ),
    }
  }
}

export function tia(options: TiaWorkspaceOptions): TiaWorkspaceRunner {
  return new TiaWorkspaceRunner(options)
}
