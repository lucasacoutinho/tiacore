import type { TiaObservation } from '../../core/core-options.ts'

export const PLAYWRIGHT_DEPENDENCIES_ATTACHMENT = 'tiacore.dependencies.json'
export const PLAYWRIGHT_SESSION_ENV = 'TIA_PLAYWRIGHT_SESSION'
export const PLAYWRIGHT_ROOT_ENV = 'TIA_PLAYWRIGHT_ROOT'

export interface PlaywrightObservation extends TiaObservation {
  dependenciesComplete: boolean
}

export interface PlaywrightRunReport {
  configuredTestIds: string[]
  observations: PlaywrightObservation[]
  /** Playwright ran one shard (`--shard` or the config's `shard`). */
  sharded: boolean
  status: 'failed' | 'interrupted' | 'passed' | 'timedout'
}
