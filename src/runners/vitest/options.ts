import { existsSync } from 'node:fs'
import { resolve } from 'node:path'

import type {
  TiaArtifactSource,
  TiaArtifactTrustPolicy,
} from '../../core/artifacts.ts'
import {
  DEFAULT_CACHE_DIR,
  DEFAULT_EXCLUDE,
  DEFAULT_INCLUDE,
} from '../../core/defaults.ts'
import { envFlag, freshRequested } from '../../native/env.ts'
import type { TiaReplayAdapter, TiaReplayReporter } from '../../core/replay.ts'
import type {
  NormalizedCoverageOptions,
  TiaCoverageOptions,
} from '../../core/coverage.ts'
import type { TiaFrameworkOptions } from '../../core/framework.ts'
import { slash } from '../../native/paths.ts'
import { normalizeCoverage } from '../shared/coverage-options.ts'

const TEST_FILE_PATTERN =
  /(?:^|\/)(?:__tests__\/.*|[^/]+\.(?:test|spec))\.(?:[cm]?[jt]sx?)$/u

export {
  coverageRuntime,
  coverageReporters,
} from '../shared/coverage-options.ts'
export type { NativeCoverage } from '../shared/coverage-options.ts'

export interface TiaOptions {
  artifacts?: TiaArtifactSource | TiaArtifactSource[]
  artifactTrust?: TiaArtifactTrustPolicy
  enabled?: boolean
  cacheDir?: string
  shardGroup?: string
  include?: string[]
  exclude?: string[]
  ignoreChanges?: string[]
  fresh?: boolean
  onUnknownChange?: 'full' | 'ignore'
  log?: boolean
  coverage?: boolean | TiaCoverageOptions
  frameworks?: TiaFrameworkOptions
  replayAdapters?: TiaReplayAdapter | TiaReplayAdapter[]
  replayReporters?: TiaReplayReporter | TiaReplayReporter[]
}

export interface NormalizedOptions {
  artifacts: TiaArtifactSource[]
  artifactTrust: TiaArtifactTrustPolicy
  cacheDir: string
  coverage: false | NormalizedCoverageOptions
  enabled: boolean
  exclude: string[]
  fresh: boolean
  frameworks: TiaFrameworkOptions | undefined
  ignoreChanges: string[]
  include: string[]
  log: boolean
  onUnknownChange: 'full' | 'ignore'
  replayAdapters: TiaReplayAdapter[]
  replayReporters: TiaReplayReporter[]
  shardGroup?: string
}

/** Enabled by `TIA`, else on CI or for `vitest run`, never in watch mode. */
export function defaultEnabled(
  env: Readonly<Record<string, string | undefined>>,
  argv: readonly string[],
): boolean {
  if (env['TIA'] !== undefined) return envFlag(env, 'TIA')
  return envFlag(env, 'CI') || argv.includes('run') || argv.includes('--run')
}

function list<T>(value: T | T[] | undefined): T[] {
  return value === undefined ? [] : Array.isArray(value) ? value : [value]
}

export function normalizeOptions(
  options: TiaOptions,
  env: Readonly<Record<string, string | undefined>> = process.env,
  argv: readonly string[] = process.argv,
): NormalizedOptions {
  const shardGroup =
    options.shardGroup ??
    (env['TIA_SHARD_GROUP']?.trim() === '' ? undefined : env['TIA_SHARD_GROUP'])
  return {
    artifacts: list(options.artifacts),
    artifactTrust: options.artifactTrust ?? {},
    cacheDir: options.cacheDir ?? DEFAULT_CACHE_DIR,
    coverage: normalizeCoverage(options.coverage),
    enabled: options.enabled ?? defaultEnabled(env, argv),
    exclude: [...DEFAULT_EXCLUDE, ...(options.exclude ?? [])],
    fresh: options.fresh ?? freshRequested(env),
    frameworks: options.frameworks,
    ignoreChanges: options.ignoreChanges ?? [],
    include: options.include ?? DEFAULT_INCLUDE,
    log: options.log ?? true,
    onUnknownChange: options.onUnknownChange ?? 'full',
    replayAdapters: list(options.replayAdapters),
    replayReporters: [...new Set(list(options.replayReporters))],
    ...(shardGroup === undefined ? {} : { shardGroup }),
  }
}

const OPTION_VALUES = new Set(['--config', '-c', '--dir', '--root'])

function isCliFileArgument(root: string, argument: string): boolean {
  const clean = slash(argument.replace(/:\d+$/u, ''))
  return (
    TEST_FILE_PATTERN.test(clean) ||
    (clean !== 'run' &&
      clean !== 'watch' &&
      existsSync(resolve(root, clean)) &&
      !clean.includes('.config.'))
  )
}

/**
 * Flags whose next argv token is the flag's value. That token can look like a
 * test file (`--exclude test/b.test.ts`) without the user naming a file filter.
 * Only used when Vitest's own parser cannot read the command line.
 */
const SELECTION_VALUE_FLAGS = new Set([
  '--exclude',
  '--project',
  '--related',
  '--tagsFilter',
  '--testNamePattern',
  '-t',
])

/**
 * The positional filters of a Vitest command line, read with Vitest's own
 * parser so that every flag's value (`--outputFile report.json`) is skipped
 * as Vitest skips it. Null when the parser rejects the command line.
 */
function vitestCliFilters(argv: readonly string[]): string[] | null {
  if (cliParser === null) return null
  try {
    return cliParser(['vitest', ...argv.slice(2)]).filter
  } catch {
    return null
  }
}

type CliParser = (argv: string[]) => { filter: string[] }
let cliParser: CliParser | null = null

/**
 * Loads Vitest's command-line parser for `hasCliFileFilter`. It is loaded on
 * demand because `vitest` is an optional peer: importing the plugin must not
 * require it. Without the parser, filters are guessed from known flags.
 */
export async function loadVitestCliParser(): Promise<void> {
  if (cliParser !== null) return
  try {
    const { parseCLI } = await import('vitest/node')
    cliParser = (argv) => parseCLI(argv)
  } catch {
    cliParser = null
  }
}

/** The positional arguments a flag does not consume, for an unparsable command line. */
function guessedCliFilters(argv: readonly string[]): string[] {
  const args = argv.slice(2)
  if (args[0] === 'related') return []
  return args.filter((argument, index) => {
    if (argument.startsWith('-')) return false
    const previous = args[index - 1]
    return (
      previous === undefined ||
      !(OPTION_VALUES.has(previous) || SELECTION_VALUE_FLAGS.has(previous))
    )
  })
}

/** Whether the process is the Vitest command line, not a script that starts Vitest. */
function isVitestCli(argv: readonly string[]): boolean {
  const name = argv[1]?.replaceAll('\\', '/').split('/').pop()
  return name === 'vitest' || name === 'vitest.mjs' || name === 'vitest.js'
}

/**
 * True when the command line names test files or directories to run. Vitest
 * matches every positional filter as a substring of test file paths, so on its
 * own command line any filter counts. Another program's arguments count only
 * when they name a test file or an existing path.
 */
export function hasCliFileFilter(
  root: string,
  argv: readonly string[],
): boolean {
  const filters = vitestCliFilters(argv)
  if (filters !== null && isVitestCli(argv)) return filters.length > 0
  return (filters ?? guessedCliFilters(argv)).some((filter) =>
    isCliFileArgument(root, filter),
  )
}

/** The Vitest selection options that make tiacore step aside. */
export interface NativeSelection {
  changed?: boolean | string
  cliExclude?: string[]
  filters?: string[]
  project?: string[]
  related?: string[]
  tagsFilter?: string[]
  testNamePattern?: RegExp
}

export function nativeSelectionLabels(
  root: string,
  config: NativeSelection,
  argv: readonly string[] = process.argv,
): string[] {
  const labels: string[] = []
  if ((config.cliExclude?.length ?? 0) > 0) labels.push('--exclude')
  if ((config.filters?.length ?? 0) > 0 || hasCliFileFilter(root, argv))
    labels.push('file filters')
  if (config.testNamePattern !== undefined) labels.push('-t')
  if (config.changed) labels.push('--changed')
  if ((config.related?.length ?? 0) > 0) labels.push('--related')
  if ((config.project?.length ?? 0) > 0) labels.push('--project')
  if ((config.tagsFilter?.length ?? 0) > 0) labels.push('--tagsFilter')
  return labels
}

/** True when the user asked Vitest to select tests itself; tiacore then runs everything it is given. */
export function hasNativeSelection(
  root: string,
  config: NativeSelection,
  argv: readonly string[] = process.argv,
): boolean {
  return (
    Boolean(config.changed) ||
    (config.cliExclude?.length ?? 0) > 0 ||
    (config.filters?.length ?? 0) > 0 ||
    (config.project?.length ?? 0) > 0 ||
    (config.related?.length ?? 0) > 0 ||
    (config.tagsFilter?.length ?? 0) > 0 ||
    config.testNamePattern !== undefined ||
    hasCliFileFilter(root, argv)
  )
}

export function bypassNotice(
  watch: boolean,
  labels: readonly string[],
): string {
  const selection =
    labels.length === 0 ? null : `native selection (${labels.join(', ')})`
  const cause =
    watch && selection !== null
      ? `watch mode and ${selection}`
      : watch
        ? 'watch mode'
        : (selection ?? 'native selection')
  return `tiacore: bypassed, ${cause} in use; graph not updated`
}
