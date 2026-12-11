// Validates the shipped docs/protocol/capabilities/adapter-capabilities-v1.json for
// test/assurance/capabilities.test.ts. Nothing in the package reads that file.

import { readFileSync } from 'node:fs'
import { Ajv2020 } from 'ajv/dist/2020.js'

import type {
  TiaAdapterCapabilityLevel,
  TiaAdapterSelectionGranularity,
} from '../../src/core/conformance.ts'

export interface AdapterCapability {
  baselines: Array<'explicit-changes' | 'filesystem' | 'git'>
  boundaries: string[]
  cachedOutcomes: boolean
  capabilityLevel: TiaAdapterCapabilityLevel
  coverageReconstruction: boolean
  dependencyEvidence: 'runtime' | 'runtime-and-static' | 'static'
  entryPoint: string
  factory: string | null
  id: string
  nativeParallelism: boolean
  selectionGranularity: TiaAdapterSelectionGranularity
}

export interface AdapterCapabilityContract {
  $schema?: string
  adapters: AdapterCapability[]
  contractVersion: 1
}

const validate = new Ajv2020({
  strict: false,
}).compile<AdapterCapabilityContract>(
  JSON.parse(
    readFileSync(
      new URL(
        '../../docs/protocol/schemas/tiacore-adapter-capabilities-v1.schema.json',
        import.meta.url,
      ),
      'utf8',
    ),
  ),
)

export function parseAdapterCapabilities(
  value: unknown,
): AdapterCapabilityContract {
  if (!validate(value))
    throw new Error(
      'TIA adapter capabilities: ' + JSON.stringify(validate.errors),
    )
  const ids = value.adapters.map(({ id }) => id)
  if (new Set(ids).size !== ids.length)
    throw new Error('TIA adapter capabilities: duplicate adapter ids')
  for (const adapter of value.adapters) {
    const {
      capabilityLevel,
      dependencyEvidence,
      cachedOutcomes,
      selectionGranularity,
      factory,
      coverageReconstruction,
    } = adapter
    if (
      capabilityLevel === 'runtime-tia' &&
      (dependencyEvidence !== 'runtime' ||
        !cachedOutcomes ||
        selectionGranularity !== 'test-case' ||
        factory !== 'tia')
    ) {
      throw new Error(
        `TIA adapter capabilities: ${adapter.id} has inconsistent runtime TIA capabilities`,
      )
    }
    if (
      capabilityLevel === 'static-impact' &&
      (dependencyEvidence !== 'static' ||
        cachedOutcomes ||
        coverageReconstruction)
    ) {
      throw new Error(
        `TIA adapter capabilities: ${adapter.id} has inconsistent static capabilities`,
      )
    }
  }
  return value
}
