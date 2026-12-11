import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { VERSION } from '../src/core/version.ts'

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

function writeJson(path: string, data: unknown) {
  writeFileSync(path, JSON.stringify(data, null, 2) + '\n')
}

const rootManifest: {
  name: string
  version: string
  files: string[]
  peerDependencies: Record<string, string>
} = readJson(join(repo, 'package.json'))

function addon(triple: Triple) {
  return `index.${triple}.node`
}

function executable(triple: Triple) {
  return triple === 'win32-x64-msvc' ? 'bin/tiacore.exe' : 'bin/tiacore'
}

function stage(
  destination: string,
  artifact: (triple: Triple) => string,
  triples: Triple[],
) {
  assert.equal(rootManifest.version, VERSION)
  const napi: { targets: string[] } = readJson(
    join(repo, 'crates/tiacore-napi/napi.json'),
  )
  assert.deepEqual(Object.values(targets).sort(), napi.targets.sort())
  const optionalDependencies: Record<string, string> = {}
  for (const triple of Object.keys(targets) as Triple[]) {
    const packageName = `${rootManifest.name}-${triple}`
    const manifestPath = join(repo, 'npm', triple, 'package.json')
    const manifest = readJson(manifestPath)
    assert.equal(manifest.name, packageName, manifestPath)
    assert.equal(manifest.version, VERSION, manifestPath)
    optionalDependencies[packageName] = VERSION
    if (!triples.includes(triple)) continue

    const directory = join(destination, 'npm', triple)
    mkdirSync(join(directory, 'bin'), { recursive: true })
    cpSync(manifestPath, join(directory, 'package.json'))
    for (const file of ['LICENSE', 'NOTICE']) {
      cpSync(join(repo, file), join(directory, file))
    }
    for (const file of [addon(triple), executable(triple)]) {
      const source = join(artifact(triple), file)
      const info = statSync(source)
      assert(
        info.isFile() && info.size > 0,
        `Missing or empty native file: ${source}`,
      )
      cpSync(source, join(directory, file))
    }
    chmodSync(join(directory, executable(triple)), 0o755)
  }
  const dist = join(repo, 'dist')
  assert(
    !readdirSync(dist, { recursive: true, encoding: 'utf8' }).some((path) =>
      path.endsWith('.node'),
    ),
    'Run npm run build to produce dist without native binaries',
  )
  assert(!existsSync(join(dist, 'native/bin')), 'dist contains a native CLI')
  const root = join(destination, 'root')
  mkdirSync(root, { recursive: true })
  for (const file of rootManifest.files) {
    cpSync(join(repo, file), join(root, file), { recursive: true })
  }
  writeJson(join(root, 'package.json'), {
    ...rootManifest,
    optionalDependencies,
  })
}

function run(command: string, args: string[], cwd: string, env = process.env) {
  return execFileSync(command, args, {
    cwd,
    env,
    encoding: 'utf8',
    timeout: 30_000,
  })
}

function npm(args: string[], cwd: string) {
  const cli = process.env['npm_execpath']
  return cli === undefined
    ? run('npm', args, cwd)
    : run(process.execPath, [cli, ...args], cwd)
}

interface Tarball {
  filename: string
  integrity: string
  size: number
  files: { path: string }[]
}

function pack(directory: string, cwd: string) {
  const [tarball]: [Tarball] = JSON.parse(
    npm(['pack', directory, '--json', '--ignore-scripts', '--offline'], cwd),
  )
  return tarball
}

function installOffline(
  project: string,
  packages: { directory: string; tarball: Tarball }[],
) {
  // npm ci caches tarballs by integrity. A fresh cache has no registry metadata
  // for resolving ranges, so use the checkout's locked production dependencies.
  const lock: {
    lockfileVersion: number
    packages: Record<
      string,
      { dev?: boolean; peer?: boolean; [key: string]: unknown }
    >
  } = readJson(join(repo, 'package-lock.json'))
  const lockedPackages = Object.fromEntries(
    Object.entries(lock.packages).filter(
      ([path, entry]) => path !== '' && !entry.dev && !entry.peer,
    ),
  )
  const dependencies: Record<string, string> = {}
  for (const { directory, tarball } of packages) {
    const manifest = readJson(join(directory, 'package.json'))
    const resolved = `file:../${tarball.filename}`
    dependencies[manifest.name] = resolved
    lockedPackages[`node_modules/${manifest.name}`] = {
      version: manifest.version,
      resolved,
      integrity: tarball.integrity,
      dependencies: manifest.dependencies,
      optionalDependencies: manifest.optionalDependencies,
      os: manifest.os,
      cpu: manifest.cpu,
      libc: manifest.libc,
      bin: manifest.bin,
    }
  }
  mkdirSync(project)
  writeJson(join(project, 'package.json'), { private: true, dependencies })
  writeJson(join(project, 'package-lock.json'), {
    lockfileVersion: lock.lockfileVersion,
    packages: { '': { dependencies }, ...lockedPackages },
  })
  npm(
    [
      'install',
      '--offline',
      '--ignore-scripts',
      '--legacy-peer-deps',
      '--no-audit',
    ],
    project,
  )
}

function smoke() {
  const triple = `${process.platform}-${process.arch}${process.platform === 'linux' ? '-gnu' : process.platform === 'win32' ? '-msvc' : ''}`
  assert(Object.hasOwn(targets, triple), `Unsupported host: ${triple}`)
  const host = triple as Triple
  const directory = mkdtempSync(join(tmpdir(), 'tiacore-packages-'))
  try {
    execFileSync(process.execPath, ['build.mjs'], {
      cwd: repo,
      stdio: 'inherit',
    })
    stage(directory, () => join(repo, 'native'), [host])
    const rootDirectory = join(directory, 'root')
    const platformDirectory = join(directory, 'npm', host)
    const root = pack(rootDirectory, directory)
    const platform = pack(platformDirectory, directory)
    assert(root.size < 2_000_000, `Root tarball is ${root.size} bytes`)
    assert(
      !root.files.some(({ path }) => path.endsWith('.node')),
      'Root tarball contains a native addon',
    )
    assert.deepEqual(
      platform.files.map(({ path }) => path).sort(),
      [
        'LICENSE',
        'NOTICE',
        addon(host),
        executable(host),
        'package.json',
      ].sort(),
    )
    console.log(`${rootManifest.name}: ${root.size} bytes`)
    console.log(`${rootManifest.name}-${host}: ${platform.size} bytes`)

    const project = join(directory, 'install')
    installOffline(project, [
      { directory: rootDirectory, tarball: root },
      { directory: platformDirectory, tarball: platform },
    ])
    const packageName = `${rootManifest.name}-${host}`
    const modules = join(project, 'node_modules')
    for (const peer of Object.keys(rootManifest.peerDependencies)) {
      assert(
        !existsSync(join(modules, peer)),
        `Unexpected optional peer: ${peer}`,
      )
    }

    const cli = join(modules, packageName, executable(host))
    const verification = `
      import assert from 'node:assert/strict'
      import { createRequire } from 'node:module'
      import { normalizeProtocolPath, resolveNativeCliPath } from ${JSON.stringify(rootManifest.name + '/core')}
      const require = createRequire(import.meta.url)
      assert.equal(normalizeProtocolPath('./src/example.ts'), 'src/example.ts')
      assert(require.cache[require.resolve(${JSON.stringify(packageName)})])
      assert.equal(resolveNativeCliPath(), require.resolve(${JSON.stringify(packageName + '/bin')}))
    `
    const env = { ...process.env }
    delete env['TIACORE_NATIVE_BINDING']
    delete env['TIACORE_NATIVE_CLI']
    run(
      process.execPath,
      ['--input-type=module', '--eval', verification],
      project,
      env,
    )
    assert.equal(
      npm(
        ['exec', '--offline', '--no', '--', 'tiacore', '--version'],
        project,
      ).trim(),
      VERSION,
    )
    assert.equal(
      JSON.parse(
        npm(
          ['exec', '--offline', '--no', '--', 'tiacore', 'doctor', '--json'],
          project,
        ),
      ).ok,
      true,
    )

    const nativeEnv = { ...env, PATH: '' }
    assert.equal(run(cli, ['--version'], project, nativeEnv).trim(), VERSION)
    assert.equal(
      JSON.parse(run(cli, ['doctor', '--json'], project, nativeEnv)).ok,
      true,
    )
    const fixture = readJson(
      join(repo, 'docs/protocol/conformance/protocol/v1/plans.json'),
    )
    const vector = fixture.vectors[0]
    writeJson(join(project, 'graph.json'), fixture.graph)
    writeJson(join(project, 'catalog.json'), fixture.catalog)
    writeJson(join(project, 'changes.json'), { files: vector.changes })
    const plan = run(
      cli,
      [
        'protocol',
        'plan',
        '--graph',
        'graph.json',
        '--catalog',
        'catalog.json',
        '--changes',
        'changes.json',
        '--environment-fingerprint',
        vector.environmentFingerprint,
        '--fingerprint',
        vector.fingerprint,
      ],
      project,
      nativeEnv,
    )
    assert.deepEqual(JSON.parse(plan), vector.expected)
    console.log(`Offline package smoke passed for ${host}`)
  } finally {
    rmSync(directory, { force: true, recursive: true })
  }
}

const [mode, destination, flag, artifacts, extra] = process.argv.slice(2)
if (mode === '--smoke' && destination === undefined) {
  smoke()
} else if (
  mode === '--stage' &&
  destination &&
  flag === '--artifacts' &&
  artifacts &&
  extra === undefined
) {
  stage(
    resolve(destination),
    (triple) => resolve(artifacts, `native-${targets[triple]}`),
    Object.keys(targets) as Triple[],
  )
} else {
  throw new Error(
    'Usage: stage-platform-packages.ts --smoke | --stage <dir> --artifacts <dir>',
  )
}
