import type {
  TiaArtifactAttestationV1,
  TiaArtifactClaimV1,
  TiaArtifactSigningOptions,
  TiaArtifactTrustPolicy,
} from '../core/artifacts.ts'
import type { TiaRuntimeGraph } from '../core/runtime.ts'
import { asyncNativeFunction, binding, nativeFunction } from './binding.ts'
import { fromNative } from './errors.ts'

import type { TiaArtifactTrustResult } from './binding-types.ts'

export type { TiaArtifactTrustResult } from './binding-types.ts'

export interface VerifyArtifactInput {
  attestation: unknown
  graph: TiaRuntimeGraph
  graphSha256?: string
  now?: Date
  policy?: TiaArtifactTrustPolicy
  runner?: string
}

export function createArtifactAttestation(
  claim: TiaArtifactClaimV1,
  options: TiaArtifactSigningOptions,
): TiaArtifactAttestationV1 {
  return fromNative(() =>
    binding().createArtifactAttestation(
      claim,
      options.keyId,
      options.privateKey,
    ),
  )
}

export function verifyArtifactAttestation(
  input: VerifyArtifactInput,
): TiaArtifactTrustResult {
  const { now, policy, ...options } = input
  const nowMs = now?.getTime()
  const { maxAgeSeconds, ...policyFields } = policy ?? {}
  const nonFiniteMaxAge =
    maxAgeSeconds === undefined || Number.isFinite(maxAgeSeconds)
      ? undefined
      : (String(maxAgeSeconds) as 'NaN' | 'Infinity' | '-Infinity')
  return fromNative(() =>
    binding().verifyArtifactAttestation({
      ...options,
      ...(nowMs === undefined
        ? {}
        : Number.isFinite(nowMs)
          ? { nowMs }
          : { invalidNow: true }),
      ...(nonFiniteMaxAge === undefined ? {} : { nonFiniteMaxAge }),
      ...(policy === undefined
        ? {}
        : {
            policy: nonFiniteMaxAge === undefined ? policy : policyFields,
          }),
    }),
  )
}

export const parseArtifactAttestation = nativeFunction(
  (addon) => addon.parseArtifactAttestation,
)
export const parseArtifactManifest = nativeFunction(
  (addon) => addon.parseArtifactManifest,
)
export const attestationPayload = nativeFunction(
  (addon) => addon.attestationPayload,
)
export function readArtifactArchive(archive: Uint8Array, runner?: string) {
  return fromNative(() =>
    binding().readArtifactArchive(asBuffer(archive), runner),
  )
}

export function readArchiveAttestation(archive: Uint8Array) {
  return fromNative(() => binding().readArchiveAttestation(asBuffer(archive)))
}

function asBuffer(bytes: Uint8Array): Buffer {
  return Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength)
}

export const writeArtifactArchive = nativeFunction(
  (addon) => addon.writeArtifactArchive,
)
export const portableGraphBytes = nativeFunction(
  (addon) => addon.portableGraphBytes,
)
export function parseArtifactGraph(value: unknown): TiaRuntimeGraph | null {
  if (typeof value === 'string') return binding().parseArtifactGraph(value)
  if (value === null || typeof value !== 'object') return null
  let text: string
  try {
    text = JSON.stringify(value)
  } catch {
    return null
  }
  return typeof text === 'string' ? binding().parseArtifactGraph(text) : null
}
export const publishGraph = nativeFunction((addon) => addon.publishGraph)
export const restoreGraphFromSources = nativeFunction(
  (addon) => addon.restoreGraphFromSources,
)
export const restoreGraphFromSourcesAsync = asyncNativeFunction(
  (addon) => addon.restoreGraphFromSourcesAsync,
)
