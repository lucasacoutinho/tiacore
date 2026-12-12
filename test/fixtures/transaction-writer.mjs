// Commits one proposed graph to a shared cache directory from its own process.
// Arguments: cacheDir expectedPath proposedPath. Exit 0 on committed or merged,
// 2 on conflict, 64 on usage errors.
import { readFileSync } from 'node:fs'

import { commitRuntimeGraph, graphGeneration } from '../../src/native/store.ts'

const [cacheDir, expectedPath, proposedPath] = process.argv.slice(2)
if (
  cacheDir === undefined ||
  expectedPath === undefined ||
  proposedPath === undefined
) {
  process.exitCode = 64
} else {
  const expected = JSON.parse(readFileSync(expectedPath, 'utf8'))
  const graph = JSON.parse(readFileSync(proposedPath, 'utf8'))
  const result = commitRuntimeGraph(cacheDir, {
    expected,
    expectedDigest: graphGeneration(expected),
    graph,
  })
  process.stdout.write(`${result.status}\n`)
  if (result.status === 'conflict') process.exitCode = 2
}
