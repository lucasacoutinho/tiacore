export {
  createFilesystemArtifactSink,
  tia,
  TiaArtifactPublisher,
} from '../native/publisher.ts'
export {
  createArtifactAttestation,
  parseArtifactAttestation,
  verifyArtifactAttestation,
} from '../native/artifacts.ts'
export {
  TIA_ARTIFACT_ATTESTATION_VERSION,
  TIA_ARTIFACT_MANIFEST_VERSION,
} from '../core/artifacts.ts'
export type {
  TiaArtifactAttestationV1,
  TiaArtifactClaimV1,
  TiaArtifactLineage,
  TiaArtifactManifestEntry,
  TiaArtifactManifestV1,
  TiaArtifactPublishReceipt,
  TiaArtifactPublisherOptions,
  TiaArtifactRetentionOptions,
  TiaArtifactSink,
  TiaArtifactSinkInput,
  TiaArtifactSinkResult,
  TiaArtifactSigningOptions,
  TiaArtifactTrustPolicy,
  TiaFilesystemArtifactSinkOptions,
} from '../core/artifacts.ts'
export type { TiaArtifactTrustResult } from '../native/artifacts.ts'
