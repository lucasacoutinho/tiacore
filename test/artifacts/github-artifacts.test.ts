import { strToU8, zipSync } from 'fflate'
import {
  createServer,
  type Server,
  type IncomingMessage,
  type ServerResponse,
} from 'node:http'
import { afterEach, describe, expect, test, vi } from 'vitest'

import type { TiaArtifactProvider } from '../../src/core/artifacts.ts'
import type { TiaRuntimeGraph } from '../../src/core/runtime.ts'
import {
  archiveGraph,
  cacheDirectory as cacheDir,
  graph,
  readStored,
  restore as restoreGraphFromArtifacts,
  writeStored,
  createGitHubActionsArtifactProvider,
  getBytes,
} from './provider-fixture.ts'

const unsigned = { allowUnsigned: true }

const servers: Server[] = []
async function localServer(
  handler: (request: IncomingMessage, response: ServerResponse) => void,
): Promise<string> {
  const server = createServer(handler)
  servers.push(server)
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const address = server.address()
  if (!address || typeof address === 'string')
    throw new Error('server failed to bind')
  return `http://127.0.0.1:${address.port}`
}

afterEach(async () => {
  vi.unstubAllEnvs()
  await Promise.all(
    servers
      .splice(0)
      .map(
        (server) =>
          new Promise<void>((resolve) => server.close(() => resolve())),
      ),
  )
})

function options(apiUrl: string, value: Record<string, unknown> = {}) {
  return {
    apiUrl,
    artifactName: 'tiacore',
    maxArtifacts: 20,
    repository: 'owner/repo',
    tokenEnv: 'TIACORE_TEST_TOKEN',
    ...value,
  }
}

describe('GitHub Actions artifact discovery', () => {
  test('stops reading a streamed archive at the byte limit', async () => {
    let closed = false
    const base = await localServer((_request, response) => {
      response.write('123')
      response.write('456')
      response.on('close', () => {
        closed = true
      })
    })
    await expect(getBytes(base, {}, 4)).resolves.toBeNull()
    await vi.waitFor(() => expect(closed).toBe(true))
  })

  test('extracts only graph entries from an archive', () => {
    const archive = zipSync({
      'graph.json': strToU8(JSON.stringify(graph('current'))),
      'unsupported.bin': strToU8('ignored'),
    })
    const centralSignature = [0x50, 0x4b, 0x01, 0x02]
    for (let index = 0; index < archive.length - 4; index += 1) {
      if (
        centralSignature.every(
          (value, offset) => archive[index + offset] === value,
        )
      ) {
        const nameLength = archive[index + 28]! | (archive[index + 29]! << 8)
        const name = strFromBytes(
          archive.slice(index + 46, index + 46 + nameLength),
        )
        if (name === 'unsupported.bin') {
          archive[index + 10] = 99
          archive[index + 11] = 0
          break
        }
      }
    }

    expect(archiveGraph(archive, undefined)?.fingerprint).toBe('current')
  })

  test('extracts a publisher archive nested by a CI artifact service', () => {
    const inner = zipSync({
      'graph.json': strToU8(JSON.stringify(graph('nested-current'))),
    })
    const outer = zipSync({
      'manifest.json': strToU8('{"version":1,"artifacts":[]}'),
      'lane/tiacore-0123456789abcdef01234567.zip': inner,
    })

    expect(archiveGraph(outer, undefined)?.fingerprint).toBe('nested-current')
  })

  test('restores the newest compatible graph without extracting other files', async () => {
    vi.stubEnv('TIACORE_TEST_TOKEN', 'test-token')
    const incompatible = zipSync({
      'graph.json': strToU8(JSON.stringify(graph('old'))),
    })
    const compatible = zipSync({
      'graph.json': strToU8(JSON.stringify(graph('current'))),
    })
    const requests: Array<[string | undefined, string | undefined]> = []
    let base = ''
    base = await localServer((request, response) => {
      requests.push([request.url, request.headers.authorization])
      if (request.url?.startsWith('/repos/')) {
        response.end(
          JSON.stringify({
            artifacts: [
              {
                archive_download_url: `${base}/new`,
                created_at: '2026-07-29T12:00:00Z',
                expired: false,
                id: 2,
                name: 'tiacore-new',
                size_in_bytes: incompatible.length,
                workflow_run: { head_branch: 'main', id: 20 },
              },
              {
                archive_download_url: `${base}/old`,
                created_at: '2026-07-28T12:00:00Z',
                expired: false,
                id: 1,
                name: 'tiacore-old',
                size_in_bytes: compatible.length,
                workflow_run: { head_branch: 'main', id: 10 },
              },
            ],
          }),
        )
      } else
        response.end(
          Buffer.from(request.url === '/new' ? incompatible : compatible),
        )
    })
    const target = cacheDir()
    const result = await restoreGraphFromArtifacts({
      cacheDir: target,
      fingerprint: 'current',
      log: false,
      trust: unsigned,
      providers: [
        createGitHubActionsArtifactProvider(
          options(base, { artifactName: 'tiacore-*', branch: 'main' }),
        ),
      ],
    })
    expect(result).toEqual({
      artifactId: 1,
      provider: 'GitHub Actions',
      reason: 'compatible artifact restored',
      restored: true,
      trust: { reason: 'unsigned artifacts explicitly allowed' },
    })
    expect(await readStored(target)).toMatchObject({ fingerprint: 'current' })
    expect(requests).toEqual([
      ['/repos/owner/repo/actions/artifacts?per_page=100', 'Bearer test-token'],
      ['/new', 'Bearer test-token'],
      ['/old', 'Bearer test-token'],
    ])
  })

  test('finds a runner-namespaced graph in an exact workflow run', async () => {
    const archive = zipSync({
      'node/graph.json': strToU8(JSON.stringify(graph('node-current'))),
    })
    const requests: string[] = []
    let base = ''
    base = await localServer((request, response) => {
      requests.push(request.url ?? '')
      if (request.url?.startsWith('/repos/'))
        response.end(
          JSON.stringify({
            artifacts: [
              {
                archive_download_url: `${base}/node`,
                created_at: '2026-07-29T12:00:00Z',
                expired: false,
                id: 7,
                name: 'tiacore',
                size_in_bytes: archive.length,
              },
            ],
          }),
        )
      else response.end(Buffer.from(archive))
    })
    const result = await restoreGraphFromArtifacts({
      cacheDir: cacheDir(),
      fingerprint: 'node-current',
      log: false,
      trust: unsigned,
      providers: [
        createGitHubActionsArtifactProvider(options(base, { runId: '99' })),
      ],
      runner: 'node',
    })
    expect(result.restored).toBe(true)
    expect(requests[0]).toContain('/actions/runs/99/artifacts?name=tiacore')
  })

  test('fails closed when configuration, API data, or archives are invalid', async () => {
    const requests: string[] = []
    const base = await localServer((request, response) => {
      requests.push(request.url ?? '')
      response.writeHead(403).end(JSON.stringify({ message: 'rate limited' }))
    })
    const target = cacheDir()
    const noRepository = await restoreGraphFromArtifacts({
      cacheDir: target,
      fingerprint: 'current',
      log: false,
      trust: unsigned,
      providers: [
        createGitHubActionsArtifactProvider(
          options(base, { repository: 'not-a-repository' }),
        ),
      ],
    })
    expect(noRepository.restored).toBe(false)
    expect(requests).toEqual([])
    const unavailable = await restoreGraphFromArtifacts({
      cacheDir: target,
      fingerprint: 'current',
      log: false,
      trust: unsigned,
      providers: [createGitHubActionsArtifactProvider(options(base))],
    })
    expect(unavailable).toEqual({
      reason: 'no provider returned a compatible artifact',
      restored: false,
    })
    expect(requests).toHaveLength(1)
  })

  test('supports a non-GitHub provider through the shared contract', async () => {
    const target = cacheDir()
    const result = await restoreGraphFromArtifacts({
      cacheDir: target,
      fingerprint: 'portable',
      log: false,
      trust: unsigned,
      providers: [
        {
          name: 'object storage',
          async load(context) {
            expect(context.fingerprint).toBe('portable')
            expect(context).not.toHaveProperty('runner')
            return {
              graph: JSON.stringify(graph('portable')),
              id: 'bucket/build-42',
            }
          },
        },
      ],
    })

    expect(result).toMatchObject({
      artifactId: 'bucket/build-42',
      provider: 'object storage',
      restored: true,
    })
    expect(await readStored(target)).toMatchObject({ fingerprint: 'portable' })
  })

  test('preserves a graph committed while an artifact provider is loading', async () => {
    const target = cacheDir()
    let release:
      | ((value: { graph: TiaRuntimeGraph; id: string }) => void)
      | undefined
    const loading = new Promise<{
      graph: TiaRuntimeGraph
      id: string
    }>((resolve) => {
      release = resolve
    })
    let started: (() => void) | undefined
    const loadStarted = new Promise<void>((resolve) => {
      started = resolve
    })
    const restoring = restoreGraphFromArtifacts({
      cacheDir: target,
      fingerprint: 'artifact',
      log: false,
      trust: unsigned,
      providers: [
        {
          name: 'delayed storage',
          load: () => {
            started?.()
            return loading
          },
        },
      ],
    })

    await loadStarted
    await writeStored(target, graph('local-writer'))
    release?.({
      graph: graph('artifact'),
      id: 'delayed-artifact',
    })

    await expect(restoring).resolves.toEqual({
      reason: 'concurrent graph update prevented artifact restore',
      restored: false,
    })
    expect((await readStored(target))?.fingerprint).toBe('local-writer')
  })

  test('continues to a later provider after a provider throws', async () => {
    const target = cacheDir()
    const result = await restoreGraphFromArtifacts({
      cacheDir: target,
      fingerprint: 'fallback',
      log: false,
      trust: unsigned,
      providers: [
        {
          name: 'unavailable storage',
          load() {
            throw new Error('injected provider failure')
          },
        },
        {
          name: 'fallback storage',
          async load() {
            return {
              graph: graph('fallback'),
              id: 'fallback-artifact',
            }
          },
        },
      ],
    })

    expect(result).toMatchObject({
      artifactId: 'fallback-artifact',
      provider: 'fallback storage',
      restored: true,
    })
    expect((await readStored(target))?.fingerprint).toBe('fallback')
  })

  test('replaces an incomplete local graph from a provider', async () => {
    const target = cacheDir()
    const incomplete = graph('current')
    incomplete.complete = false
    await writeStored(target, incomplete)
    const load = vi.fn<TiaArtifactProvider['load']>(async () => ({
      graph: graph('current'),
      id: 'complete-artifact',
    }))

    const result = await restoreGraphFromArtifacts({
      cacheDir: target,
      fingerprint: 'current',
      log: false,
      trust: unsigned,
      providers: [{ load, name: 'complete storage' }],
    })

    expect(result.restored).toBe(true)
    expect(load).toHaveBeenCalledOnce()
    expect((await readStored(target))?.complete).toBe(true)
  })

  test('replaces coverage-incomplete local graphs when coverage is requested', async () => {
    const target = cacheDir()
    const incomplete = graph('current')
    incomplete.coverageComplete = false
    await writeStored(target, incomplete)
    const load = vi.fn<TiaArtifactProvider['load']>(async () => ({
      graph: graph('current'),
      id: 'coverage-artifact',
    }))

    const result = await restoreGraphFromArtifacts({
      cacheDir: target,
      coverageRequested: true,
      fingerprint: 'current',
      log: false,
      trust: unsigned,
      providers: [{ load, name: 'coverage storage' }],
    })

    expect(result.restored).toBe(true)
    expect(load).toHaveBeenCalledOnce()
    expect((await readStored(target))?.coverageComplete).toBe(true)
  })
})

function strFromBytes(bytes: Uint8Array): string {
  return new TextDecoder().decode(bytes)
}
