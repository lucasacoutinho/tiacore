import { existsSync, globSync, readFileSync, rmSync, statSync } from 'node:fs'
import { relative, resolve } from 'node:path'

import coverageLibrary from 'istanbul-lib-coverage'
import { createInstrumenter } from 'istanbul-lib-instrument'
import reportLibrary from 'istanbul-lib-report'
import reports from 'istanbul-reports'
import type { ReportBase } from 'istanbul-lib-report'

import type {
  TiaCoverageMap,
  TiaCoverageOptions,
  TiaCoverageRuntime,
} from '../../core/coverage.ts'
import type { TiaRuntimeGraph } from '../../core/runtime.ts'
import {
  evaluateCoverageThresholds,
  globMatcher,
  mergeCoverage,
} from '../../native/engine.ts'
import { errorMessage } from '../../native/errors.ts'
import { slash } from '../../native/paths.ts'
import { coverageRuntime, normalizeCoverage } from './coverage-options.ts'

const reportRegistry: object = reports
const createReporter: (
  name: string,
  options: Record<string, unknown>,
) => ReportBase = Reflect.get(reportRegistry, 'create')

export function sourceInstrumenter(raw = false) {
  return createInstrumenter({
    coverageVariable: '__coverage__',
    esModules: true,
    ...(raw ? { parserPlugins: ['typescript', 'jsx'] } : {}),
    produceSourceMap: true,
  })
}

export function renderCoverageReports(
  graph: TiaRuntimeGraph,
  root: string,
  options: TiaCoverageRuntime,
) {
  const coverageMap = coverageLibrary.createCoverageMap(
    mergeCoverage({ graph, root }),
  )
  const { warnings } = selectCoverage(coverageMap, root, options)
  const context = reportLibrary.createContext({
    coverageMap,
    dir: options.reportsDirectory,
    sourceFinder: (file) => readFileSync(file, 'utf8'),
    watermarks: options.watermarks,
  })
  for (const reporter of options.reporters) {
    createReporter(reporter.name, {
      projectRoot: root,
      skipFull: options.skipFull,
      ...reporter.options,
    }).execute(context)
  }
  const { autoUpdate: _autoUpdate, ...thresholds } = options.thresholds ?? {}
  return {
    files: coverageMap.files().length,
    thresholdFailures:
      options.thresholds === null
        ? []
        : evaluateCoverageThresholds({
            coverage: coverageMap.toJSON() as TiaCoverageMap,
            root,
            thresholds,
          }),
    warnings,
  }
}

export function selectCoverage(
  coverageMap: ReturnType<typeof coverageLibrary.createCoverageMap>,
  root: string,
  options: TiaCoverageRuntime,
) {
  const includes = globMatcher(options.include ?? [], true)
  const excludes = globMatcher(options.exclude, true)
  const matches = (matcher: (file: string) => boolean, path: string) =>
    matcher(slash(path)) || matcher(slash(relative(root, path)))
  const selected = (file: string) =>
    existsSync(file) &&
    (options.include === null || matches(includes, file)) &&
    !matches(excludes, file)
  coverageMap.filter(selected)
  const warnings: string[] = []
  if (options.include !== null) {
    const exclude = (name: string) => excludes(slash(name))
    const seen = new Set<string>()
    for (const pattern of options.include) {
      for (const name of globSync(pattern, { cwd: root, exclude })) {
        const file = resolve(root, name)
        if (
          seen.has(file) ||
          coverageMap.data[file] !== undefined ||
          !selected(file) ||
          !statSync(file, { throwIfNoEntry: false })?.isFile()
        )
          continue
        seen.add(file)
        try {
          const instrumenter = sourceInstrumenter(true)
          instrumenter.instrumentSync(readFileSync(file, 'utf8'), file)
          coverageMap.addFileCoverage(instrumenter.lastFileCoverage())
        } catch (error) {
          warnings.push(
            `TIA coverage could not include ${slash(file)}: ${errorMessage(error)}`,
          )
        }
      }
    }
  }

  return { coverage: coverageMap, warnings }
}

export function writeCoverageReports(
  graph: TiaRuntimeGraph,
  root: string,
  options: TiaCoverageRuntime,
) {
  try {
    return renderCoverageReports(graph, root, options)
  } catch (cause) {
    throw Object.assign(new Error(errorMessage(cause), { cause }), {
      _tag: 'TiaIo',
    })
  }
}

export function coverageReport(
  root: string,
  requested: boolean | TiaCoverageOptions | undefined,
  log: boolean,
) {
  if (!requested) return undefined
  const options = coverageRuntime(root, normalizeCoverage(requested), null)
  if (options.clean)
    rmSync(options.reportsDirectory, { force: true, recursive: true })
  return (graph: TiaRuntimeGraph) => {
    if (
      !options.reportOnFailure &&
      Object.values(graph.results).some((result) => result.state === 'failed')
    )
      return null
    const report = writeCoverageReports(graph, root, options)
    if (log) {
      for (const warning of report.warnings) console.warn(warning)
      for (const failure of report.thresholdFailures)
        console.error(failure.message)
    }
    if (report.thresholdFailures.length > 0) process.exitCode = 1
    return options.reportsDirectory
  }
}
