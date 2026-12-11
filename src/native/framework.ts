import type {
  TiaFrameworkEdgeContext,
  TiaFrameworkOptions,
} from '../core/framework.ts'
import {
  builtinFrameworkFingerprint,
  discoverFrameworkEdges,
} from './engine.ts'
import { errorMessage } from './errors.ts'
import { resolveCacheDir, trackedFile } from './paths.ts'

function configured(options: TiaFrameworkOptions = {}) {
  const { adapters, ...builtins } = options
  return {
    builtins,
    callbacks: adapters === undefined ? [] : [adapters].flat(),
  }
}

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
  const native = discoverFrameworkEdges({ ...context, options: builtins })
  const files = new Set(native.files)
  let { complete } = native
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
      complete = false
      warn(
        `TIA framework edge adapter ${adapter.name} failed: ${errorMessage(error)}`,
      )
    }
  }
  return { complete, files: [...files].sort() }
}
