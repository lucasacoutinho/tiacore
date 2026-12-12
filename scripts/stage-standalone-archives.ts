import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import {
  chmodSync,
  copyFileSync,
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
import { join, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const repo = fileURLToPath(new URL('..', import.meta.url))
const targets = {
  'linux-x64-gnu': 'x86_64-unknown-linux-gnu',
  'linux-arm64-gnu': 'aarch64-unknown-linux-gnu',
  'darwin-arm64': 'aarch64-apple-darwin',
  'darwin-x64': 'x86_64-apple-darwin',
  'win32-x64-msvc': 'x86_64-pc-windows-msvc',
} as const

type Triple = keyof typeof targets

function readJson(path: string) {
  return JSON.parse(readFileSync(path, 'utf8'))
}

const { version }: { version: string } = readJson(join(repo, 'package.json'))
const python = process.platform === 'win32' ? 'python' : 'python3'

function executable(triple: Triple) {
  return triple === 'win32-x64-msvc' ? 'bin/tiacore.exe' : 'bin/tiacore'
}

function archiveName(triple: Triple) {
  const extension = triple === 'win32-x64-msvc' ? 'zip' : 'tar.gz'
  return `tiacore-v${version}-${targets[triple]}.${extension}`
}

function sha256(path: string) {
  return createHash('sha256').update(readFileSync(path)).digest('hex')
}

function archive(destination: string, artifact: string, triple: Triple) {
  const binary = executable(triple)
  const source = join(artifact, binary)
  const info = statSync(source)
  assert(
    info.isFile() && info.size > 0,
    `Missing or empty native file: ${source}`,
  )
  const directory = mkdtempSync(join(tmpdir(), 'tiacore-archive-'))
  try {
    mkdirSync(join(directory, 'bin'))
    const files = [binary, 'LICENSE', 'NOTICE', 'README.md']
    // Normalize downloaded file modes and timestamps, including for ZIP (1980+).
    const timestamp = new Date('2000-01-01T00:00:00Z')
    for (const file of files) {
      const path = join(directory, file)
      copyFileSync(file === binary ? source : join(repo, file), path)
      chmodSync(path, file === binary ? 0o755 : 0o644)
      utimesSync(path, timestamp, timestamp)
    }
    const name = archiveName(triple)
    const path = join(destination, name)
    if (triple === 'win32-x64-msvc') {
      const zip = `
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], 'w', zipfile.ZIP_DEFLATED) as archive:
    for file in sys.argv[2:]:
        archive.write(file)
`
      execFileSync(python, ['-c', zip, path, ...files], {
        cwd: directory,
        env: { ...process.env, TZ: 'UTC' },
      })
    } else {
      execFileSync('tar', ['-czf', path, ...files], { cwd: directory })
    }
    console.log(`${name}: ${statSync(path).size} bytes`)
    return name
  } finally {
    rmSync(directory, { force: true, recursive: true })
  }
}

function stage(
  destination: string,
  artifact: (triple: Triple) => string,
  triples: Triple[],
  pythonDist?: string,
) {
  const napi: { targets: string[] } = readJson(
    join(repo, 'crates/tiacore-napi/napi.json'),
  )
  assert.deepEqual(Object.values(targets).sort(), napi.targets.sort())
  mkdirSync(destination, { recursive: true })
  const files = triples.map((triple) =>
    archive(destination, artifact(triple), triple),
  )
  if (pythonDist) {
    for (const file of readdirSync(pythonDist)) {
      if (!file.endsWith('.whl') && !file.endsWith('.tar.gz')) continue
      assert(!files.includes(file), `Duplicate release asset: ${file}`)
      copyFileSync(join(pythonDist, file), join(destination, file))
      files.push(file)
    }
  }
  const sums = files
    .sort()
    .map((file) => `${sha256(join(destination, file))}  ${file}\n`)
  writeFileSync(join(destination, 'SHA256SUMS.txt'), sums.join(''))
}

function smoke() {
  const triple = `${process.platform}-${process.arch}${process.platform === 'linux' ? '-gnu' : process.platform === 'win32' ? '-msvc' : ''}`
  assert(Object.hasOwn(targets, triple), `Unsupported host: ${triple}`)
  const host = triple as Triple
  const directory = mkdtempSync(join(tmpdir(), 'tiacore-standalone-'))
  try {
    stage(directory, () => join(repo, 'native'), [host])
    const name = archiveName(host)
    const path = join(directory, name)
    assert.equal(
      readFileSync(join(directory, 'SHA256SUMS.txt'), 'utf8'),
      `${sha256(path)}  ${name}\n`,
    )
    const cwd = join(directory, 'extracted')
    mkdirSync(cwd)
    if (host === 'win32-x64-msvc') {
      execFileSync(python, ['-m', 'zipfile', '-e', path, cwd])
    } else {
      execFileSync('tar', ['-xzf', path], { cwd })
    }
    const cli = join(cwd, executable(host))
    const options = { cwd, env: { ...process.env, PATH: '' }, timeout: 30_000 }
    assert.equal(
      execFileSync(cli, ['--version'], options).toString().trim(),
      version,
    )
    execFileSync(cli, ['doctor'], options)

    if (process.platform !== 'win32') {
      const installDir = join(directory, 'installed')
      execFileSync('sh', [join(repo, 'scripts/install.sh')], {
        cwd: directory,
        env: {
          ...process.env,
          TIACORE_VERSION: `v${version}`,
          TIACORE_INSTALL_DIR: installDir,
          TIACORE_RELEASE_BASE_URL: pathToFileURL(directory).href,
        },
        stdio: 'inherit',
      })
      assert.equal(sha256(join(installDir, 'tiacore')), sha256(cli))
    }
    console.log(`Standalone archive smoke passed for ${host}`)
  } finally {
    rmSync(directory, { force: true, recursive: true })
  }
}

const [mode, destination, flag, artifacts, pythonFlag, pythonDist, extra] =
  process.argv.slice(2)
if (mode === '--smoke' && destination === undefined) {
  smoke()
} else if (
  mode === '--stage' &&
  destination &&
  flag === '--artifacts' &&
  artifacts &&
  (pythonFlag === undefined ||
    (pythonFlag === '--python-dist' && pythonDist)) &&
  extra === undefined
) {
  stage(
    resolve(destination),
    (triple) => resolve(artifacts, `native-${targets[triple]}`),
    Object.keys(targets) as Triple[],
    pythonDist,
  )
} else {
  throw new Error(
    'Usage: stage-standalone-archives.ts --smoke | --stage <dir> --artifacts <dir> [--python-dist <dir>]',
  )
}
