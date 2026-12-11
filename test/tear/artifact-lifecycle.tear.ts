import { execFileSync } from 'node:child_process'
import { createHash, createPrivateKey, createPublicKey } from 'node:crypto'
import {
  cpSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, join } from 'node:path'
import { isDeepStrictEqual } from 'node:util'

import { assert, choice, host, test } from '@anomaly/tear/mbt'
import { strFromU8, strToU8, unzipSync, zipSync } from 'fflate'

import type { TiaArtifactManifestV1 } from '../../src/entries/artifacts.ts'
import {
  core,
  createWorkspace,
  observeSelection,
  runner,
  sources,
  writeSource,
  type Source,
} from './workspace.ts'

const {
  createFilesystemArtifactSink,
  tia: artifactPublisher,
}: typeof import('../../src/entries/artifacts.ts') = await import(
  new URL('../../dist/entries/artifacts.js', import.meta.url).href
)

// RFC 8032 test-vector seed, encoded as PKCS#8 for the real Ed25519 signer.
const privateKey = createPrivateKey({
  key: Buffer.from(
    '302e020100300506032b6570042204209d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60',
    'hex',
  ),
  format: 'der',
  type: 'pkcs8',
})
const keyId = 'tear-fixture'
const signing = {
  keyId,
  privateKey: privateKey.export({ format: 'pem', type: 'pkcs8' }).toString(),
}
const trust = {
  allowUnsigned: false,
  publicKeys: {
    [keyId]: createPublicKey(privateKey)
      .export({ format: 'pem', type: 'spki' })
      .toString(),
  },
}
const old = new Date('2000-01-01T00:00:00Z')
const graphEntry = `${runner}/graph.json`
const attestationEntry = `${runner}/attestation.json`

type ArchiveKind = 'signed' | 'unsigned' | 'tampered'
type Action =
  | { type: 'publishSigned' }
  | { type: 'publishUnsigned' }
  | { type: 'tamperLatestArchive'; part: 'graph' | 'signature' }
  | { type: 'advanceClockAndPrune' }
  | { type: 'restoreAndSelect'; file: Source }

interface Trial {
  root: string
  publisher: string
  consumer: string
  directory: string
  cacheDir: string
  baselineSha: string
  publications: number
  graph: Uint8Array | null
  latest: string | null
}

function git(root: string, ...args: string[]): void {
  execFileSync(
    'git',
    [
      '-c',
      'commit.gpgSign=false',
      '-c',
      'core.autocrlf=false',
      '-c',
      'gc.auto=0',
      '-c',
      'maintenance.auto=false',
      ...args,
    ],
    {
      cwd: root,
      env: {
        ...process.env,
        GIT_CONFIG_NOSYSTEM: '1',
        GIT_CONFIG_GLOBAL: join(root, 'nonexistent.gitconfig'),
        GIT_AUTHOR_NAME: 'Tear Fixture',
        GIT_COMMITTER_NAME: 'Tear Fixture',
        GIT_AUTHOR_EMAIL: 'tear@example.invalid',
        GIT_COMMITTER_EMAIL: 'tear@example.invalid',
        GIT_AUTHOR_DATE: old.toISOString(),
        GIT_COMMITTER_DATE: old.toISOString(),
      },
      stdio: 'pipe',
    },
  )
}

const digest = (bytes: Uint8Array) =>
  createHash('sha256').update(bytes).digest('hex')

async function publishSigned(trial: Trial): Promise<void> {
  const id = `tear-${++trial.publications}`
  const receipt = await artifactPublisher({
    artifactId: id,
    cacheDir: trial.cacheDir,
    filesystem: {
      directory: trial.directory,
      retention: { keep: 8, maxAgeDays: 1 },
    },
    root: trial.publisher,
    runId: id,
    runner,
    signing,
  }).publish()
  const archive = join(trial.directory, basename(receipt.artifactUrl))
  const bytes = readFileSync(archive)
  const manifest: TiaArtifactManifestV1 = JSON.parse(
    readFileSync(join(trial.directory, 'manifest.json'), 'utf8'),
  )
  assert(
    receipt.baselineSha === trial.baselineSha &&
      receipt.keyId === keyId &&
      receipt.sha256 === digest(bytes) &&
      manifest.artifacts.some(
        (item) => item.id === id && item.sha256 === receipt.sha256,
      ),
    'artifact-publication-receipt',
  )
  const entries = unzipSync(bytes)
  const graph = entries[graphEntry]
  assert(graph && entries[attestationEntry], 'artifact-signed-entries')
  trial.graph = graph
  trial.latest = archive
}

async function publishUnsigned(trial: Trial): Promise<void> {
  assert(trial.graph !== null, 'artifact-unsigned-needs-published-graph')
  // The publisher always signs. Put the same portable graph without its
  // attestation through the filesystem sink to isolate the trust decision.
  const body = zipSync(
    {
      [graphEntry]: trial.graph,
      'fixture-id.txt': strToU8(String(++trial.publications)),
    },
    { mtime: old },
  )
  const sha256 = digest(body)
  const key = `tiacore-${sha256.slice(0, 24)}.zip`
  const sink = createFilesystemArtifactSink({
    directory: trial.directory,
    retention: false,
  })
  await sink.put({ body, contentType: 'application/zip', key, sha256 })
  trial.latest = join(trial.directory, key)
}

function tamperLatestArchive(
  trial: Trial,
  path: string,
  part: 'graph' | 'signature',
): void {
  const entries = unzipSync(readFileSync(path))
  const graph = entries[graphEntry]
  const attestation = entries[attestationEntry]
  assert(graph && attestation, 'artifact-tamper-needs-signed-entries')
  if (part === 'graph') {
    // JSON and ZIP stay valid, but the archive no longer matches the claim.
    entries[graphEntry] = strToU8(` ${strFromU8(graph)}`)
  } else {
    const edited: { signature: string } = JSON.parse(strFromU8(attestation))
    edited.signature =
      (edited.signature.startsWith('A') ? 'B' : 'A') + edited.signature.slice(1)
    entries[attestationEntry] = strToU8(JSON.stringify(edited))
  }
  writeFileSync(path, zipSync(entries, { mtime: old }))
  trial.latest = path
}

async function advanceClockAndPrune(trial: Trial): Promise<number> {
  // Age the files past the retention window instead of sleeping or changing
  // the host clock. Publishing a new manifest triggers native pruning.
  const previous = readdirSync(trial.directory).filter((name) =>
    /^tiacore-[a-f\d]{24}\.zip$/u.test(name),
  )
  for (const name of previous) utimesSync(join(trial.directory, name), old, old)
  const unrelated = join(trial.directory, 'unrelated.zip')
  writeFileSync(unrelated, 'leave this file alone')
  utimesSync(unrelated, old, old)
  await publishSigned(trial)
  assert(
    previous.length > 0 &&
      previous.every((name) => !existsSync(join(trial.directory, name))),
    'artifact-retention-aged-archive',
  )
  assert(existsSync(unrelated), 'artifact-retention-unrelated-file')
  return previous.length
}

async function restoreAndSelect(trial: Trial, file: Source, kind: ArchiveKind) {
  assert(trial.latest !== null, 'artifact-restore-needs-archive')
  for (const root of [trial.publisher, trial.consumer]) {
    for (const source of sources)
      writeSource(root, source, Number(source === file))
  }
  const consumer = core(trial.consumer, {
    artifacts: { provider: 'filesystem', paths: [trial.latest] },
    artifactTrust: trust,
  })
  rmSync(consumer.cacheDir, { recursive: true, force: true })
  const { baseline, ...selection } = await consumer.prepare()
  if (kind === 'signed') {
    assert(
      baseline.origin === 'artifact' && baseline.sha === trial.baselineSha,
      'artifact-signed-restore',
      baseline.reason,
    )
    const { baseline: publisherBaseline, ...publisher } = await core(
      trial.publisher,
    ).prepare()
    assert(
      publisherBaseline.origin === 'local' &&
        publisher.mode === 'replay' &&
        publisher.affectedTestIds.length > 0,
      'artifact-publisher-selective-plan',
    )
    assert(
      isDeepStrictEqual(selection, publisher),
      'artifact-selective-plan-diff',
      `changed ${file}; publisher selected ${publisher.affectedTestIds.join(',')}, consumer selected ${selection.affectedTestIds.join(',')}`,
    )
  } else {
    assert(
      baseline.origin === 'none' &&
        selection.mode === 'record' &&
        selection.graph === null &&
        !existsSync(join(consumer.cacheDir, 'state.json')),
      'artifact-untrusted-restore',
      `${kind} archive produced ${baseline.origin}/${selection.mode}`,
    )
    assert(
      baseline.reason === 'no provider returned a trusted compatible artifact',
      'artifact-trust-was-not-evaluated',
      baseline.reason,
    )
  }
  return { kind, mode: selection.mode, selected: selection.affectedTestIds }
}

const app = host<Trial, Action & { latest: ArchiveKind | null }>({
  async open() {
    const root = mkdtempSync(join(tmpdir(), 'tia-tear-artifacts-'))
    try {
      const publisher = join(root, 'publisher')
      const consumer = join(root, 'consumer')
      createWorkspace(publisher)
      git(publisher, 'init', '--quiet', '--template=')
      git(publisher, 'add', '.')
      git(publisher, 'commit', '--quiet', '-m', 'initial fixture')
      cpSync(publisher, consumer, { recursive: true })

      const runtime = core(publisher)
      const plan = await runtime.prepare()
      const { observations, whole } = observeSelection(publisher, plan)
      const graph = await runtime.commit(observations, whole)
      assert(
        graph?.complete &&
          graph.baseline.source === 'git' &&
          graph.baseline.sha,
        'artifact-publisher-baseline',
      )
      return {
        root,
        publisher,
        consumer,
        directory: join(root, 'artifacts'),
        cacheDir: runtime.cacheDir,
        baselineSha: graph.baseline.sha,
        publications: 0,
        graph: null,
        latest: null,
      }
    } catch (error) {
      rmSync(root, { recursive: true, force: true })
      throw error
    }
  },
  async act(trial, action) {
    switch (action.type) {
      case 'publishSigned':
        return publishSigned(trial)
      case 'publishUnsigned':
        return publishUnsigned(trial)
      case 'tamperLatestArchive':
        assert(trial.latest, 'artifact-tamper-needs-archive')
        return tamperLatestArchive(trial, trial.latest, action.part)
      case 'advanceClockAndPrune':
        return { removed: await advanceClockAndPrune(trial) }
      case 'restoreAndSelect':
        assert(action.latest, 'artifact-restore-needs-kind')
        return restoreAndSelect(trial, action.file, action.latest)
    }
  },
  close({ root }) {
    rmSync(root, { recursive: true, force: true })
  },
})

const hosts = { app }

export default test<Action, { latest: ArchiveKind | null }, typeof hosts>({
  id: 'artifact_publish_restore_lifecycle',
  hosts,
  maxSteps: 20,
  state: () => ({ latest: null }),
  choices({ step, state }) {
    const signed = choice({ type: 'publishSigned' })
    const unsigned = choice({ type: 'publishUnsigned' })
    const prune = choice({ type: 'advanceClockAndPrune' })
    const tamper = [
      choice({ type: 'tamperLatestArchive', part: 'graph' }),
      choice({ type: 'tamperLatestArchive', part: 'signature' }),
    ]
    const restore = sources.map((file) =>
      choice({ type: 'restoreAndSelect', file }),
    )
    // Exercise baseline restore, both rejection paths and pruning in every
    // trial before mixing actions against the evolving archive inventory.
    switch (step) {
      case 1:
      case 5:
        return [signed]
      case 2:
      case 4:
      case 7:
      case 9:
        return restore
      case 3:
        return [unsigned]
      case 6:
        return tamper
      case 8:
        return [prune]
      default:
        return [
          signed,
          unsigned,
          prune,
          ...restore,
          ...(state.latest === 'signed' ? tamper : []),
        ]
    }
  },
  act({ state, hosts: { app: target } }, action) {
    target.send({ ...action, latest: state.latest })
    switch (action.type) {
      case 'publishSigned':
      case 'advanceClockAndPrune':
        state.latest = 'signed'
        break
      case 'publishUnsigned':
        state.latest = 'unsigned'
        break
      case 'tamperLatestArchive':
        state.latest = 'tampered'
        break
    }
  },
})
