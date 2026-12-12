import type { TiaArtifactSource, TiaArtifactTrustPolicy } from './artifacts.ts'
import type { TiaReplayAdapter } from './replay.ts'
import type { RuntimePlanOptions } from './runtime.ts'
import type { TiaCoverageOptions } from './coverage.ts'
import type { TiaFrameworkOptions } from './framework.ts'

export interface FingerprintOptions {
  exclude: string[]
  frameworkFingerprint: string
  include: string[]
}

export interface TiaCoreOptions {
  /** Where to restore a baseline graph from when no compatible local one exists. */
  artifacts?: TiaArtifactSource | TiaArtifactSource[]
  /** Which restored artifacts to trust; unsigned ones are rejected unless allowed. */
  artifactTrust?: TiaArtifactTrustPolicy
  cacheDir?: string
  coverage?: boolean | TiaCoverageOptions
  framework?: TiaFrameworkOptions
  exclude?: string[]
  files: string[]
  fresh?: boolean
  fingerprint?: string
  ignoreChanges?: string[]
  include?: string[]
  log?: boolean
  onUnknownChange?: 'full' | 'ignore'
  replayAdapters?: TiaReplayAdapter | TiaReplayAdapter[]
  root?: string
  runner: string
  testFiles?: string[]
}

export interface TiaObservation {
  duration?: number
  file: string
  files: string[]
  fullName: string
  id: string
  state: 'failed' | 'passed' | 'skipped'
}

export interface TiaCoreEngineOptions
  extends FingerprintOptions, RuntimePlanOptions {
  readonly artifacts: readonly TiaArtifactSource[]
  readonly artifactTrust: TiaArtifactTrustPolicy
  readonly cacheDir: string
  readonly log: boolean
  readonly replayAdapters: readonly TiaReplayAdapter[]
}
