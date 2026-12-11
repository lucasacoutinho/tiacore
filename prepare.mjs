import { spawnSync } from 'node:child_process'
import { cpSync, existsSync, mkdtempSync, realpathSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve, sep } from 'node:path'

// Git dependency installs build the package from source. A checkout builds
// explicitly. Bun may install inside node_modules without the build tools, so
// build from a temporary copy with the pinned toolchain in that case.
const root = process.cwd()
const initCwd = process.env.INIT_CWD
const dependencyInstall =
  initCwd === undefined || resolve(initCwd) !== resolve(root)

const requiredBuildFiles = [
  'node_modules/@napi-rs/cli/dist/cli.js',
  'node_modules/@types/node/package.json',
  'node_modules/esbuild/package.json',
  'node_modules/typescript/bin/tsc',
]

function run(command, arguments_, cwd = root) {
  const result = spawnSync(command, arguments_, {
    cwd,
    shell: process.platform === 'win32' && command === 'npm',
    stdio: 'inherit',
  })
  if (result.error) throw result.error
  if (result.status !== 0) {
    throw new Error(
      `${command} ${arguments_.join(' ')} exited with ${result.status ?? 'no status'}`,
    )
  }
}

const hasBuildToolchain = (directory) =>
  requiredBuildFiles.every((path) => existsSync(join(directory, path)))

const insideNodeModules = (directory) =>
  realpathSync(directory).split(sep).includes('node_modules')

function buildIsolated() {
  process.stdout.write(
    'tiacore: building in a temporary directory with the pinned toolchain\n',
  )
  const workspace = mkdtempSync(join(tmpdir(), 'tiacore-build-'))
  try {
    cpSync(root, workspace, {
      filter: (source) => {
        const top = source.slice(root.length + 1).split(sep)[0]
        return !['node_modules', '.git', 'target', '.build'].includes(top)
      },
      recursive: true,
    })
    run('npm', ['ci', '--include=dev', '--ignore-scripts'], workspace)
    run(process.execPath, ['build.mjs'], workspace)
    cpSync(join(workspace, 'dist'), join(root, 'dist'), { recursive: true })
    cpSync(join(workspace, 'native'), join(root, 'native'), { recursive: true })
  } finally {
    rmSync(workspace, { force: true, recursive: true })
  }
}

if (dependencyInstall) {
  if (hasBuildToolchain(root) && !insideNodeModules(root)) {
    run(process.execPath, ['build.mjs'])
  } else {
    buildIsolated()
  }
  // npm applies the package's files list when it packs a Git dependency.
  cpSync(join(root, 'native'), join(root, 'dist/native'), { recursive: true })
}
