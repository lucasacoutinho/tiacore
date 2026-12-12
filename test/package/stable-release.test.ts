import { spawnSync } from 'node:child_process'
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'

import { describe, expect, test } from 'vitest'

import {
  TIA_ARTIFACT_ATTESTATION_VERSION,
  TIA_ARTIFACT_MANIFEST_VERSION,
} from '../../src/core/artifacts.ts'
import { TIA_ADAPTER_CONFORMANCE_VERSION } from '../../src/core/conformance.ts'
import { TIA_PROTOCOL_VERSION } from '../../src/core/protocol.ts'
import { VERSION } from '../../src/core/version.ts'
import {
  TIA_VERIFICATION_RECEIPT_VERSION,
  TIA_VERIFICATION_SNAPSHOT_VERSION,
} from '../../src/core/verification.ts'
import { TIA_TYPESCRIPT_ADAPTER_VERSION } from '../../src/runners/adapter/types.ts'

// The release contract of the manifest:
// - `@types/istanbul-lib-coverage` and `@types/istanbul-lib-instrument` are
//   development dependencies only, because no public declaration references
//   those packages;
// - the exports are the ESM-only `dist/entries/*` layout;
// - the toolchain is pinned exactly.

interface PackageManifest {
  bin: Record<string, string>
  dependencies: Record<string, string>
  devDependencies: Record<string, string>
  engines: Record<string, string>
  exports: Record<string, string | Record<string, string>>
  files: string[]
  license: string
  main?: string
  module?: string
  name: string
  optionalDependencies?: Record<string, string>
  peerDependencies: Record<string, string>
  sideEffects: boolean
  type: string
  types: string
  version: string
}

interface JsonSchema {
  properties: Record<string, { const?: unknown }>
}

const root = process.cwd()

function json<T>(path: string): T {
  return JSON.parse(readFileSync(join(root, path), 'utf8'))
}

/** Files that name a version for a package in some language, other than package.json. */
const versionManifestNames = new Set([
  'Cargo.toml',
  'Gemfile',
  'build.gradle',
  'build.gradle.kts',
  'composer.json',
  'go.mod',
  'mix.exs',
  'pom.xml',
  'pyproject.toml',
  'setup.cfg',
  'setup.py',
])

/** Tracked manifests of the workspace, leaving out test fixtures and test data. */
function trackedManifests(): string[] {
  const listed = spawnSync('git', ['ls-files', '-z'], {
    cwd: root,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  })
  if (listed.error !== undefined) throw listed.error
  return listed.stdout
    .split('\0')
    .filter(
      (path) =>
        !path.startsWith('test/fixtures/') &&
        !path.includes('/tests/fixtures/') &&
        !path.includes('/testdata/') &&
        (versionManifestNames.has(path.split('/').at(-1) ?? '') ||
          path.endsWith('.gemspec')),
    )
    .toSorted()
}

function pep440Version(version: string): string {
  return version
    .replace(/-alpha\.(\d+)$/u, 'a$1')
    .replace(/-beta\.(\d+)$/u, 'b$1')
    .replace(/-rc\.(\d+)$/u, 'rc$1')
}

const specifierPattern = /(?:from\s+|import\()\s*['"]([^'"]+)['"]/gu

/** Every bare module specifier the public declaration files of the package reach. */
function publicDeclarationPackages(manifest: PackageManifest): Set<string> {
  const packages = new Set<string>()
  const seen = new Set<string>()
  const pending = Object.values(manifest.exports).flatMap((target) =>
    typeof target === 'string' || target['types'] === undefined
      ? []
      : [resolve(root, target['types'])],
  )
  while (pending.length > 0) {
    const file = pending.pop()
    if (file === undefined || seen.has(file)) continue
    seen.add(file)
    for (const match of readFileSync(file, 'utf8').matchAll(specifierPattern)) {
      const specifier = match[1] ?? ''
      if (!specifier.startsWith('.')) {
        packages.add(specifier)
        continue
      }
      // Emitted declarations keep the `.ts` spelling of relative imports.
      const target = resolve(dirname(file), specifier).replace(
        /\.(?:js|ts)$/u,
        '.d.ts',
      )
      if (existsSync(target)) pending.push(target)
    }
  }
  return packages
}

describe('stable release contract', () => {
  test('keeps package release version aligned', () => {
    const packageJson = json<PackageManifest>('package.json')

    expect(Object.keys(packageJson.dependencies).sort()).toEqual([
      'istanbul-lib-coverage',
      'istanbul-lib-instrument',
      'istanbul-lib-report',
      'istanbul-reports',
    ])
    expect(
      Object.keys(packageJson.devDependencies).filter(
        (name) => name === 'effect' || name.startsWith('@effect/'),
      ),
    ).toEqual([])
    expect(packageJson).toMatchObject({
      devDependencies: {
        '@types/istanbul-lib-coverage': '^2.0.6',
        '@types/istanbul-lib-instrument': '^1.7.8',
      },
      license: 'Apache-2.0',
      name: '@lucasacoutinho/tiacore',
      version: VERSION,
    })
    expect(VERSION).toBe('3.0.0-rc.2')
  })

  test('keeps the lockfile at the package version', () => {
    const packageJson = json<PackageManifest>('package.json')
    const lock = json<{
      packages: Record<string, { version?: string }>
      version: string
    }>('package-lock.json')

    expect(lock.version).toBe(packageJson.version)
    expect(lock.packages['']?.version).toBe(packageJson.version)
  })

  test('accounts for every language manifest that could carry a version', () => {
    const manifests = trackedManifests()
    const expected = manifests.filter(
      (path) =>
        path === 'Cargo.toml' ||
        /^crates\/[^/]+\/Cargo\.toml$/u.test(path) ||
        path === 'go.mod' ||
        path === 'sdks/python/pyproject.toml',
    )
    expect(manifests).toEqual(expected)
    expect(manifests).toContain('Cargo.toml')
    expect(manifests).toContain('go.mod')
    expect(manifests).toContain('sdks/python/pyproject.toml')

    const goMod = readFileSync(join(root, 'go.mod'), 'utf8')
    expect(goMod.split(/\r?\n/u)).toContain(
      `module github.com/lucasacoutinho/tiacore/v${VERSION.split('.')[0]}`,
    )
    const workspaceToml = readFileSync(join(root, 'Cargo.toml'), 'utf8')
    expect(workspaceToml).toMatch(
      new RegExp(`version\\s*=\\s*"${VERSION.replaceAll('.', '\\.')}"`, 'u'),
    )
    const pyproject = readFileSync(
      join(root, 'sdks/python/pyproject.toml'),
      'utf8',
    )
    expect(pyproject).toMatch(
      new RegExp(
        `version\\s*=\\s*"${pep440Version(VERSION).replaceAll('.', '\\.')}"`,
        'u',
      ),
    )
    for (const path of manifests) {
      if (!path.startsWith('crates/')) continue
      const crateToml = readFileSync(join(root, path), 'utf8')
      expect(crateToml, path).toMatch(/version\.workspace\s*=\s*true/u)
    }
  })

  test('ships declaration types only for packages a consumer installs', () => {
    const packageJson = json<PackageManifest>('package.json')
    const referenced = publicDeclarationPackages(packageJson)

    expect(referenced.has('istanbul-lib-coverage')).toBe(false)
    expect(referenced.has('istanbul-lib-instrument')).toBe(false)
  })

  test('freezes the supported package entry points', () => {
    const packageJson = json<PackageManifest>('package.json')

    expect(Object.keys(packageJson.exports).sort()).toEqual([
      '.',
      './adapter',
      './artifacts',
      './bun',
      './conformance',
      './core',
      './evidence',
      './node',
      './package.json',
      './playwright',
      './playwright/reporter',
      './protocol',
      './verification',
      './vitest',
      './workspace',
    ])
    expect(packageJson.files).toEqual(
      expect.arrayContaining([
        'dist',
        'docs',
        'README.md',
        'CHANGELOG.md',
        'LICENSE',
        'SECURITY.md',
      ]),
    )
  })

  test('maps every entry point to an ESM file and declaration under dist/entries', () => {
    const packageJson = json<PackageManifest>('package.json')

    for (const [subpath, target] of Object.entries(packageJson.exports)) {
      if (subpath === './package.json') {
        expect(target).toBe('./package.json')
        continue
      }
      expect(typeof target).toBe('object')
      if (typeof target === 'string') continue
      const name =
        subpath === '.' ? 'index' : subpath.slice(2).replaceAll('/', '-')
      expect(target, subpath).toEqual({
        default: `./dist/entries/${name}.js`,
        types: `./dist/entries/${name}.d.ts`,
      })
      expect(existsSync(join(root, target['default'] ?? '')), subpath).toBe(
        true,
      )
      expect(existsSync(join(root, target['types'] ?? '')), subpath).toBe(true)
    }
    expect(packageJson.bin).toEqual({ tiacore: 'dist/entries/cli.js' })
    expect(existsSync(join(root, 'dist/entries/cli.js'))).toBe(true)
    expect(packageJson.types).toBe('./dist/entries/index.d.ts')
  })

  test('builds both host binaries outside the published root files', () => {
    const { arch, platform } = process
    const suffix =
      platform === 'linux' ? '-gnu' : platform === 'win32' ? '-msvc' : ''
    const addon = `native/index.${platform}-${arch}${suffix}.node`
    const cli =
      platform === 'win32' ? 'native/bin/tiacore.exe' : 'native/bin/tiacore'
    for (const file of [addon, cli]) {
      expect(statSync(join(root, file)).size, file).toBeGreaterThan(0)
    }
    expect(
      readdirSync(join(root, 'dist'), {
        recursive: true,
        encoding: 'utf8',
      }).filter((path) => path.endsWith('.node')),
    ).toEqual([])
    expect(existsSync(join(root, 'dist/native/bin'))).toBe(false)
    const manifest = json<PackageManifest>('package.json')
    expect(manifest.files).not.toContain('native')
    expect(manifest.optionalDependencies).toBeUndefined()
  })

  test('describes every napi-rs target as a version-matched npm package', () => {
    const platforms = [
      ['x86_64-unknown-linux-gnu', 'linux-x64-gnu', 'linux', 'x64'],
      ['aarch64-unknown-linux-gnu', 'linux-arm64-gnu', 'linux', 'arm64'],
      ['aarch64-apple-darwin', 'darwin-arm64', 'darwin', 'arm64'],
      ['x86_64-apple-darwin', 'darwin-x64', 'darwin', 'x64'],
      ['x86_64-pc-windows-msvc', 'win32-x64-msvc', 'win32', 'x64'],
    ]
    expect(
      json<{ targets: string[] }>(
        'crates/tiacore-napi/napi.json',
      ).targets.toSorted(),
    ).toEqual(platforms.map(([target]) => target).toSorted())
    expect(readdirSync(join(root, 'npm')).toSorted()).toEqual(
      platforms.map(([, triple]) => triple).toSorted(),
    )
    const manifest = json<PackageManifest>('package.json')
    for (const [, triple, os, cpu] of platforms) {
      const platform = json<PackageManifest & { libc?: string[] }>(
        `npm/${triple}/package.json`,
      )
      const addon = `index.${triple}.node`
      const cli = os === 'win32' ? 'bin/tiacore.exe' : 'bin/tiacore'
      expect(platform, triple).toMatchObject({
        name: `${manifest.name}-${triple}`,
        version: VERSION,
        license: manifest.license,
        engines: manifest.engines,
        os: [os],
        cpu: [cpu],
        main: addon,
        files: ['NOTICE', addon, cli],
        publishConfig: { access: 'public' },
      })
      expect(platform.libc, triple).toEqual(
        os === 'linux' ? ['glibc'] : undefined,
      )
      expect(platform.exports, triple).toEqual({
        '.': `./${addon}`,
        './bin': `./${cli}`,
        './package.json': './package.json',
      })
    }
  })

  test('is ESM only and runs on Node 22.12 or newer', () => {
    const packageJson = json<PackageManifest>('package.json')

    expect(packageJson.type).toBe('module')
    expect(packageJson.sideEffects).toBe(false)
    expect(packageJson.main).toBeUndefined()
    expect(packageJson.module).toBeUndefined()
    expect(JSON.stringify(packageJson.exports)).not.toMatch(
      /"require"|\.cjs|\.cts/u,
    )
    expect(packageJson.engines).toEqual({ node: '^22.12.0 || >=24.0.0' })
  })

  test('uses the current compiler and bundler without narrowing Vite support', () => {
    const packageJson = json<PackageManifest>('package.json')

    expect(packageJson.devDependencies).toMatchObject({
      '@vitejs/plugin-react': '^6.3.0',
      typescript: '7.0.2',
      vite: '8.3.8',
    })
    expect(packageJson.peerDependencies).toMatchObject({
      '@playwright/test': '>=1.46.0 <2.0.0',
      vite: '>=6.0.0 <9.0.0',
      vitest: '>=4.1.0 <6.0.0',
    })
  })

  test('freezes every published contract version', () => {
    expect({
      adapter: TIA_TYPESCRIPT_ADAPTER_VERSION,
      artifactAttestation: TIA_ARTIFACT_ATTESTATION_VERSION,
      artifactManifest: TIA_ARTIFACT_MANIFEST_VERSION,
      conformance: TIA_ADAPTER_CONFORMANCE_VERSION,
      protocol: TIA_PROTOCOL_VERSION,
      verificationReceipt: TIA_VERIFICATION_RECEIPT_VERSION,
      verificationSnapshot: TIA_VERIFICATION_SNAPSHOT_VERSION,
    }).toEqual({
      adapter: 1,
      artifactAttestation: 1,
      artifactManifest: 1,
      conformance: 1,
      protocol: 1,
      verificationReceipt: 2,
      verificationSnapshot: 1,
    })

    const attestation = json<JsonSchema>(
      'docs/protocol/schemas/tiacore-artifact-attestation-v1.schema.json',
    )
    const manifest = json<JsonSchema>(
      'docs/protocol/schemas/tiacore-artifact-manifest-v1.schema.json',
    )
    const protocol = json<JsonSchema>(
      'docs/protocol/schemas/tiacore-impact-v1.schema.json',
    )
    expect(attestation.properties.version?.const).toBe(
      TIA_ARTIFACT_ATTESTATION_VERSION,
    )
    expect(manifest.properties.version?.const).toBe(
      TIA_ARTIFACT_MANIFEST_VERSION,
    )
    expect(protocol.properties.protocolVersion?.const).toBe(
      TIA_PROTOCOL_VERSION,
    )
  })
})
