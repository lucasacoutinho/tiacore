import { binding, nativeFunction } from './binding.ts'
import type {
  FinishedSpan,
  NativeDevtoolsServer,
  NativeObserver,
  ObserverOptions,
} from './binding-types.ts'
import { fromNative } from './errors.ts'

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
