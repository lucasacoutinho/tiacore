import type { TiaRuntimeGraph } from '../core/runtime.ts'
import { asyncNativeFunction, nativeFunction } from './binding.ts'
import type {
  GraphCommit,
  GraphHeader,
  RunObservations,
  StoredGraph,
} from './binding-types.ts'
import { errorMessage } from './errors.ts'

export type CommitRuntimeGraphResult =
  | { status: 'committed' | 'merged'; graph: TiaRuntimeGraph }
  | { status: 'conflict'; graph: TiaRuntimeGraph | null }

const readRuntimeGraphJson = nativeFunction((addon) => addon.readRuntimeGraph)
export function readRuntimeGraph(cacheDir: string): StoredGraph {
  return JSON.parse(readRuntimeGraphJson(cacheDir)) as StoredGraph
}
const commitRuntimeGraphJson = nativeFunction(
  (addon) => addon.commitRuntimeGraph,
)
function encodeCommit(commit: GraphCommit): string {
  try {
    return JSON.stringify(commit)
  } catch (cause) {
    throw Object.assign(new Error(errorMessage(cause), { cause }), {
      _tag: 'TiaIo',
    })
  }
}
export function commitRuntimeGraph(
  cacheDir: string,
  commit: GraphCommit,
): CommitRuntimeGraphResult {
  return JSON.parse(
    commitRuntimeGraphJson(cacheDir, encodeCommit(commit)),
  ) as CommitRuntimeGraphResult
}
const readRuntimeGraphJsonAsync = asyncNativeFunction(
  (addon) => addon.readRuntimeGraphAsync,
)
const commitRuntimeGraphJsonAsync = asyncNativeFunction(
  (addon) => addon.commitRuntimeGraphAsync,
)
// Parsing JSON preserves graph keys such as __proto__ as own properties.
export async function readRuntimeGraphAsync(
  cacheDir: string,
): Promise<StoredGraph> {
  return JSON.parse(await readRuntimeGraphJsonAsync(cacheDir)) as StoredGraph
}
export async function commitRuntimeGraphAsync(
  cacheDir: string,
  commit: GraphCommit,
): Promise<CommitRuntimeGraphResult> {
  return JSON.parse(
    await commitRuntimeGraphJsonAsync(cacheDir, encodeCommit(commit)),
  ) as CommitRuntimeGraphResult
}
export const purgeRuntimeGraph = nativeFunction(
  (addon) => addon.purgeRuntimeGraph,
)
export const graphGeneration = nativeFunction((addon) => addon.graphGeneration)
export const mergeConcurrentGraphs = nativeFunction(
  (addon) => addon.mergeConcurrentGraphs,
)
export const mergePartitionedFragments = nativeFunction(
  (addon) => addon.mergePartitionedFragments,
)
export const partitionGroup = nativeFunction((addon) => addon.partitionGroup)
export const partitionCacheDir = nativeFunction(
  (addon) => addon.partitionCacheDir,
)
export const aggregateLocalPartitions = nativeFunction(
  (addon) => addon.aggregateLocalPartitions,
)
const updateRuntimeGraphJson = nativeFunction(
  (addon) => addon.updateRuntimeGraph,
)
export function updateRuntimeGraph(
  input: RunObservations & {
    header: GraphHeader
    previous?: TiaRuntimeGraph
    root: string
  },
): TiaRuntimeGraph {
  return JSON.parse(
    updateRuntimeGraphJson(JSON.stringify(input)),
  ) as TiaRuntimeGraph
}
export const emptyRuntimeGraph = nativeFunction(
  (addon) => addon.emptyRuntimeGraph,
)
