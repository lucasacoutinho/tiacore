import type {
  TiaArtifactAttestationV1,
  TiaArtifactClaimV1,
  TiaArtifactSigningOptions,
  TiaArtifactTrustPolicy,
} from '../core/artifacts.ts'
import type { TiaRuntimeGraph } from '../core/runtime.ts'
import { binding, nativeFunction } from './binding.ts'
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
  const { now, ...options } = input
  return fromNative(() =>
    binding().verifyArtifactAttestation({
      ...options,
      ...(now === undefined ? {} : { nowMs: now.getTime() }),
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
export const readArtifactArchive = nativeFunction(
  (addon) => addon.readArtifactArchive,
)
export const readArchiveAttestation = nativeFunction(
  (addon) => addon.readArchiveAttestation,
)
export const writeArtifactArchive = nativeFunction(
  (addon) => addon.writeArtifactArchive,
)
export const portableGraphBytes = nativeFunction(
  (addon) => addon.portableGraphBytes,
)
export const parseArtifactGraph = nativeFunction(
  (addon) => addon.parseArtifactGraph,
)
export const publishGraph = nativeFunction((addon) => addon.publishGraph)
export const restoreGraphFromSources = nativeFunction(
  (addon) => addon.restoreGraphFromSources,
)
