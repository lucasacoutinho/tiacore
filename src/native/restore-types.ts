export interface RestoreArtifactResult {
  artifactId?: Array<number | string> | number | string
  provider?: string
  reason: string
  restored: boolean
  trust?: {
    keyId?: string
    reason: string
  }
}
