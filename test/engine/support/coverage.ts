import { resolve } from 'node:path'
import type {
  TiaCoverageHits,
  TiaCoverageTemplate,
} from '../../../src/core/runtime.ts'
import { mergeCoverage } from '../../../src/native/engine.ts'

export function expandCoverageHits(
  template: TiaCoverageTemplate,
  path: string,
  hits: Omit<TiaCoverageHits, 'map'>,
) {
  const root = process.cwd()
  const file = mergeCoverage({
    root,
    coverageMaps: { template },
    records: [{ [path]: { ...hits, map: 'template' } }],
  })[resolve(root, path)]
  if (file === undefined) throw new Error(`Missing coverage for ${path}`)
  return { ...file, path }
}
