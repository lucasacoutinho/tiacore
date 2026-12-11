import type {
  TiaArtifactEnvelope,
  TiaImpactGraph,
  TiaImpactPlan,
  TiaImpactPlanInput,
} from '../core/protocol.ts'
import type { TiaRuntimeGraph } from '../core/runtime.ts'
import { binding, nativeFunction } from './binding.ts'
import { fromNative } from './errors.ts'

function record(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined
}

function requireDefined(fields: Record<string, unknown>, keys: string[]) {
  for (const key of keys) {
    if (Object.hasOwn(fields, key) && fields[key] === undefined) {
      throw Object.assign(new Error(`Expected ${key} to be defined`), {
        _tag: 'TiaInvalid',
      })
    }
  }
}

function checkImpactOptionals(value: unknown): void {
  const graph = record(value)
  if (graph === undefined) return
  requireDefined(graph, ['invalidators', 'knownSources'])
  if (!Array.isArray(graph.suites)) return
  for (const entry of graph.suites) {
    const suite = record(entry)
    if (suite !== undefined) {
      requireDefined(suite, ['dependsOn', 'resourceLocks', 'tags'])
    }
  }
}

export function normalizeProtocolPath(value: string): string {
  return fromNative(() => binding().normalizeProtocolPath(value))
}

export function normalizeProtocolPaths(values: readonly string[]): string[] {
  return fromNative(() => binding().normalizeProtocolPaths(values))
}

export function parseImpactGraph(value: unknown): TiaImpactGraph {
  checkImpactOptionals(value)
  if (typeof value === 'object' && value !== null && !Array.isArray(value)) {
    try {
      const json = JSON.stringify(value)
      if (json !== undefined) {
        return JSON.parse(
          fromNative(() => binding().parseImpactGraphJson(json)),
        ) as TiaImpactGraph
      }
    } catch (error) {
      if (
        error instanceof Error &&
        '_tag' in error &&
        error._tag === 'TiaInvalid'
      ) {
        throw error
      }
    }
  }
  return fromNative(() => binding().parseImpactGraph(value))
}

export function decodeImpactGraphForPlan(value: unknown): TiaImpactGraph {
  checkImpactOptionals(value)
  return fromNative(() => binding().decodeImpactGraphForPlan(value))
}

export function parseArtifactEnvelope(value: unknown): TiaArtifactEnvelope {
  return fromNative(() => binding().parseArtifactEnvelope(value))
}

export function createImpactPlan(input: TiaImpactPlanInput): TiaImpactPlan {
  return fromNative(() => binding().planProtocol(JSON.stringify(input)))
}

export function mergeImpactGraphs(
  graphs: readonly TiaImpactGraph[],
): TiaImpactGraph {
  return fromNative(() => binding().mergeImpactGraphs(graphs))
}

export const canonicalGraph = nativeFunction((addon) => addon.canonicalGraph)
export const canonicalJsonString = nativeFunction(
  (addon) => addon.canonicalJsonString,
)
export const sha256Hex = nativeFunction((addon) => addon.sha256Hex)
export function parseRuntimeGraph(value: unknown): TiaRuntimeGraph | null {
  const graph = record(value)
  if (graph === undefined) return null
  const templates = new Set(
    Object.values(record(graph.coverageMaps) ?? {}).map(record),
  )
  let json: string
  try {
    json = JSON.stringify(
      graph,
      function (this: object, key, field: unknown): unknown {
        // The table must be an object. Its instrumentation data is opaque to
        // the graph guard and can contain values beyond the JSON data model.
        if (
          (key === 'branchMap' || key === 'fnMap' || key === 'statementMap') &&
          templates.has(this as Record<string, unknown>) &&
          record(field) !== undefined
        ) {
          return {}
        }
        return field === undefined ? null : field
      },
    )
  } catch {
    return null
  }
  return binding().isRuntimeGraphJson(json) ? (value as TiaRuntimeGraph) : null
}
export const protocolConstants = nativeFunction(
  (addon) => addon.protocolConstants,
)
