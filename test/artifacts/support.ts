import { createHash, generateKeyPairSync } from 'node:crypto'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import { strToU8, zipSync } from 'fflate'
import { afterEach } from 'vitest'

import type {
  TiaArtifactSource,
  TiaArtifactTrustPolicy,
} from '../../src/core/artifacts.ts'
import type { TiaRuntimeGraph } from '../../src/core/runtime.ts'
import {
  readArtifactArchive,
  restoreGraphFromSourcesAsync,
} from '../../src/native/artifacts.ts'
import {
  commitRuntimeGraph,
  purgeRuntimeGraph,
  readRuntimeGraph,
} from '../../src/native/store.ts'
import { commit, init, vcs } from '../engine/support/repos.ts'
import { baseGraph } from '../engine/support/graphs.ts'

const directories: string[] = []

afterEach(() => {
  for (const directory of directories.splice(0)) {
    rmSync(directory, { force: true, recursive: true })
  }
})

export function temporaryRoot(prefix = 'tiacore-artifacts-'): string {
  const root = mkdtempSync(join(tmpdir(), prefix))
  directories.push(root)
  return root
}

export function cacheDirectory(): string {
  return join(temporaryRoot(), '.tia')
}

/** A complete graph; the baseline commit is `abc` unless overridden. */
export function graph(
  fingerprint: string,
  overrides: Partial<TiaRuntimeGraph> = {},
): TiaRuntimeGraph {
  return baseGraph({
    baseline: { sha: 'abc', workingTree: {} },
    coverageComplete: true,
    fingerprint,
    ...overrides,
  })
}

export function archive(fingerprint: string): Uint8Array {
  return zipSync({ 'graph.json': strToU8(JSON.stringify(graph(fingerprint))) })
}

/** The graph `archive` holds for `runner`, or null when it holds none. */
export const archiveGraph = (
  bytes: Uint8Array,
  runner: string | undefined,
): TiaRuntimeGraph | null => readArtifactArchive(bytes, runner)?.graph ?? null

export const sha256 = (value: Uint8Array | string): string =>
  createHash('sha256').update(value).digest('hex')

export async function readStored(
  cacheDir: string,
): Promise<TiaRuntimeGraph | null> {
  return readRuntimeGraph(cacheDir).graph
}

export async function writeStored(
  cacheDir: string,
  value: TiaRuntimeGraph,
): Promise<void> {
  purgeRuntimeGraph(cacheDir)
  commitRuntimeGraph(cacheDir, {
    expected: null,
    expectedDigest: null,
    graph: value,
  })
}

interface RestoreInput {
  cacheDir: string
  coverageRequested?: boolean
  fingerprint: string
  log: boolean
  providers: readonly TiaArtifactSource[]
  root?: string
  runner?: string
  trust?: TiaArtifactTrustPolicy
}

/** Gives fixture baselines real Git ancestry while keeping signed labels stable. */
export function restore(
  input: RestoreInput,
  commits: readonly string[] = ['abc'],
) {
  const { providers, ...options } = input
  const root = resolve(input.root ?? temporaryRoot('tiacore-restore-'))
  if (commits.length > 0 && input.root === undefined) {
    init(root)
    for (const name of commits) {
      commit(root, name)
      vcs(root, 'tag', name)
    }
  }
  const sources = providers.map((source, index) =>
    'load' in source ? { callbackIndex: index, name: source.name } : source,
  )
  return restoreGraphFromSourcesAsync(
    { ...options, root, sources },
    async ({ index, context }) => {
      const source = providers[index]
      if (!source || !('load' in source)) return []
      const candidates = await source.load(context)
      return candidates === null
        ? []
        : Array.isArray(candidates)
          ? candidates
          : [candidates]
    },
  )
}

export const keys = generateKeyPairSync('ed25519')
export const privateKeyPem = keys.privateKey
  .export({ format: 'pem', type: 'pkcs8' })
  .toString()
export const publicKeyPem = keys.publicKey
  .export({ format: 'pem', type: 'spki' })
  .toString()
