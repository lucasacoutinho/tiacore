import { existsSync } from 'node:fs'
import { createRequire } from 'node:module'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import type { NativeBinding } from './binding-types.ts'
import { fromNative, fromNativeAsync } from './errors.ts'

let loaded: NativeBinding | undefined

function load(): NativeBinding {
  const require = createRequire(import.meta.url)
  const override = process.env['TIACORE_NATIVE_BINDING']
  if (override !== undefined && override !== '') {
    return require(resolve(override)) as NativeBinding
  }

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

  const filename = `index.${triple}.node`
  for (const directory of [
    '../native/',
    '../../dist/native/',
    '../../native/',
  ]) {
    const path = fileURLToPath(new URL(directory + filename, import.meta.url))
    if (existsSync(path)) return require(path) as NativeBinding
  }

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
