import type { Instrumenter } from 'istanbul-lib-instrument'

import type { TiaRuntimeGraphPartition } from '../../core/runtime.ts'
import { CoverageTemplates } from '../shared/coverage-templates.ts'
import type { TiaCoverageRuntime } from '../../core/coverage.ts'
import type { RunTelemetry } from '../../native/observe.ts'
import type { CoreRun } from '../../native/core.ts'
import { coverageRuntime, type NormalizedOptions } from './options.ts'

/** Which files the plugin instruments, built from the run's options. */
export interface InstrumentationMatchers {
  readonly exclude: (path: string) => boolean
  readonly include: (path: string) => boolean
}

/**
 * Everything one Vitest instance shares between the plugin hooks and the
 * reporter. The plugin gives each instance its own, so instances in one
 * process never share a plan, a template table or a reporter's evidence.
 */
export interface TiaRuntime {
  active: boolean
  repositoryRoot: string
  coverage: TiaCoverageRuntime
  coverageTemplates: CoverageTemplates
  instrumenter: Instrumenter | null
  /** Built when the first file is transformed, after the run is planned. */
  matchers: InstrumentationMatchers | null
  options: NormalizedOptions
  partition: TiaRuntimeGraphPartition | null
  root: string
  /** The planned run, once the plugin has planned it. */
  run: CoreRun | null
  structuralFiles: string[]
  telemetry?: RunTelemetry
}

export function initialRuntime(
  options: NormalizedOptions,
  root: string,
): TiaRuntime {
  return {
    active: false,
    repositoryRoot: root,
    coverage: coverageRuntime(root, false, null),
    coverageTemplates: new CoverageTemplates(),
    instrumenter: null,
    matchers: null,
    options,
    partition: null,
    root,
    run: null,
    structuralFiles: [],
  }
}
