import { spawnSync } from 'node:child_process'
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { builtinModules } from 'node:module'
import { join } from 'node:path'

import { build } from 'esbuild'

function run(command, args, options = { stdio: 'inherit' }) {
  const result = spawnSync(command, args, options)
  if (result.error) throw result.error
  if (result.status !== 0) {
    throw new Error(
      `${command} ${args.join(' ')} failed: ${result.stderr ?? result.status}`,
    )
  }
  return result.stdout
}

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
  run(process.execPath, [
    'node_modules/@napi-rs/cli/dist/cli.js',
    'build',
    '--platform',
    '--binary-only',
    ...(process.env.TIACORE_NATIVE_PROFILE === 'debug' ? [] : ['--release']),
    '--manifest-path',
    'crates/tiacore-napi/Cargo.toml',
    '--output-dir',
    'native',
  ])
  run('cargo', ['build', '--release', '-p', 'tiacore-cli'])
  const { target_directory: target } = JSON.parse(
    run('cargo', ['metadata', '--no-deps', '--format-version', '1'], {
      encoding: 'utf8',
    }),
  )
  const cli = process.platform === 'win32' ? 'tiacore.exe' : 'tiacore'
  mkdirSync('native/bin', { recursive: true })
  copyFileSync(join(target, 'release', cli), join('native/bin', cli))
  chmodSync(join('native/bin', cli), 0o755)
}

rmSync('dist', { force: true, recursive: true })
mkdirSync('.build', { recursive: true })

// The local compiler, so a Git-dependency build does not depend on PATH.
run(process.execPath, [
  'node_modules/typescript/bin/tsc',
  '-p',
  'tsconfig.build.json',
])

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
