import { nativeFunction } from './binding.ts'

export const readRuntimeGraph = nativeFunction(
  (addon) => addon.readRuntimeGraph,
)
export const commitRuntimeGraph = nativeFunction(
  (addon) => addon.commitRuntimeGraph,
)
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
export const updateRuntimeGraph = nativeFunction(
  (addon) => addon.updateRuntimeGraph,
)
export const emptyRuntimeGraph = nativeFunction(
  (addon) => addon.emptyRuntimeGraph,
)
