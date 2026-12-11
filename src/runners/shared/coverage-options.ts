import { dirname, resolve } from 'node:path'

import type {
  NormalizedCoverageOptions,
  TiaCoverageOptions,
  TiaCoverageReporterConfig,
  TiaCoverageReporterRuntime,
  TiaCoverageRuntime,
  TiaCoverageThresholds,
} from '../../core/coverage.ts'

const DEFAULT_WATERMARKS = {
  branches: [50, 80],
  functions: [50, 80],
  lines: [50, 80],
  statements: [50, 80],
} satisfies NormalizedCoverageOptions['watermarks']

export function normalizeCoverage(
  coverage: boolean | TiaCoverageOptions | undefined,
): false | NormalizedCoverageOptions {
  const requested = coverage === true ? {} : coverage || null
  return requested === null
    ? false
    : {
        clean: requested.clean ?? true,
        cleanOnRerun: requested.cleanOnRerun ?? true,
        exclude: requested.exclude ?? [],
        include: requested.include ?? null,
        reportOnFailure: requested.reportOnFailure ?? false,
        reporters: requested.reporters ?? ['text', 'html', 'json'],
        reportsDirectory: requested.reportsDirectory ?? 'coverage',
        skipFull: requested.skipFull ?? false,
        thresholds: requested.thresholds ?? null,
        watermarks: {
          branches:
            requested.watermarks?.branches ?? DEFAULT_WATERMARKS.branches,
          functions:
            requested.watermarks?.functions ?? DEFAULT_WATERMARKS.functions,
          lines: requested.watermarks?.lines ?? DEFAULT_WATERMARKS.lines,
          statements:
            requested.watermarks?.statements ?? DEFAULT_WATERMARKS.statements,
        },
      }
}

const DEFAULT_COVERAGE_REPORTERS: TiaCoverageReporterConfig[] = [
  'text',
  'html',
  'json',
]

export function coverageReporters(
  value: unknown,
): TiaCoverageReporterRuntime[] {
  const configured =
    typeof value === 'string'
      ? [value]
      : Array.isArray(value)
        ? value
        : DEFAULT_COVERAGE_REPORTERS
  const reporters: TiaCoverageReporterRuntime[] = []
  for (const item of configured) {
    if (typeof item === 'string' && item !== '') {
      reporters.push({ name: item, options: {} })
      continue
    }
    if (!Array.isArray(item) || typeof item[0] !== 'string' || item[0] === '')
      continue
    const reporterOptions: unknown = item[1]
    reporters.push({
      name: item[0],
      options:
        reporterOptions !== null &&
        typeof reporterOptions === 'object' &&
        !Array.isArray(reporterOptions)
          ? { ...reporterOptions }
          : {},
    })
  }
  return reporters.length === 0
    ? coverageReporters(DEFAULT_COVERAGE_REPORTERS)
    : reporters
}

/** The coverage configuration of Vitest's own `coverage` block, when it is enabled. */
export interface NativeCoverage {
  clean?: boolean
  cleanOnRerun?: boolean
  exclude?: string[]
  include?: string[]
  reportOnFailure?: boolean
  reporter?: unknown
  reportsDirectory?: string
  skipFull?: boolean
  thresholds?: unknown
  watermarks?: Partial<NormalizedCoverageOptions['watermarks']>
}

function nativeThresholds(value: unknown): TiaCoverageThresholds | null {
  return value !== null && typeof value === 'object'
    ? (value as TiaCoverageThresholds)
    : null
}

/**
 * Resolves tiacore's coverage: its own `coverage` option wins, otherwise
 * Vitest's enabled coverage block is taken over (tiacore reconstructs
 * coverage from the graph, so Vitest's provider is disabled).
 */
export function coverageRuntime(
  root: string,
  configured: false | NormalizedCoverageOptions,
  native: NativeCoverage | null,
): TiaCoverageRuntime {
  if (configured === false && native === null) {
    return {
      clean: true,
      cleanOnRerun: true,
      enabled: false,
      exclude: [],
      include: null,
      reportOnFailure: false,
      reporters: [],
      reportsDirectory: resolve(root, 'coverage'),
      skipFull: false,
      thresholds: null,
      watermarks: { ...DEFAULT_WATERMARKS },
    }
  }
  const runtime: TiaCoverageRuntime =
    configured === false
      ? {
          clean: native?.clean ?? true,
          cleanOnRerun: native?.cleanOnRerun ?? true,
          enabled: true,
          exclude: native?.exclude ?? [],
          include: native?.include ?? null,
          reportOnFailure: native?.reportOnFailure ?? false,
          reporters: coverageReporters(native?.reporter),
          reportsDirectory: resolve(
            root,
            native?.reportsDirectory ?? 'coverage',
          ),
          skipFull: native?.skipFull ?? false,
          thresholds: nativeThresholds(native?.thresholds),
          watermarks: {
            branches:
              native?.watermarks?.branches ?? DEFAULT_WATERMARKS.branches,
            functions:
              native?.watermarks?.functions ?? DEFAULT_WATERMARKS.functions,
            lines: native?.watermarks?.lines ?? DEFAULT_WATERMARKS.lines,
            statements:
              native?.watermarks?.statements ?? DEFAULT_WATERMARKS.statements,
          },
        }
      : {
          clean: configured.clean,
          cleanOnRerun: configured.cleanOnRerun,
          enabled: true,
          exclude: configured.exclude,
          include: configured.include,
          reportOnFailure: configured.reportOnFailure,
          reporters: coverageReporters(configured.reporters),
          reportsDirectory: resolve(root, configured.reportsDirectory),
          skipFull: configured.skipFull,
          thresholds:
            configured.thresholds ?? nativeThresholds(native?.thresholds),
          watermarks: configured.watermarks,
        }
  if (
    runtime.reportsDirectory === resolve(root) ||
    dirname(runtime.reportsDirectory) === runtime.reportsDirectory
  ) {
    throw new Error(
      `tiacore cannot use the project or filesystem root as coverage.reportsDirectory: ${runtime.reportsDirectory}`,
    )
  }
  return runtime
}
