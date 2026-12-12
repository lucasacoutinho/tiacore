import type { TiaSuiteDescriptor } from '../../core/protocol.ts'
import { executeSuites as executeNative } from '../../native/engine.ts'
import { inheritedEnvironment, runProcess } from './process.ts'

interface SuiteRun {
  argumentsFor: (suite: TiaSuiteDescriptor) => string[]
  command: string
  cwd: string
  environment?: Readonly<Record<string, string | undefined>>
  maxConcurrency: number
  signal?: AbortSignal
  suites: readonly TiaSuiteDescriptor[]
}

export async function executeSuites({
  argumentsFor,
  command,
  cwd,
  environment,
  maxConcurrency,
  signal: supplied,
  suites,
}: SuiteRun) {
  if (!Number.isSafeInteger(maxConcurrency) || maxConcurrency < 1) {
    throw new Error('TIA adapter maxConcurrency must be a positive integer')
  }
  const controller = new AbortController()
  const signal =
    supplied === undefined
      ? controller.signal
      : AbortSignal.any([supplied, controller.signal])
  const byId = new Map(suites.map((suite) => [suite.id, suite]))
  const env = inheritedEnvironment(environment)
  try {
    return await executeNative({ maxConcurrency, suites }, async (id) => {
      try {
        return (
          await runProcess({
            args: argumentsFor(byId.get(id)!),
            command,
            cwd,
            env,
            group: 'shared',
            signal,
            stdio: 'forward',
          })
        ).status
      } catch (error) {
        controller.abort(error)
        throw error
      }
    })
  } catch (error) {
    signal.throwIfAborted()
    throw error
  }
}
