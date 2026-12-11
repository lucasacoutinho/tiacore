import { createHash } from 'node:crypto'
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  utimesSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterEach, describe, expect, test } from 'vitest'
import type { TiaRuntimeGraph } from '../../../src/core/runtime.ts'
import {
  commitRuntimeGraph,
  commitRuntimeGraphAsync,
  graphGeneration,
  purgeRuntimeGraph,
  readRuntimeGraph,
  readRuntimeGraphAsync,
} from '../../../src/native/store.ts'
import { baseGraph, coverageGraph, largeGraph } from '../support/graphs.ts'

const MAX_MANIFEST_BYTES = 1024 * 1024
const TIA_RUNTIME_STORE_BUCKETS = 64
const TIA_RUNTIME_STORE_VERSION = 4
const bucketFor = (key: string) =>
  createHash('sha256').update(key).digest()[0]! % 64
const dirs: string[] = []
function tempDirectory(prefix: string): string {
  const dir = mkdtempSync(join(tmpdir(), prefix))
  dirs.push(dir)
  return dir
}
afterEach(() => {
  for (const dir of dirs.splice(0))
    rmSync(dir, { recursive: true, force: true })
})
const fs = {
  readFileString: (path: string) => readFileSync(path, 'utf8'),
  writeFileString: writeFileSync,
  readDirectory: readdirSync,
  stat: statSync,
  remove: rmSync,
  makeDirectory: mkdirSync,
  exists: existsSync,
  utimes: utimesSync,
  copy: (from: string, to: string) => cpSync(from, to, { recursive: true }),
}
const store = {
  commit: commitRuntimeGraph,
  read: readRuntimeGraph,
  purge: purgeRuntimeGraph,
}
function capture(run: () => unknown): Error {
  try {
    run()
  } catch (error) {
    return error as Error
  }
  throw new Error('Expected operation to fail')
}

type Domain =
  | 'collectionCoverage'
  | 'coverageMaps'
  | 'edges'
  | 'results'
  | 'testCoverage'
  | 'testEdges'
  | 'workingTree'
interface Reference {
  bucket: number
  bytes: number
  entries: number
  sha256: string
}
interface Manifest {
  format: string
  generation: string
  metadata: Record<string, unknown>
  segments: Record<Domain, Reference[]>
  version: number
}

const write = (cacheDir: string, graph: TiaRuntimeGraph) =>
  store.commit(cacheDir, { expected: null, expectedDigest: null, graph })
const readGraph = (cacheDir: string) => store.read(cacheDir).graph
const manifestOf = (cacheDir: string) =>
  JSON.parse(fs.readFileString(join(cacheDir, 'state.json'))) as Manifest

const sha = (text: string) => createHash('sha256').update(text).digest('hex')

/** Rewrites the manifest with a valid regenerated generation. */
const rewriteManifest = (
  cacheDir: string,
  edit: (manifest: Manifest) => void,
) => {
  const manifest = manifestOf(cacheDir)
  edit(manifest)
  manifest.generation = sha(
    JSON.stringify({
      metadata: manifest.metadata,
      segments: manifest.segments,
    }),
  )
  fs.writeFileString(join(cacheDir, 'state.json'), JSON.stringify(manifest))
}

describe('segmented runtime state', () => {
  test('yields to the event loop while reading many buckets', async () => {
    const cacheDir = mkdtempSync(join(tmpdir(), 'tia-seg-'))
    try {
      const graph = largeGraph(1_000)
      commitRuntimeGraph(cacheDir, {
        expected: null,
        expectedDigest: null,
        graph,
      })
      let finished = false
      let observed = false
      setImmediate(() => {
        observed = !finished
      })
      const stored = await readRuntimeGraphAsync(cacheDir)
      finished = true
      expect(observed).toBe(true)
      expect(stored.graph).toEqual(graph)
    } finally {
      rmSync(cacheDir, { recursive: true, force: true })
    }
  })

  test('preserves special graph keys through async store calls', async () => {
    const cacheDir = mkdtempSync(join(tmpdir(), 'tia-seg-'))
    try {
      const graph = baseGraph()
      Object.defineProperty(graph.edges, '__proto__', {
        value: ['src/a.ts'],
        enumerable: true,
      })
      await commitRuntimeGraphAsync(cacheDir, {
        expected: null,
        expectedDigest: null,
        graph,
      })
      const stored = await readRuntimeGraphAsync(cacheDir)
      expect(Object.hasOwn(stored.graph!.edges, '__proto__')).toBe(true)
      expect(stored.graph!.edges['__proto__']).toEqual(['src/a.ts'])
    } finally {
      rmSync(cacheDir, { recursive: true, force: true })
    }
  })

  test('never reads a manifest past its limit', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const other = tempDirectory('tia-seg-')
    write(cacheDir, largeGraph(1))
    write(other, largeGraph(2))
    const otherGeneration = manifestOf(other).generation
    const oversized = `${fs.readFileString(join(other, 'state.json'))}${' '.repeat(MAX_MANIFEST_BYTES)}`
    fs.writeFileString(join(cacheDir, 'state.json'), oversized)
    expect(otherGeneration).not.toBeNull()
    expect(store.read(cacheDir).digest).not.toBe(otherGeneration)
    expect(readGraph(cacheDir)).toBeNull()
  })

  test('yields to the event loop while storing many buckets', async () => {
    const cacheDir = mkdtempSync(join(tmpdir(), 'tia-seg-'))
    try {
      const graph = largeGraph(1_000)
      const total = [graph.edges, graph.results, graph.testEdges].reduce(
        (count, records) =>
          count + new Set(Object.keys(records).map(bucketFor)).size,
        0,
      )
      const directory = join(cacheDir, 'objects')
      mkdirSync(directory, { recursive: true })
      let finished = false
      let sawPartial = false
      const observe = () => {
        if (finished) return
        const count = readdirSync(directory).length
        if (count > 0 && count < total) sawPartial = true
        setImmediate(observe)
      }
      setImmediate(observe)
      try {
        await commitRuntimeGraphAsync(cacheDir, {
          expected: null,
          expectedDigest: null,
          graph,
        })
      } finally {
        finished = true
      }
      expect(sawPartial).toBe(true)
      expect((await readRuntimeGraphAsync(cacheDir)).graph).toEqual(graph)
    } finally {
      rmSync(cacheDir, { recursive: true, force: true })
    }
  })

  test('persists a large graph behind a bounded atomic manifest', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const graph = largeGraph(25_000)
    write(cacheDir, graph)
    const manifest = manifestOf(cacheDir)
    expect(manifest).toMatchObject({
      format: 'tiacore-runtime-state',
      generation: expect.stringMatching(/^[a-f0-9]{64}$/u),
      version: TIA_RUNTIME_STORE_VERSION,
    })
    expect(Number(fs.stat(join(cacheDir, 'state.json')).size)).toBeLessThan(
      1024 * 1024,
    )
    expect(
      fs.readDirectory(join(cacheDir, 'objects')).length,
    ).toBeLessThanOrEqual(7 * TIA_RUNTIME_STORE_BUCKETS)
    expect(readGraph(cacheDir)).toEqual(graph)
  }, 60_000)

  test('keeps a huge dirty working tree out of the manifest', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const graph = baseGraph()
    for (let index = 0; index < 60_000; index += 1) {
      graph.baseline.workingTree[
        `generated/directory-${index % 97}/file-${index}.ts`
      ] = sha(String(index))
    }
    const result = write(cacheDir, graph)
    expect(result.status).toBe('committed')
    expect(Number(fs.stat(join(cacheDir, 'state.json')).size)).toBeLessThan(
      100 * 1024,
    )
    const manifest = manifestOf(cacheDir)
    expect(manifest.metadata.baseline).toEqual({ sha: 'old' })
    expect(manifest.segments.workingTree.length).toBeGreaterThan(1)
    expect(readGraph(cacheDir)).toEqual(graph)
  }, 60_000)

  test('lays out metadata, seven-plus-one domains and sorted buckets', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const empty = baseGraph({
      edges: {},
      results: {},
      testEdges: {},
      baseline: { sha: 'x', source: 'git', workingTree: {} },
    })
    write(cacheDir, empty)
    expect(Object.keys(manifestOf(cacheDir))).toEqual([
      'format',
      'generation',
      'metadata',
      'segments',
      'version',
    ])
    const manifest = manifestOf(cacheDir)
    expect(Object.keys(manifest.segments)).toEqual([
      'collectionCoverage',
      'collectionFiles',
      'coverageMaps',
      'edges',
      'results',
      'testCoverage',
      'testEdges',
      'workingTree',
    ])
    expect(Object.values(manifest.segments).flat()).toEqual([])
    expect(fs.readDirectory(join(cacheDir, 'objects'))).toEqual([])
    expect(Object.keys(manifest.metadata)).toEqual(
      Object.keys(manifest.metadata).sort(),
    )
    expect(manifest.metadata.baseline).toEqual({
      sha: 'x',
      source: 'git',
    })

    const filledDir = tempDirectory('tia-seg-')
    write(filledDir, largeGraph(500))
    const filled = manifestOf(filledDir)
    for (const references of Object.values(filled.segments)) {
      const buckets = references.map((reference) => reference.bucket)
      expect(buckets).toEqual([...buckets].sort((a, b) => a - b))
    }
    const text = fs.readFileString(
      join(filledDir, 'objects', `${filled.segments.results[0]!.sha256}.json`),
    )
    expect(text.endsWith('}\n')).toBe(true)
    expect(Object.keys(JSON.parse(text))).toEqual([
      'bucket',
      'domain',
      'records',
      'version',
    ])
    expect(sha(text)).toBe(filled.segments.results[0]!.sha256)
  })

  test('assigns buckets by sha256 of the key modulo 64', () => {
    expect(TIA_RUNTIME_STORE_BUCKETS).toBe(64)
    const graph = baseGraph({ edges: {}, results: {}, testEdges: {} })
    const keys = ['a', 'case-000001', 'test/a.test.ts', 'é', '']
    for (const key of keys) graph.edges[key] = [key]
    const cacheDir = tempDirectory('tia-seg-')
    write(cacheDir, graph)
    const references = manifestOf(cacheDir).segments.edges
    for (const reference of references) {
      const object = JSON.parse(
        fs.readFileString(
          join(cacheDir, 'objects', `${reference.sha256}.json`),
        ),
      ) as { records: Record<string, unknown> }
      for (const key of Object.keys(object.records))
        expect(reference.bucket).toBe(bucketFor(key))
    }
    expect(references.length).toBe(new Set(keys.map(bucketFor)).size)
    expect(readGraph(cacheDir)?.edges).toEqual(graph.edges)
  })

  test('reuses unchanged content-addressed buckets across commits', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const graph = largeGraph(1_000)
    write(cacheDir, graph)
    const before = new Set(fs.readDirectory(join(cacheDir, 'objects')))
    const stored = store.read(cacheDir)

    const next = structuredClone(graph)
    next.results['case-000000']!.state = 'failed'
    next.updatedAt = new Date(1).toISOString()
    store.commit(cacheDir, {
      expected: stored.graph,
      expectedDigest: stored.digest,
      graph: next,
    })
    const after = new Set(fs.readDirectory(join(cacheDir, 'objects')))
    const reused = [...before].filter((file) => after.has(file))
    expect(reused.length / before.size).toBeGreaterThan(0.95)
    expect(after.size).toBe(before.size + 1)
    expect(readGraph(cacheDir)?.results['case-000000']?.state).toBe('failed')
  })

  test('writes nothing new for a baseline-only change', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const graph = largeGraph(200)
    write(cacheDir, graph)
    const before = fs.readDirectory(join(cacheDir, 'objects'))
    const stored = store.read(cacheDir)
    store.commit(cacheDir, {
      expected: stored.graph,
      expectedDigest: stored.digest,
      graph: { ...graph, baseline: { ...graph.baseline, sha: 'moved' } },
    })
    expect(fs.readDirectory(join(cacheDir, 'objects'))).toEqual(before)
  })

  test('replaces a corrupt object of the same name', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const graph = largeGraph(20)
    write(cacheDir, graph)
    const reference = manifestOf(cacheDir).segments.results[0]!
    const object = join(cacheDir, 'objects', `${reference.sha256}.json`)
    const original = fs.readFileString(object)
    fs.writeFileString(object, 'x'.repeat(original.length))
    expect(readGraph(cacheDir)).toBeNull()
    write(cacheDir, graph)
    expect(fs.readFileString(object)).toBe(original)
    expect(readGraph(cacheDir)).toEqual(graph)
  })

  test('fails closed when a referenced object is corrupted', () => {
    const cacheDir = tempDirectory('tia-seg-')
    write(cacheDir, largeGraph(10))
    const reference = Object.values(manifestOf(cacheDir).segments).flat()[0]!
    fs.writeFileString(
      join(cacheDir, 'objects', `${reference.sha256}.json`),
      '{"corrupt":true}\n',
    )
    expect(readGraph(cacheDir)).toBeNull()
  })

  test('fails closed when an object is missing, truncated or mismatched', () => {
    const graph = largeGraph(10)
    const cases: Array<(object: string, text: string) => void> = [
      (object) => fs.remove(object),
      (object, text) => fs.writeFileString(object, text.slice(0, -5)),
      (object, text) =>
        fs.writeFileString(object, text.replace('"bucket":', '"bucket" :')),
    ]
    for (const damage of cases) {
      const cacheDir = tempDirectory('tia-seg-')
      write(cacheDir, graph)
      const reference = manifestOf(cacheDir).segments.edges[0]!
      const object = join(cacheDir, 'objects', `${reference.sha256}.json`)
      damage(object, fs.readFileString(object))
      expect(readGraph(cacheDir)).toBeNull()
    }
  })

  test('rejects a record that hashes to another bucket or repeats across buckets', () => {
    const cacheDir = tempDirectory('tia-seg-')
    write(cacheDir, largeGraph(40))
    const manifest = manifestOf(cacheDir)
    const [first, second] = manifest.segments.edges
    const object = (reference: { sha256: string }) =>
      join(cacheDir, 'objects', `${reference.sha256}.json`)
    const stolen = JSON.parse(fs.readFileString(object(first!))) as {
      records: Record<string, unknown>
    }
    const victim = JSON.parse(fs.readFileString(object(second!))) as {
      records: Record<string, unknown>
      bucket: number
      domain: string
      version: number
    }
    Object.assign(victim.records, stolen.records)
    const body = `${JSON.stringify(victim)}\n`
    fs.writeFileString(join(cacheDir, 'objects', `${sha(body)}.json`), body)
    rewriteManifest(cacheDir, (edited) => {
      edited.segments.edges[1] = {
        bucket: second!.bucket,
        bytes: Buffer.byteLength(body),
        entries: Object.keys(victim.records).length,
        sha256: sha(body),
      }
    })
    expect(readGraph(cacheDir)).toBeNull()
  })

  test('rejects tampered, retyped and malformed manifests', () => {
    const graph = largeGraph(30)
    const damage: Array<(manifest: Manifest) => void> = [
      (m) => {
        m.version = 2
      },
      (m) => {
        m.format = 'other'
      },
      (m) => {
        m.segments.edges[0]!.bucket = 64
      },
      (m) => {
        m.segments.edges[0]!.bucket = -1
      },
      (m) => {
        m.segments.edges[0]!.bytes = 0
      },
      (m) => {
        m.segments.edges[0]!.bytes = 20 * 1024 * 1024 + 1
      },
      (m) => {
        m.segments.edges[0]!.entries = 0
      },
      (m) => {
        m.segments.edges[0]!.sha256 = 'ABC'
      },
      (m) => {
        m.segments.edges.push({ ...m.segments.edges[0]! })
      },
      (m) => {
        delete (m.segments as Record<string, unknown>).workingTree
      },
      (m) => {
        m.segments.results = {} as never
      },
    ]
    for (const edit of damage) {
      const cacheDir = tempDirectory('tia-seg-')
      write(cacheDir, graph)
      rewriteManifest(cacheDir, edit)
      expect(readGraph(cacheDir)).toBeNull()
    }
    // A hand edit that leaves the generation stale is rejected too.
    const cacheDir = tempDirectory('tia-seg-')
    write(cacheDir, graph)
    const manifest = manifestOf(cacheDir)
    manifest.metadata.fingerprint = 'tampered'
    fs.writeFileString(join(cacheDir, 'state.json'), JSON.stringify(manifest))
    expect(readGraph(cacheDir)).toBeNull()
  })

  test('reads damaged state.json as no graph, never an error', () => {
    const cacheDir = tempDirectory('tia-seg-')
    expect(readGraph(cacheDir)).toBeNull()
    for (const body of [
      '',
      '{"schema":3',
      '[]',
      'null',
      'x'.repeat(1024 * 1024 + 1),
    ]) {
      fs.writeFileString(join(cacheDir, 'state.json'), body)
      expect(readGraph(cacheDir)).toBeNull()
    }
    fs.remove(join(cacheDir, 'state.json'))
    fs.makeDirectory(join(cacheDir, 'state.json'))
    expect(readGraph(cacheDir)).toBeNull()
  })

  test('stores each coverage map once and identifies graphs by generation', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const graph = coverageGraph(2_000)
    write(cacheDir, graph)
    const manifest = manifestOf(cacheDir)
    const stored = readGraph(cacheDir)
    expect(manifest.segments.coverageMaps).toEqual([
      expect.objectContaining({ entries: 1 }),
    ])
    expect(Object.keys(stored?.coverageMaps ?? {})).toEqual(['shared'])
    expect(stored?.testCoverage).toEqual(graph.testCoverage)
    expect(graphGeneration(stored!)).toBe(manifest.generation)
    expect(graphGeneration(graph)).toBe(manifest.generation)
  })

  test('rejects coverage that names a missing map', () => {
    const cacheDir = tempDirectory('tia-seg-')
    write(cacheDir, coverageGraph(3))
    rewriteManifest(cacheDir, (manifest) => {
      manifest.segments.coverageMaps = []
    })
    expect(readGraph(cacheDir)).toBeNull()
  })

  test('rejects malformed counters, maps and partitions', () => {
    type RecordEdit = (value: Record<string, unknown>) => void
    const editRecord = (
      dir: string,
      domain: Domain,
      key: string,
      edit: RecordEdit,
    ) => {
      const manifest = manifestOf(dir)
      const index = manifest.segments[domain].findIndex(
        (ref) => ref.bucket === bucketFor(key),
      )
      expect(index).toBeGreaterThanOrEqual(0)
      const ref = manifest.segments[domain][index]!
      const object = JSON.parse(
        fs.readFileString(join(dir, 'objects', `${ref.sha256}.json`)),
      ) as { records: Record<string, Record<string, unknown>> }
      edit(object.records[key]!)
      const body = `${JSON.stringify(object)}\n`
      fs.writeFileString(join(dir, 'objects', `${sha(body)}.json`), body)
      rewriteManifest(dir, (edited) => {
        edited.segments[domain][index] = {
          ...ref,
          bytes: Buffer.byteLength(body),
          sha256: sha(body),
        }
      })
    }
    // Verify that rehashed edits can still be loaded before testing invalid values.
    const controlDir = tempDirectory('tia-seg-')
    const control = coverageGraph(3)
    delete control.coverageMaps.unused
    write(controlDir, control)
    editRecord(controlDir, 'results', 'case-000000', (record) => {
      record.fullName = 'changed'
    })
    expect(readGraph(controlDir)?.results['case-000000']?.fullName).toBe(
      'changed',
    )

    const bad: Array<(dir: string) => void> = [
      (dir) =>
        editRecord(dir, 'testCoverage', 'case-000000', (record) => {
          ;(record['src/shared.ts'] as Record<string, unknown>).s = { 1: 1.5 }
        }),
      (dir) =>
        editRecord(dir, 'coverageMaps', 'shared', (record) => {
          record.s = { 0: Number.MAX_SAFE_INTEGER + 2 }
        }),
      (dir) =>
        editRecord(dir, 'results', 'case-000000', (record) => {
          record.state = 'weird'
        }),
      ...[0, 3, 1.5].map(
        (index) => (dir: string) =>
          rewriteManifest(dir, (m) => {
            m.metadata.partition = { group: 'g', index, total: 2 }
          }),
      ),
      (dir) =>
        rewriteManifest(dir, (m) => {
          ;(m.metadata.baseline as Record<string, unknown>).source = 'svn'
        }),
      (dir) =>
        editRecord(dir, 'edges', 'test/suite-000000.test.ts', (record) => {
          Object.assign(record, { 0: 1 })
        }),
    ]
    for (const damage of bad) {
      const cacheDir = tempDirectory('tia-seg-')
      const graph = coverageGraph(3)
      graph.partition = { group: 'g', index: 2, total: 2 }
      delete graph.coverageMaps.unused
      write(cacheDir, graph)
      rewriteManifest(cacheDir, () => {})
      expect(readGraph(cacheDir)).toEqual(graph)
      damage(cacheDir)
      expect(readGraph(cacheDir)).toBeNull()
    }
    const cacheDir = tempDirectory('tia-seg-')
    const good = coverageGraph(3)
    good.partition = { group: 'g', index: 2, total: 2 }
    delete good.coverageMaps.unused
    write(cacheDir, good)
    expect(readGraph(cacheDir)).toEqual(good)
  })

  test('rebuilds instead of reading a store written by an older version', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const graph = coverageGraph(3)
    write(cacheDir, graph)
    rewriteManifest(cacheDir, (manifest) => {
      manifest.version = 3
    })
    expect(readGraph(cacheDir)).toBeNull()
    const result = store.commit(cacheDir, {
      expected: null,
      expectedDigest: null,
      graph,
    })
    expect(result.status).toBe('committed')
    expect(readGraph(cacheDir)?.testCoverage).toEqual(graph.testCoverage)
    expect(TIA_RUNTIME_STORE_VERSION).toBe(4)
  })

  test('orders records by code unit whatever their insertion order', () => {
    const keys = ['a', 'B', '_', 'é', 'Z', '-', 'a0', 'ä', 'a b', 'A']
    const forward = baseGraph({ results: {}, edges: {}, testEdges: {} })
    for (const key of keys) {
      forward.results[key] = {
        file: 'f',
        fullName: key,
        id: key,
        state: 'passed',
      }
    }
    const backward = baseGraph({ results: {}, edges: {}, testEdges: {} })
    for (const key of [...keys].reverse()) {
      backward.results[key] = {
        file: 'f',
        fullName: key,
        id: key,
        state: 'passed',
      }
    }
    expect(graphGeneration(forward)).toBe(graphGeneration(backward))
    const cacheDir = tempDirectory('tia-seg-')
    write(cacheDir, backward)
    const stored = readGraph(cacheDir)
    expect(Object.keys(stored?.results ?? {})).toEqual(
      Object.keys(stored?.results ?? {}).sort(),
    )
    // Metadata key order is canonical too.
    const shuffled = {
      ...baseGraph(),
      baseline: { workingTree: {}, sha: 'old' },
    }
    expect(graphGeneration(shuffled)).toBe(graphGeneration(baseGraph()))
  })

  test('refuses a segment over the storage limit and keeps the previous state', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const graph = baseGraph()
    write(cacheDir, graph)
    const big = structuredClone(graph)
    big.results.a!.fullName = 'x'.repeat(21 * 1024 * 1024)
    const stored = store.read(cacheDir)
    const failure = capture(() =>
      store.commit(cacheDir, {
        expected: stored.graph,
        expectedDigest: stored.digest,
        graph: big,
      }),
    )
    expect(failure.message).toMatch(
      /TIA runtime results segment \d+ exceeds the storage limit/u,
    )
    expect(readGraph(cacheDir)).toEqual(graph)
  }, 60_000)

  test('refuses a manifest over 1 MiB before the rename', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const graph = baseGraph()
    write(cacheDir, graph)
    const bloated = structuredClone(graph)
    bloated.fingerprint = 'n'.repeat(1024 * 1024)
    const stored = store.read(cacheDir)
    const failure = capture(() =>
      store.commit(cacheDir, {
        expected: stored.graph,
        expectedDigest: stored.digest,
        graph: bloated,
      }),
    )
    expect(failure.message).toBe(
      'TIA runtime state manifest exceeds the storage limit',
    )
    expect(readGraph(cacheDir)).toEqual(graph)
  })

  test('writes only the maps coverage records name', () => {
    const cacheDir = tempDirectory('tia-seg-')
    write(cacheDir, coverageGraph(5))
    expect(Object.keys(readGraph(cacheDir)?.coverageMaps ?? {})).toEqual([
      'shared',
    ])
  })

  test('collects unreferenced objects older than 24 h only', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const graph = largeGraph(300)
    write(cacheDir, graph)
    const objects = join(cacheDir, 'objects')
    const old = new Date(Date.now() - 2 * 24 * 60 * 60 * 1000)
    const names = fs.readDirectory(objects)
    for (const name of names) fs.utimes(join(objects, name), old, old)
    const orphanOld = `${'a'.repeat(64)}.json`
    const orphanYoung = `${'b'.repeat(64)}.json`
    const unrelated = 'notes.json'
    for (const name of [orphanOld, orphanYoung, unrelated]) {
      fs.writeFileString(join(objects, name), '{}')
    }
    fs.utimes(join(objects, orphanOld), old, old)
    fs.utimes(join(objects, unrelated), old, old)

    const next = structuredClone(graph)
    next.results['case-000000']!.state = 'failed'
    const stored = store.read(cacheDir)
    store.commit(cacheDir, {
      expected: stored.graph,
      expectedDigest: stored.digest,
      graph: next,
    })
    const remaining = new Set(fs.readDirectory(objects))
    expect(remaining.has(orphanOld)).toBe(false)
    expect(remaining.has(orphanYoung)).toBe(true)
    expect(remaining.has(unrelated)).toBe(true)
    // Reused objects were touched, so the superseded bucket survives a day
    // after its last reference rather than being deleted at once.
    const current = new Set(
      Object.values(manifestOf(cacheDir).segments)
        .flat()
        .map((r) => `${r.sha256}.json`),
    )
    for (const name of current) {
      const info = fs.stat(join(objects, name))
      expect(Date.now() - info.mtime.getTime()).toBeLessThan(60_000)
    }
    expect(readGraph(cacheDir)).toEqual(next)
  }, 60_000)

  test('removes abandoned temporary files at the start of a commit', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const graph = baseGraph()
    write(cacheDir, graph)
    const leftovers = [
      join(cacheDir, 'state.json.123.00000000-0000-4000-8000-000000000000.tmp'),
      join(
        cacheDir,
        'objects',
        `${'c'.repeat(64)}.json.9.00000000-0000-4000-8000-000000000000.tmp`,
      ),
    ]
    for (const file of leftovers) fs.writeFileString(file, '{"incomplete":')
    fs.writeFileString(join(cacheDir, 'keep.tmp'), 'not ours')
    const stored = store.read(cacheDir)
    store.commit(cacheDir, {
      expected: stored.graph,
      expectedDigest: stored.digest,
      graph: { ...graph, updatedAt: 'later' },
    })
    for (const file of leftovers) expect(fs.exists(file)).toBe(false)
    expect(fs.exists(join(cacheDir, 'keep.tmp'))).toBe(true)
  })

  test('purge removes only state.json', () => {
    const cacheDir = tempDirectory('tia-seg-')
    write(cacheDir, baseGraph())
    fs.makeDirectory(join(cacheDir, 'fragments'))
    store.purge(cacheDir)
    expect(fs.exists(join(cacheDir, 'state.json'))).toBe(false)
    expect(fs.readDirectory(join(cacheDir, 'objects')).length).toBeGreaterThan(
      0,
    )
    expect(fs.exists(join(cacheDir, 'fragments'))).toBe(true)
  })

  test('a copied store directory stays valid', () => {
    const cacheDir = tempDirectory('tia-seg-')
    const graph = coverageGraph(20)
    delete graph.coverageMaps.unused
    write(cacheDir, graph)
    const copy = tempDirectory('tia-seg-copy-')
    fs.copy(cacheDir, join(copy, 'moved'))
    expect(readGraph(join(copy, 'moved'))).toEqual(graph)
  })
})
