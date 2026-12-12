import type {
  ArchiveFile,
  RetentionPolicy,
} from '../core/artifact-retention.ts'
import type {
  TiaArtifactAttestationV1,
  TiaArtifactCandidate,
  TiaArtifactClaimV1,
  TiaArtifactManifestV1,
  TiaArtifactProviderContext,
  TiaArtifactPublisherOptions,
  TiaArtifactPublishReceipt,
  TiaArtifactRetentionOptions,
  TiaArtifactSinkInput,
  TiaArtifactSinkResult,
  TiaArtifactSource,
  TiaArtifactTrustPolicy,
  TiaFilesystemArtifactSinkOptions,
} from '../core/artifacts.ts'
import type {
  TiaAdapterCertification,
  TiaAdapterCertificationReceipt,
  TiaAdapterScenarioDefinition,
  TiaExecutableCertificationOptions,
} from '../core/conformance.ts'
import type { TiaCoreOptions, TiaObservation } from '../core/core-options.ts'
import type { TiaCoverageMap, TiaCoverageThresholds } from '../core/coverage.ts'
import type {
  TiaFrameworkEdgeContext,
  TiaFrameworkOptions,
} from '../core/framework.ts'
import type { NormalizedPath } from '../core/path.ts'
import type {
  TiaArtifactEnvelope,
  TiaImpactGraph,
  TiaImpactPlan,
  TiaSuiteDescriptor,
} from '../core/protocol.ts'
import type {
  Baseline,
  CachedTestResult,
  RunPlan,
  TiaCoverageRecord,
  TiaCoverageHits,
  TiaCoverageTemplate,
  TiaRuntimeGraph,
  TiaRuntimeGraphPartition,
  TiaTestEdge,
} from '../core/runtime.ts'
import type {
  FullCause,
  GroupReason,
  ItemReason,
  SelectionProblem,
} from '../core/select.ts'
import type {
  SuitePhaseOutcomes,
  Verdict,
  VerdictInput,
} from '../core/verdict.ts'
import type {
  TiaPhaseSnapshot,
  TiaVerificationOptions,
  TiaVerificationReceipt,
  TiaVerificationPhase,
  TiaSuiteOutcome,
} from '../core/verification.ts'
import type {
  TiaWorkspaceOptions,
  TiaWorkspaceResult,
} from '../core/workspace.ts'
export interface TiaArtifactTrustResult {
  keyId?: string
  reason: string
  trusted: boolean
}

export interface CliResult {
  exitCode: number
  silentFailure?: true
  stdout: string
  stderr: string
}

export interface CliOptions {
  capture?: boolean
  cwd?: string
  env?: Record<string, string | null>
  inheritStdio?: boolean
  stdin?: string
}

export interface NativeVerificationOptions extends Omit<
  TiaVerificationOptions,
  'environment'
> {
  environment?: Record<string, string | null>
}

export interface FinishedSpan {
  attributes: Record<string, unknown>
  durationMs: number
  errorMessage?: string
  name: string
  parentSpanId?: string | null
  spanId: string
  startUnixNanos: string
  status: 'failure' | 'interrupted' | 'success'
  traceId: string
}

export interface SpanSummary {
  clients: number
  connections: number
  ended: number
  errors: number
  failed: {
    client: number
    durationMs: number
    name: string
    message: string
  }[]
  metrics: {
    attributes: string
    client: number
    kind: string
    name: string
    value: string
  }[]
  names: {
    count: number
    errors: number
    maxMs: number
    name: string
    totalMs: number
  }[]
  open: number
  slowest: {
    client: number
    durationMs: number
    name: string
    status: FinishedSpan['status']
  }[]
  started: number
}

export interface ObserverOptions {
  crashDirectory?: string
  devtools?: string
  metricsFile?: string
  otlpHeaders?: Record<string, string>
  otlpUrl?: string
  traceFile?: string
}

export interface NativeDevtoolsServer {
  url(): string
  snapshot(): FinishedSpan[]
  metricsText(): string
  close(): void
}

export interface NativeObserver {
  recordSpan(span: FinishedSpan): void
  recordRun(
    outcome: 'defect' | 'failure' | 'interrupted' | 'success',
    durationMs: number,
    heapUsedBytes?: number,
  ): void
  snapshot(): FinishedSpan[]
  summary(): SpanSummary
  metricsText(): string
  flush(): void
  startDevtools(port?: number): NativeDevtoolsServer
}

type BuiltinSource = Exclude<TiaArtifactSource, { load: unknown }>
export type Sources = readonly (
  | BuiltinSource
  | { callbackIndex: number; name: string }
  | { name?: string; candidates: readonly TiaArtifactCandidate[] }
)[]
export interface NativeRestoreInput {
  cacheDir: string
  coverageRequested?: boolean
  fingerprint: string
  log?: boolean
  root?: string
  runner?: string
  sources?: Sources
  candidates?: readonly TiaArtifactCandidate[]
  trust?: TiaArtifactTrustPolicy
}
type ProviderCallback = (request: {
  index: number
  context: TiaArtifactProviderContext
}) => Promise<readonly TiaArtifactCandidate[]>
type SinkCallback = (
  payload: [body: Buffer, input: Omit<TiaArtifactSinkInput, 'body'>],
) => Promise<TiaArtifactSinkResult>
type WorkspaceCallback = (id: string) => Promise<{ success: boolean }>

export interface RuntimeEnvironment {
  arch?: string
  platform?: string
  nodeVersion: string
  bunVersion?: string
  pluginVersion?: string
}

export interface NativeCoreOptions extends Omit<
  TiaCoreOptions,
  'artifacts' | 'coverage' | 'framework' | 'replayAdapters'
> {
  artifacts?: Sources
  coverageRequested?: boolean
  env?: Record<string, string>
  extraFiles?: readonly string[]
  frameworkFingerprint?: string
  ignoredPrefixes?: readonly string[]
  partition?: TiaRuntimeGraphPartition
  projectCache?: boolean
  runtime?: RuntimeEnvironment
  verificationRunner?: string
}

export interface RunObservations {
  collectionCoverage?: Record<string, TiaCoverageRecord>
  collectionFiles?: Record<string, string[]>
  coverageMaps?: Record<string, TiaCoverageTemplate>
  executedFiles?: readonly string[]
  fallbackEdges?: Record<string, string[]>
  fullyExecutedFiles?: readonly string[]
  presentFiles?: readonly string[]
  results?: Record<string, CachedTestResult>
  testCoverage?: Record<string, TiaCoverageRecord>
  testEdges?: Record<string, TiaTestEdge>
}

export interface RecordInput extends RunObservations {
  complete?: boolean
  coverageComplete?: boolean
  executedTestIds?: readonly string[]
  success: boolean
}

export type CommitOutcome =
  | { status: 'committed'; graph: TiaRuntimeGraph }
  | { status: 'skipped'; reason: string }

export interface NativeCore {
  readonly cacheDir: string
  readonly root: string
  readonly plan: RunPlan
  readonly planJson: string
  readonly planHeaderJson: string
  readonly planGraphJson: string | null
  readonly partition: TiaRuntimeGraphPartition | null
  prepare(): RunPlan
  prepareAsync(sources?: Sources, callback?: ProviderCallback): Promise<void>
  record(input: RecordInput): CommitOutcome
  commit(
    observations: readonly TiaObservation[],
    wholeTestFiles: readonly string[],
  ): TiaRuntimeGraph | null
  commitOutcome(
    observations: readonly TiaObservation[],
    wholeTestFiles: readonly string[],
  ): CommitOutcome
  explain(maximumDecisions?: number): string
  replayedResults(): CachedTestResult[]
}

export type NativeFrameworkOptions = Omit<TiaFrameworkOptions, 'adapters'>
export interface SourceMapInput {
  root: string
  scriptUrl: string
  script?: string
  ranges?: readonly { count: number; startOffset: number; endOffset: number }[]
  sources?: Readonly<Record<string, string>>
}

export interface BunCase extends CachedTestResult {
  describes?: string[]
  line: number
}

export interface StoredGraph {
  graph: TiaRuntimeGraph | null
  digest: string | null
}
export interface GraphCommit {
  expected: TiaRuntimeGraph | null
  expectedDigest: string | null
  graph: TiaRuntimeGraph
  lockTimeoutMs?: number
  staleLockMs?: number
}
export interface GraphHeader {
  baseline: Baseline
  complete: boolean
  coverageComplete: boolean
  fingerprint: string
  partition?: TiaRuntimeGraphPartition
  updatedAt: string
}

export interface NativeWorkspaceOptions extends Omit<
  TiaWorkspaceOptions,
  'lanes'
> {
  lanes: (Omit<
    TiaWorkspaceOptions['lanes'][number],
    'runner' | 'environment'
  > & {
    command: string
    environment?: Record<string, string | null>
  })[]
}

export interface CoverageWindow {
  apply(
    event:
      | { kind: 'gap' | 'leftover'; after: readonly number[] }
      | { kind: 'body'; id: number; after: readonly number[] },
  ): void
  boundary(): number[]
  collection(): number[]
  tests(): { id: number; counters: number[] }[]
}

type NativeSelection =
  | { _tag: 'Full'; cause: FullCause }
  | {
      _tag: 'Only'
      groups: string[]
      items: string[]
      groupReasons: Record<string, GroupReason[]>
      itemReasons: Record<string, ItemReason[]>
    }

export interface NativeBinding {
  NativeCoverageWindow: new (start: readonly number[]) => CoverageWindow
  normalizePath(value: string): NormalizedPath
  isSafeRelativePath(value: string): boolean
  isSafeRunner(value: string): boolean
  cmpUtf16(left: string, right: string): number
  select(
    problem: Omit<SelectionProblem, 'known' | 'structural'> & {
      known: readonly string[]
      structural: Record<string, string>
    },
  ): NativeSelection
  selectJson(problem: string): string
  findSuiteCycle(
    suites: readonly Pick<TiaSuiteDescriptor, 'id' | 'dependsOn'>[],
  ): string | null
  computeVerdict(input: VerdictInput): Verdict
  suiteOutcomesEqual(
    selective: SuitePhaseOutcomes,
    full: SuitePhaseOutcomes,
  ): boolean
  archiveKey(sha256: string): string
  isArchiveKey(name: string): boolean
  retentionProblem(
    retention?: TiaArtifactRetentionOptions | false,
  ): string | null
  resolveRetention(
    retention?: TiaArtifactRetentionOptions | false,
  ): RetentionPolicy | null
  pruneCandidates<T extends ArchiveFile>(
    archives: readonly T[],
    policy: RetentionPolicy,
    nowMs: number,
    protectedKeys: readonly string[],
  ): T[]
  gateDenial(
    fresh: boolean,
    hasBaseline: boolean,
    complete: boolean,
    coverageRequested: boolean,
    coverageComplete: boolean,
    fingerprintMatch: boolean,
    environmentMatch: boolean,
    changesAvailable: boolean,
  ): number
  artifactPublishable(complete: boolean, partition: boolean): boolean
  artifactPromotable(
    requireCoverage: boolean,
    complete: boolean,
    partition: boolean,
    coverageComplete: boolean,
  ): boolean
  replayable(
    state: number,
    selectedItem: boolean,
    selectedGroup: boolean,
  ): boolean
  mustRun(state: number, selectedItem: boolean, selectedGroup: boolean): boolean
  counterDelta(previous: number, next: number): number
  archiveEntryAllowed(
    listed: number,
    maxEntries: number,
    compressed: number,
    declared: number,
    entryLimit: number,
    usedExpanded: number,
    maxExpanded: number,
    ratioFloor: number,
    maxRatio: number,
  ): boolean

  parseImpactGraph(value: unknown): TiaImpactGraph
  parseImpactGraphJson(json: string): string
  decodeImpactGraphForPlan(value: unknown): TiaImpactGraph
  parseArtifactEnvelope(value: unknown): TiaArtifactEnvelope
  canonicalGraph(graph: TiaImpactGraph): TiaImpactGraph
  canonicalJsonString(value: unknown): string
  sha256Hex(data: Buffer): string
  isRuntimeGraphJson(json: string): boolean
  parseArtifactAttestation(value: unknown): TiaArtifactAttestationV1 | null
  parseArtifactManifest(value: unknown): TiaArtifactManifestV1 | null
  attestationPayload(
    unsigned: Omit<TiaArtifactAttestationV1, 'signature'>,
  ): string
  protocolConstants(): {
    VERSION: string
    GRAPH_SCHEMA_VERSION: number
    TIA_PROTOCOL_VERSION: number
    TIA_ARTIFACT_ATTESTATION_VERSION: number
    TIA_ARTIFACT_MANIFEST_VERSION: number
    TIA_VERIFICATION_SNAPSHOT_VERSION: number
    TIA_VERIFICATION_RECEIPT_VERSION: number
    TIA_ADAPTER_CONFORMANCE_VERSION: number
    TIA_PROTOCOL_LIMITS: Record<string, number>
  }

  readRuntimeGraph(cacheDir: string): string
  readRuntimeGraphAsync(cacheDir: string): Promise<string>
  commitRuntimeGraph(cacheDir: string, commit: string): string
  purgeRuntimeGraph(cacheDir: string): void
  commitRuntimeGraphAsync(cacheDir: string, commit: string): Promise<string>
  graphGeneration(graph: TiaRuntimeGraph): string
  mergeConcurrentGraphs(
    expected: TiaRuntimeGraph | null,
    current: TiaRuntimeGraph,
    proposed: TiaRuntimeGraph,
  ): TiaRuntimeGraph | null
  mergePartitionedFragments(
    fragments: readonly TiaRuntimeGraph[],
  ): { graph: TiaRuntimeGraph; used: number[] } | null
  partitionGroup(
    baseline: Baseline | null,
    fingerprint: string,
    total: number,
    requested?: string,
  ): string
  partitionCacheDir(
    cacheDir: string,
    partition: TiaRuntimeGraphPartition,
  ): string
  aggregateLocalPartitions(
    cacheDir: string,
    partition: TiaRuntimeGraphPartition,
  ): TiaRuntimeGraph | null
  updateRuntimeGraph(inputJson: string): string
  emptyRuntimeGraph(): TiaRuntimeGraph

  readArtifactArchive(
    archive: Buffer,
    runner?: string,
  ): {
    graph: TiaRuntimeGraph
    graphSha256: string
    attestation?: TiaArtifactAttestationV1
  } | null
  readArchiveAttestation(archive: Buffer): TiaArtifactAttestationV1 | null
  writeArtifactArchive(
    entries: readonly { name: string; data: Buffer }[],
  ): Buffer
  portableGraphBytes(graph: TiaRuntimeGraph, maxBytes?: number): Buffer
  parseArtifactGraph(text: string): TiaRuntimeGraph | null
  createArtifactAttestation(
    claim: TiaArtifactClaimV1,
    keyId: string,
    privateKey: string,
  ): TiaArtifactAttestationV1
  verifyArtifactAttestation(input: {
    attestation: unknown
    graph: TiaRuntimeGraph
    graphSha256?: string
    invalidNow?: boolean
    nonFiniteMaxAge?: 'NaN' | 'Infinity' | '-Infinity'
    nowMs?: number
    policy?: TiaArtifactTrustPolicy
    runner?: string
  }): TiaArtifactTrustResult
  validatePublisher(options: Omit<TiaArtifactPublisherOptions, 'sink'>): void
  publishGraph(
    options: Omit<TiaArtifactPublisherOptions, 'sink'>,
    promoted: boolean,
  ): TiaArtifactPublishReceipt
  publishGraphAsync(
    options: Omit<TiaArtifactPublisherOptions, 'sink'>,
    promoted: boolean,
    nowMs: number,
    name?: string,
    callback?: SinkCallback,
  ): Promise<TiaArtifactPublishReceipt>
  putFilesystemArtifact(
    options: TiaFilesystemArtifactSinkOptions,
    root: string,
    body: Buffer,
    key: string,
    contentType: string,
    sha256: string,
  ): Promise<TiaArtifactSinkResult>
  restoreGraphFromSources(
    input: NativeRestoreInput,
  ): import('./restore-types.ts').RestoreArtifactResult
  restoreGraphFromSourcesAsync(
    input: NativeRestoreInput,
    callback?: ProviderCallback,
  ): Promise<import('./restore-types.ts').RestoreArtifactResult>

  NativeTiaCore: new (options: NativeCoreOptions) => NativeCore
  NativeGlobMatcher: new (
    patterns: readonly string[],
    contains?: boolean,
  ) => {
    matches(path: string): boolean
  }
  repositoryTop(root: string): string | null
  replayedResults(plan: RunPlan): CachedTestResult[]
  missingSelectionMessage(missing: readonly string[]): string
  importedFilesFingerprint(entry: string, root: string): string
  NativeImportMemo: new () => {
    projectFiles(entry: string, root: string): string[]
  }
  globMatch(pattern: string, path: string): boolean
  trackedFile(
    root: string,
    path: string,
    repositoryRoot?: string,
  ): string | null
  projectRelative(root: string, path: string): string | null
  resolveCacheDir(root: string, path: string): string
  normalizedConcurrency(value?: number): number
  hashFile(path: string): string
  fingerprintRuntime(bunVersion?: string): string
  fingerprintProject(input: {
    root: string
    options?: Pick<
      NativeCoreOptions,
      | 'exclude'
      | 'frameworkFingerprint'
      | 'ignoreChanges'
      | 'include'
      | 'onUnknownChange'
    >
    extraFiles?: readonly string[]
    environment?: RuntimeEnvironment
  }): string
  captureBaseline(
    root: string,
    ignoredPrefixes: readonly string[],
  ): Baseline | null
  changedSince(
    root: string,
    baseline: Baseline,
    ignoredPrefixes: readonly string[],
  ): string[] | null
  currentGitSha(root: string): string | null
  isGitAncestor(root: string, ancestor: string, head: string): boolean
  planRuntime(input: {
    fingerprint: string
    root?: string
    baseline?: RunPlan['baseline']
    coverageRequested?: boolean
    environmentMatches?: boolean
    graph?: TiaRuntimeGraph | null
    testFiles?: readonly string[]
    options?: Pick<
      NativeCoreOptions,
      'fresh' | 'ignoreChanges' | 'onUnknownChange'
    >
    changes?: readonly string[]
    existingFiles?: readonly string[]
  }): RunPlan
  planProtocol(inputJson: string): TiaImpactPlan
  normalizeProtocolPath(value: string): string
  normalizeProtocolPaths(values: readonly string[]): string[]
  mergeImpactGraphs(graphs: readonly TiaImpactGraph[]): TiaImpactGraph
  explainPlan(plan: RunPlan, maximumDecisions?: number): string
  executeSuites(
    input: { suites: readonly TiaSuiteDescriptor[]; maxConcurrency: number },
    run: (id: string) => Promise<number>,
  ): Promise<{ suiteId: string; status: number }[]>
  scheduleSuites(input: {
    suites: readonly TiaSuiteDescriptor[]
    maxConcurrency?: number
  }): string[][]
  builtinFrameworkFingerprint(options: NativeFrameworkOptions): string
  NativeFrameworkEdges: new (options: NativeFrameworkOptions) => {
    resolve(context: TiaFrameworkEdgeContext): {
      complete: boolean
      files: string[]
    }
    resolveAdapter(name: string, context: TiaFrameworkEdgeContext): string[]
  }
  tablesFromSql(source: string): string[]
  matchingFrameworkFiles(root: string, patterns: readonly string[]): string[]
  discoverFrameworkEdges(
    input: TiaFrameworkEdgeContext & { options: NativeFrameworkOptions },
  ): {
    complete: boolean
    files: string[]
  }
  mergeCoverage(
    input: { root: string } & (
      | { graph: TiaRuntimeGraph }
      | {
          coverageMaps: Record<string, TiaCoverageTemplate>
          records: readonly TiaCoverageRecord[]
        }
    ),
  ): TiaCoverageMap
  compactFileCoverage(file: TiaCoverageTemplate): {
    hits: TiaCoverageHits
    template: TiaCoverageTemplate
  }
  evaluateCoverageThresholds(input: {
    coverage: TiaCoverageMap
    root: string
    thresholds: TiaCoverageThresholds | null
  }): { message: string }[]
  buildVerificationSnapshot(
    input: {
      executedTestIds: readonly string[]
      generatedAt?: string
      phase: TiaVerificationPhase
      runner: string
      success: boolean
    } & (
      | { graph: TiaRuntimeGraph; plan: RunPlan; kind?: 'runtime' }
      | {
          graph: TiaImpactGraph
          plan: TiaImpactPlan
          kind: 'protocol'
          suiteOutcomes: Record<string, TiaSuiteOutcome>
        }
    ),
  ): TiaPhaseSnapshot
  parseBunJunit(xml: string, root?: string): BunCase[]
  parseBunLcov(lcov: string, root?: string): string[]
  extractJsImports(source: string): string[]
  resolveSourceMap(input: SourceMapInput): string[]
  resolveSourceMapAsync(input: SourceMapInput): Promise<string[]>

  compareVerificationSnapshots(input: {
    selective: TiaPhaseSnapshot
    full: TiaPhaseSnapshot
  }): TiaVerificationReceipt
  readVerificationSnapshot(path: string): TiaPhaseSnapshot
  validateVerification(options: NativeVerificationOptions): void
  runVerification(options: NativeVerificationOptions): TiaVerificationReceipt
  runVerificationAsync(
    options: NativeVerificationOptions,
  ): Promise<TiaVerificationReceipt>
  formatVerificationReceipt(receipt: TiaVerificationReceipt): string
  loadConformanceScenarios(path?: string): TiaAdapterScenarioDefinition[]
  certifyAdapter(
    options: TiaExecutableCertificationOptions,
  ): TiaAdapterCertificationReceipt
  certifyAdapterAsync(
    options: TiaExecutableCertificationOptions,
    requireProtocolOutput?: boolean,
  ): Promise<TiaAdapterCertificationReceipt>
  parseCertificationReceipt(value: unknown): TiaAdapterCertificationReceipt
  certifyAdapterReceipt(value: unknown): TiaAdapterCertification
  formatCertificationReceipt(receipt: TiaAdapterCertificationReceipt): string
  loadWorkspaceConfig(path: string): NativeWorkspaceOptions
  runWorkspace(options: NativeWorkspaceOptions): TiaWorkspaceResult
  validateWorkspace(options: NativeWorkspaceOptions): void
  runWorkspaceAsync(
    options: NativeWorkspaceOptions,
    callbackIds?: readonly string[],
    callback?: WorkspaceCallback,
  ): Promise<TiaWorkspaceResult>
  formatWorkspaceReceipt(receipt: TiaWorkspaceResult): string

  runCli(argv: readonly string[], options?: CliOptions): CliResult
  runCliAsync(argv: readonly string[], options?: CliOptions): Promise<CliResult>

  NativeObserver: new (options?: ObserverOptions) => NativeObserver
  NativeDevtoolsServer: {
    start(port?: number, metricsIntervalMs?: number): NativeDevtoolsServer
  }
  writeCrashReport(
    cause: string,
    options?: { argv?: readonly string[]; directory?: string; now?: string },
  ): string | null
  renderSpanTree(
    spans: readonly FinishedSpan[],
    options?: { title?: string; footer?: string; rows?: number },
  ): string
  renderSpanTimeline(spans: readonly FinishedSpan[]): string
  probeDevtoolsReachable(url: string, timeoutMs?: number): boolean
}
