import {
  commitRuntimeGraphAsync,
  readRuntimeGraph,
} from '../../src/native/store.ts'

const cacheDir = process.argv[2]
let proposal

process.on('message', async (request) => {
  try {
    if (request.type === 'prepare') {
      const { graph: expected, digest: expectedDigest } =
        readRuntimeGraph(cacheDir)
      if (expected === null || expectedDigest === null) {
        throw new Error('missing baseline graph')
      }
      const graph = structuredClone(expected)
      for (const [id, name] of Object.entries(request.edits)) {
        graph.results[id].fullName = name
      }
      proposal = { expected, expectedDigest, graph }
      process.send({ value: expectedDigest })
    } else {
      if (proposal === undefined) throw new Error('commit before prepare')
      const value = await commitRuntimeGraphAsync(cacheDir, {
        ...proposal,
        lockTimeoutMs: request.timeoutMs,
      })
      process.send({ value })
    }
  } catch (error) {
    process.send({ error: String(error) })
  }
})
