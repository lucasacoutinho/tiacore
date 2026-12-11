import { existsSync } from 'node:fs'
import { createRequire } from 'node:module'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import type { NativeBinding } from './binding-types.ts'
import { fromNative, fromNativeAsync } from './errors.ts'

let loaded: NativeBinding | undefined
const require = createRequire(import.meta.url)

function platformTriple(): string {
  const { arch, platform } = process
  const triple =
    platform === 'linux' && ['x64', 'arm64'].includes(arch)
      ? `linux-${arch}-gnu`
      : platform === 'darwin' && ['x64', 'arm64'].includes(arch)
        ? `darwin-${arch}`
        : platform === 'win32' && arch === 'x64'
          ? 'win32-x64-msvc'
          : undefined
  if (triple === undefined) {
    throw new Error(`Unsupported tiacore native platform: ${platform}-${arch}`)
  }
  return triple
}

function localNativePath(filename: string): string | undefined {
  for (const directory of [
    '../native/',
    '../../dist/native/',
    '../../native/',
    // Bundled entries share the loader from dist/entries/chunks/.
    '../../../native/',
  ]) {
    const path = fileURLToPath(new URL(directory + filename, import.meta.url))
    if (existsSync(path)) return path
  }
  return undefined
}

function load(): NativeBinding {
  const override = process.env['TIACORE_NATIVE_BINDING']
  if (override !== undefined && override !== '') {
    return require(resolve(override)) as NativeBinding
  }

  const triple = platformTriple()
  const local = localNativePath(`index.${triple}.node`)
  if (local !== undefined) return require(local) as NativeBinding

  const packageName = `@lucasacoutinho/tiacore-${triple}`
  let path: string
  try {
    path = require.resolve(packageName)
  } catch (cause) {
    throw new Error(
      `Could not find the tiacore native addon for ${triple}. Install ${packageName} or set TIACORE_NATIVE_BINDING.`,
      { cause },
    )
  }
  return require(path) as NativeBinding
}

export function resolveNativeCliPath(): string {
  const override = process.env['TIACORE_NATIVE_CLI']
  if (override !== undefined && override !== '') return resolve(override)

  const triple = platformTriple()
  const local = localNativePath(
    process.platform === 'win32' ? 'bin/tiacore.exe' : 'bin/tiacore',
  )
  if (local !== undefined) return local

  const packageName = `@lucasacoutinho/tiacore-${triple}`
  try {
    return require.resolve(`${packageName}/bin`)
  } catch (cause) {
    throw new Error(
      `Could not find the tiacore native CLI for ${triple}. Install ${packageName} or set TIACORE_NATIVE_CLI.`,
      { cause },
    )
  }
}

export function binding(): NativeBinding {
  return (loaded ??= load())
}

export function nativeFunction<Arguments extends unknown[], Result>(
  select: (addon: NativeBinding) => (...args: Arguments) => Result,
): (...args: Arguments) => Result {
  return (...args) => fromNative(() => select(binding())(...args))
}

export function asyncNativeFunction<Arguments extends unknown[], Result>(
  select: (addon: NativeBinding) => (...args: Arguments) => Promise<Result>,
): (...args: Arguments) => Promise<Result> {
  return (...args) => fromNativeAsync(() => select(binding())(...args))
}
