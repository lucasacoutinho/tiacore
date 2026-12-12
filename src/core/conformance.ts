import type { TIA_PROTOCOL_VERSION } from './protocol.ts'

export const TIA_ADAPTER_CONFORMANCE_VERSION = 1 as const

export type TiaAdapterCapabilityLevel =
  | 'observed-file-tia'
  | 'runtime-tia'
  | 'static-impact'

export type TiaAdapterFeature =
  | 'cached-outcomes'
  | 'coverage-reconstruction'
  | 'parallelism'
  | 'partitions'
  | 'subprocess-observation'
  | 'worktrees'

export type TiaAdapterSelectionGranularity =
  | 'flow'
  | 'package'
  | 'profile'
  | 'test-case'
  | 'test-file'

export interface TiaAdapterScenarioEvidence {
  assertions: number
  command?: string
  durationMs?: number
  fixture: string
}

export interface TiaAdapterScenarioResult {
  evidence: TiaAdapterScenarioEvidence
  id: string
  passed: boolean
}

export interface TiaAdapterCertificationReceipt {
  adapter: string
  capabilityLevel: TiaAdapterCapabilityLevel
  contractVersion: typeof TIA_ADAPTER_CONFORMANCE_VERSION
  environment: {
    architecture: string
    operatingSystem: string
  }
  features: TiaAdapterFeature[]
  generatedAt: string
  protocolVersion: typeof TIA_PROTOCOL_VERSION
  runner: {
    name: string
    version: string
  }
  scenarios: TiaAdapterScenarioResult[]
  selectionGranularity: TiaAdapterSelectionGranularity
  sourceRevision: string
}

export interface TiaAdapterCertification {
  adapter: string
  capabilityLevel: TiaAdapterCapabilityLevel
  features: TiaAdapterFeature[]
  passedScenarios: number
  requiredScenarios: string[]
  runner: string
  sourceRevision: string
}

export interface TiaAdapterScenarioDefinition {
  capabilityLevels?: TiaAdapterCapabilityLevel[]
  feature?: TiaAdapterFeature
  id: string
}

export const TIA_ADAPTER_CONFORMANCE_SCENARIOS: readonly TiaAdapterScenarioDefinition[] =
  Object.freeze([
    { id: 'baseline-full' },
    { id: 'no-change-skip' },
    { id: 'affected-selective' },
    { id: 'unknown-change-full' },
    { id: 'structural-change-full' },
    { id: 'corrupt-graph-full' },
    { id: 'environment-change-full' },
    { id: 'cross-platform-paths' },
    { id: 'resource-locks' },
    {
      capabilityLevels: ['observed-file-tia', 'runtime-tia'],
      id: 'incomplete-observation-full',
    },
    {
      capabilityLevels: ['observed-file-tia', 'runtime-tia'],
      id: 'worker-crash-full',
    },
    {
      capabilityLevels: ['runtime-tia'],
      id: 'previous-failure-rerun',
    },
    { feature: 'cached-outcomes', id: 'cached-outcomes-replayed' },
    { feature: 'coverage-reconstruction', id: 'coverage-reconstructed' },
    { feature: 'parallelism', id: 'parallel-plan-deterministic' },
    { feature: 'partitions', id: 'partitions-complete-before-promotion' },
    { feature: 'subprocess-observation', id: 'subprocess-boundary-safe' },
    { feature: 'worktrees', id: 'worktree-ancestry-safe' },
  ] satisfies TiaAdapterScenarioDefinition[])

export interface TiaExecutableScenario {
  arguments?: string[]
  assertions?: number
  command: string
  cwd?: string
  environment?: Record<string, string>
  fixture: string
  id: string
  timeoutMs?: number
}

export interface TiaExecutableCertificationOptions {
  adapter: string
  capabilityLevel: TiaAdapterCapabilityLevel
  features?: TiaAdapterFeature[]
  root?: string
  runner: { name: string; version: string }
  scenarios: TiaExecutableScenario[]
  selectionGranularity: TiaAdapterCertificationReceipt['selectionGranularity']
  sourceRevision: string
}
