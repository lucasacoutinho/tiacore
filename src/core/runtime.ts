// Runtime graph of the runner adapters (Vitest, Node, Bun, Playwright and the
// generic adapter).

/** The runtime graph layout; a graph of another version is rebuilt. */
export const GRAPH_SCHEMA_VERSION = 6

export type CachedTestState = 'passed' | 'failed' | 'skipped'

export interface CachedTestResult {
  duration?: number
  file: string
  fullName: string
  id: string
  state: CachedTestState
}

export interface Baseline {
  sha: string
  source?: 'filesystem' | 'git'
  workingTree: Record<string, string>
}

interface CoveragePosition {
  column: number
  line: number
}

interface CoverageRange {
  end: CoveragePosition
  start: CoveragePosition
}

/**
 * Static maps and zeroed counters of one instrumented file: Istanbul's
 * `FileCoverageData` without `path`, written out so the public declarations
 * need no Istanbul types.
 */
export interface TiaCoverageTemplate {
  b: Record<string, number[]>
  branchMap: Record<
    string,
    {
      line: number
      loc: CoverageRange
      locations: CoverageRange[]
      type: string
    }
  >
  f: Record<string, number>
  fnMap: Record<
    string,
    { decl: CoverageRange; line: number; loc: CoverageRange; name: string }
  >
  s: Record<string, number>
  statementMap: Record<string, CoverageRange>
}

/**
 * Counters one test or collection window advanced in one file. Only nonzero
 * statement and function counters appear; a branch appears with all of its
 * paths when any path advanced. `map` names the file's entry in the graph's
 * `coverageMaps` table.
 */
export interface TiaCoverageHits {
  b: Record<string, number[]>
  f: Record<string, number>
  map: string
  s: Record<string, number>
}

/** Project-relative file paths mapped to the counters they advanced. */
export type TiaCoverageRecord = Record<string, TiaCoverageHits>

export interface TiaRuntimeGraphPartition {
  group?: string
  index: number
  total: number
}

export interface TiaTestEdge {
  file: string
  files: string[]
}

export interface TiaRuntimeGraph {
  baseline: Baseline
  collectionCoverage: Record<string, TiaCoverageRecord>
  /**
   * Per test file, the files its module load and hooks touched outside every
   * test body. Every test edge of the file contains them.
   */
  collectionFiles: Record<string, string[]>
  complete: boolean
  coverageComplete: boolean
  /** Static Istanbul maps keyed by the digest that coverage records name. */
  coverageMaps: Record<string, TiaCoverageTemplate>
  edges: Record<string, string[]>
  fingerprint: string
  partition?: TiaRuntimeGraphPartition
  results: Record<string, CachedTestResult>
  schema: number
  testCoverage: Record<string, TiaCoverageRecord>
  testEdges: Record<string, TiaTestEdge>
  updatedAt: string
}

/** The graph's header fields: everything that is not a keyed record table. */
type GraphHeader =
  | 'baseline'
  | 'complete'
  | 'coverageComplete'
  | 'fingerprint'
  | 'partition'
  | 'schema'
  | 'updatedAt'

/** The keys of the graph's record tables. */
export type RecordFamily = Exclude<keyof TiaRuntimeGraph, GraphHeader>

const FAMILIES = [
  'collectionCoverage',
  'collectionFiles',
  'coverageMaps',
  'edges',
  'results',
  'testCoverage',
  'testEdges',
] as const satisfies readonly RecordFamily[]

/**
 * Every record table of a graph, in the order the store writes them. A field
 * added to `TiaRuntimeGraph` is a record family unless `GraphHeader` names it,
 * and a family missing from this list fails to compile here.
 */
export const RECORD_FAMILIES: [
  Exclude<RecordFamily, (typeof FAMILIES)[number]>,
] extends [never]
  ? typeof FAMILIES
  : { unlistedFamily: Exclude<RecordFamily, (typeof FAMILIES)[number]> } =
  FAMILIES

/** The record families whose values are coverage records. */
export const COVERAGE_FAMILIES = [
  'collectionCoverage',
  'testCoverage',
] as const satisfies readonly RecordFamily[]

export type CoverageFamily = (typeof COVERAGE_FAMILIES)[number]

export type RunMode = 'record' | 'replay'

export interface RunPlanBaseline {
  artifactId?: Array<number | string> | number | string
  origin: 'artifact' | 'local' | 'none'
  provider?: string
  reason: string
  sha: string | null
  source: Baseline['source'] | null
}

export interface RunPlanRunDecision {
  reasons: string[]
  target: 'run'
}

export interface RunPlanTestCaseDecision {
  file: string
  id: string
  reasons: string[]
  target: 'test-case'
}

export interface RunPlanTestFileDecision {
  file: string
  reasons: string[]
  target: 'test-file'
}

export type RunPlanDecision =
  | RunPlanRunDecision
  | RunPlanTestCaseDecision
  | RunPlanTestFileDecision

export interface RunPlan {
  affectedTestIds: string[]
  affectedTests: string[]
  baseline: RunPlanBaseline
  changedFiles: string[]
  decisions: RunPlanDecision[]
  graph: TiaRuntimeGraph | null
  mode: RunMode
  reason: string
  replayedTests: number
  wholeTestFiles: string[]
}

export interface RuntimePlanOptions {
  fresh: boolean
  ignoreChanges: string[]
  onUnknownChange: 'full' | 'ignore'
}
