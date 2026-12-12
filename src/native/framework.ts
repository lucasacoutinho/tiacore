import type {
  TiaFrameworkEdgeContext,
  TiaFrameworkEdgeAdapter,
  TiaFrameworkOptions,
} from '../core/framework.ts'
import { builtinFrameworkFingerprint } from './engine.ts'
import type { NativeFrameworkOptions } from './binding-types.ts'
import { binding, nativeFunction } from './binding.ts'
import { errorMessage } from './errors.ts'
import { resolveCacheDir, trackedFile } from './paths.ts'

function configured(options: TiaFrameworkOptions = {}) {
  const { adapters, ...builtins } = options
  return {
    builtins,
    callbacks: adapters === undefined ? [] : [adapters].flat(),
  }
}

export const tablesFromSql = nativeFunction((addon) => addon.tablesFromSql)
export const matchingFrameworkFiles = nativeFunction(
  (addon) => addon.matchingFrameworkFiles,
)

export function frameworkAdapter(
  name: keyof NativeFrameworkOptions,
  options: NativeFrameworkOptions,
): TiaFrameworkEdgeAdapter {
  const native = new (binding().NativeFrameworkEdges)(options)
  const fingerprints = JSON.parse(builtinFrameworkFingerprint(options)) as {
    name: string
    fingerprint: string
  }[]
  const identity = fingerprints.find((entry) => entry.name === name)
  if (identity === undefined)
    throw new Error(`Missing framework adapter ${name}`)
  return {
    ...identity,
    resolve: (context) => native.resolveAdapter(name, context),
  }
}

const resolvedBuiltins = new WeakMap<
  TiaFrameworkOptions,
  InstanceType<ReturnType<typeof binding>['NativeFrameworkEdges']>
>()

export function frameworkFingerprint(
  options: TiaFrameworkOptions | undefined,
): string {
  if (options === undefined) return '[]'
  const { builtins, callbacks } = configured(options)
  const fingerprint = builtinFrameworkFingerprint(builtins)
  if (callbacks.length === 0) return fingerprint
  const members = callbacks.map(({ fingerprint: key = '', name }) =>
    JSON.stringify({ fingerprint: key, name }),
  )
  if (fingerprint === '[]') return `[${members.join(',')}]`
  return `${fingerprint.slice(0, -1)},${members.join(',')}]`
}

export function resolveFrameworkEdges(
  options: TiaFrameworkOptions | undefined,
  context: TiaFrameworkEdgeContext,
  warn: (message: string) => void = console.warn,
  repositoryRoot = context.root,
): { files: string[]; complete: boolean } {
  if (options === undefined) return { files: [], complete: true }
  const { builtins, callbacks } = configured(options)
  let resolver = resolvedBuiltins.get(options)
  if (resolver === undefined) {
    resolver = new (binding().NativeFrameworkEdges)(builtins)
    resolvedBuiltins.set(options, resolver)
  }
  const native = resolver.resolve(context)
  if (!native.complete) return { complete: false, files: [] }
  const files = new Set(native.files)
  for (const adapter of callbacks) {
    try {
      for (const path of adapter.resolve(context)) {
        const file = trackedFile(
          context.root,
          resolveCacheDir(context.root, path),
          repositoryRoot,
        )
        if (file !== null) files.add(file)
      }
    } catch (error) {
      warn(
        `TIA framework edge adapter ${adapter.name} failed: ${errorMessage(error)}`,
      )
      return { complete: false, files: [] }
    }
  }
  return { complete: true, files: [...files].sort() }
}
