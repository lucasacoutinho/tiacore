import type {
  TiaArtifactEnvelope,
  TiaImpactGraph,
  TiaImpactPlan,
  TiaImpactPlanInput,
} from '../core/protocol.ts'
import { binding, nativeFunction } from './binding.ts'
import { fromNative } from './errors.ts'

export function normalizeProtocolPath(value: string): string {
  return fromNative(() => binding().normalizeProtocolPath(value))
}

export function normalizeProtocolPaths(values: readonly string[]): string[] {
  return fromNative(() => binding().normalizeProtocolPaths(values))
}

export function parseImpactGraph(value: unknown): TiaImpactGraph {
  return fromNative(() => binding().parseImpactGraph(value))
}

export function decodeImpactGraphForPlan(value: unknown): TiaImpactGraph {
  return fromNative(() => binding().decodeImpactGraphForPlan(value))
}

export function parseArtifactEnvelope(value: unknown): TiaArtifactEnvelope {
  return fromNative(() => binding().parseArtifactEnvelope(value))
}

export function createImpactPlan(input: TiaImpactPlanInput): TiaImpactPlan {
  return fromNative(() => binding().planProtocol(input))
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
export const parseRuntimeGraph = nativeFunction(
  (addon) => addon.parseRuntimeGraph,
)
export const protocolConstants = nativeFunction(
  (addon) => addon.protocolConstants,
)
