import { randomBytes } from 'node:crypto'

import { binding, nativeFunction } from './binding.ts'
import type {
  FinishedSpan,
  NativeDevtoolsServer,
  NativeObserver,
  ObserverOptions,
} from './binding-types.ts'
import { errorMessage, fromNative } from './errors.ts'

export function createObserver(options?: ObserverOptions): NativeObserver {
  return fromNative(() => new (binding().NativeObserver)(options))
}

export function startDevtools(
  port?: number,
  metricsIntervalMs?: number,
): NativeDevtoolsServer {
  return fromNative(() =>
    binding().NativeDevtoolsServer.start(port, metricsIntervalMs),
  )
}

export const writeCrashReport = nativeFunction(
  (addon) => addon.writeCrashReport,
)
export const renderSpanTree = nativeFunction((addon) => addon.renderSpanTree)
export const renderSpanTimeline = (spans: readonly FinishedSpan[]): string =>
  fromNative(() => binding().renderSpanTimeline(spans))
export const probeDevtoolsReachable = nativeFunction(
  (addon) => addon.probeDevtoolsReachable,
)

export class RunTelemetry {
  private readonly observer = createObserver()
  private readonly traceId = randomBytes(16).toString('hex')
  private readonly started = performance.now()

  static configured(): RunTelemetry | undefined {
    return [
      process.env.TIACORE_DEVTOOLS,
      process.env.TIACORE_METRICS_FILE,
      process.env.TIACORE_OTLP_URL,
      process.env.TIACORE_TRACE_FILE,
    ].some((value) => value?.trim())
      ? new RunTelemetry()
      : undefined
  }

  span(name: string) {
    const startUnixNanos = (BigInt(Date.now()) * 1_000_000n).toString()
    const started = performance.now()
    const spanId = randomBytes(8).toString('hex')
    return (status: FinishedSpan['status'], cause?: unknown): void => {
      this.observer.recordSpan({
        attributes: {},
        durationMs: performance.now() - started,
        name,
        spanId,
        startUnixNanos,
        status,
        traceId: this.traceId,
        ...(cause === undefined ? {} : { errorMessage: errorMessage(cause) }),
      })
    }
  }

  finish(outcome: Parameters<NativeObserver['recordRun']>[0]): void {
    this.observer.recordRun(
      outcome,
      performance.now() - this.started,
      process.memoryUsage().heapUsed,
    )
    this.observer.flush()
  }
}
