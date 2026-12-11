import type { RunPlan } from '../core/runtime.ts'
import { asyncNativeFunction, binding, nativeFunction } from './binding.ts'
import { fromNative } from './errors.ts'

export const globMatch = nativeFunction((addon) => addon.globMatch)
export const normalizedConcurrency = nativeFunction(
  (addon) => addon.normalizedConcurrency,
)
export const fingerprintProject = nativeFunction(
  (addon) => addon.fingerprintProject,
)
export const captureBaseline = nativeFunction((addon) => addon.captureBaseline)
export const changedSince = nativeFunction((addon) => addon.changedSince)
export const currentGitSha = nativeFunction((addon) => addon.currentGitSha)
export const isGitAncestor = nativeFunction((addon) => addon.isGitAncestor)
export const planRuntime = nativeFunction((addon) => addon.planRuntime)
export const scheduleSuites = nativeFunction((addon) => addon.scheduleSuites)
export const builtinFrameworkFingerprint = nativeFunction(
  (addon) => addon.builtinFrameworkFingerprint,
)
export const discoverFrameworkEdges = nativeFunction(
  (addon) => addon.discoverFrameworkEdges,
)
export const mergeCoverage = nativeFunction((addon) => addon.mergeCoverage)
export const evaluateCoverageThresholds = nativeFunction(
  (addon) => addon.evaluateCoverageThresholds,
)
export const buildVerificationSnapshot = nativeFunction(
  (addon) => addon.buildVerificationSnapshot,
)
export const parseBunJunit = nativeFunction((addon) => addon.parseBunJunit)
export const parseBunLcov = nativeFunction((addon) => addon.parseBunLcov)
export const extractJsImports = nativeFunction(
  (addon) => addon.extractJsImports,
)
export const resolveSourceMap = nativeFunction(
  (addon) => addon.resolveSourceMap,
)
export const resolveSourceMapAsync = asyncNativeFunction(
  (addon) => addon.resolveSourceMapAsync,
)

export function globMatcher(
  patterns: readonly string[],
): (path: string) => boolean {
  if (patterns.length === 0) return () => false
  const matcher = fromNative(() => new (binding().NativeGlobMatcher)(patterns))
  return (path) => fromNative(() => matcher.matches(path))
}

export function formatRunPlanDetails(
  plan: RunPlan,
  maximumDecisions = 20,
): string[] {
  const maximum =
    maximumDecisions < 0
      ? Math.max(0, plan.decisions.length + Math.trunc(maximumDecisions))
      : Math.min(plan.decisions.length, Math.trunc(maximumDecisions) || 0)
  return fromNative(() => binding().explainPlan(plan, maximum)).split('\n')
}

export const repositoryTop = nativeFunction((addon) => addon.repositoryTop)
export const replayedResults = nativeFunction((addon) => addon.replayedResults)
export const missingSelectionMessage = nativeFunction(
  (addon) => addon.missingSelectionMessage,
)
export const importedFilesFingerprint = nativeFunction(
  (addon) => addon.importedFilesFingerprint,
)

export function createImportMemo() {
  return fromNative(() => new (binding().NativeImportMemo)())
}
