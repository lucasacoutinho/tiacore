import { spawnSync } from 'node:child_process'
import {
  chmodSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { builtinModules } from 'node:module'
import { join } from 'node:path'

import { build } from 'esbuild'

const manifest = JSON.parse(readFileSync('package.json', 'utf8'))
const entries = {
  ...Object.fromEntries(
    readdirSync('src/entries')
      .filter((file) => file.endsWith('.ts'))
      .map((file) => [file.replace(/\.ts$/u, ''), join('src/entries', file)]),
  ),
  // Loaded by Vitest workers through setupFiles, so it is its own file.
  'vitest-setup': 'src/runners/vitest/setup.ts',
}

// Scripts that run in child processes the runners spawn. They must be real
// files in dist next to the entries (the runners resolve them from there).
const helperEntries = Object.fromEntries(
  [
    'src/runners/node/discovery-register.ts',
    'src/runners/node/discovery-shim.ts',
    'src/runners/node/execution-child.ts',
  ].map((file) => [file.replace(/^.*\//u, '').replace(/\.ts$/u, ''), file]),
)

if (process.env.TIACORE_SKIP_NATIVE_BUILD !== '1') {
  const native = spawnSync(
    'npx',
    [
      'napi',
      'build',
      '--platform',
      '--binary-only',
      ...(process.env.TIACORE_NATIVE_PROFILE === 'debug' ? [] : ['--release']),
      '--manifest-path',
      'crates/tiacore-napi/Cargo.toml',
      '--output-dir',
      'dist/native',
    ],
    { stdio: 'inherit' },
  )
  if (native.error) throw native.error
  if (native.status !== 0) process.exit(native.status ?? 1)
  for (const generated of ['index.js', 'index.d.ts']) {
    rmSync(join('dist/native', generated), { force: true })
  }
}

for (const entry of [
  'assurance',
  'cli',
  'core',
  'engine',
  'entries',
  'evidence',
  'host',
  'probe',
  'runners',
  'wire',
]) {
  rmSync(join('dist', entry), { force: true, recursive: true })
}
mkdirSync('dist/native', { recursive: true })
for (const entry of readdirSync('dist/native')) {
  if (entry.endsWith('.d.ts') && entry !== 'index.d.ts') {
    rmSync(join('dist/native', entry))
  }
}
mkdirSync('.build', { recursive: true })

// The local compiler, so a Git-dependency build does not depend on PATH.
const declarations = spawnSync(
  process.execPath,
  ['node_modules/typescript/bin/tsc', '-p', 'tsconfig.build.json'],
  { stdio: 'inherit' },
)
if (declarations.status !== 0) process.exit(declarations.status ?? 1)

const result = await build({
  bundle: true,
  chunkNames: 'chunks/[name]-[hash]',
  entryNames: '[name]',
  entryPoints: { ...entries, ...helperEntries },
  external: [
    ...Object.keys(manifest.dependencies ?? {}),
    ...Object.keys(manifest.peerDependencies ?? {}),
    ...builtinModules,
    'node:*',
    '@lucasacoutinho/tiacore-*',
    '*.node',
  ],
  format: 'esm',
  legalComments: 'external',
  metafile: true,
  minify: true,
  outdir: 'dist/entries',
  platform: 'node',
  sourcemap: 'linked',
  // The package does not ship src/, so the maps carry positions only.
  sourcesContent: false,
  splitting: true,
  target: 'node22.12',
})
writeFileSync('.build/meta.json', JSON.stringify(result.metafile))

// esbuild keeps the hashbang of src/entries/cli.ts, so the map stays aligned.
chmodSync('dist/entries/cli.js', 0o755)
