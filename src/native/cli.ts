import { VERSION } from '../core/version.ts'
import { asyncNativeFunction, binding, nativeFunction } from './binding.ts'
import { fromNativeAsync } from './errors.ts'

export function isVersionRequest(argv: readonly string[]): boolean {
  return argv.length === 1 && (argv[0] === '--version' || argv[0] === '-V')
}

export async function runCli(argv: readonly string[]): Promise<void> {
  if (isVersionRequest(argv)) {
    process.stdout.write(`${VERSION}\n`)
    return
  }
  const result = await fromNativeAsync(() =>
    binding().runCliAsync(argv, { capture: true }),
  )
  if (result.stdout !== '') process.stdout.write(result.stdout)
  if (result.silentFailure === true) {
    if (result.stderr !== '') process.stderr.write(result.stderr)
    process.exitCode = result.exitCode
    return
  }
  if (result.exitCode !== 0) {
    throw new Error(
      result.stderr.split('\n\n', 1)[0]?.trim() ||
        `tiacore exited with code ${result.exitCode}`,
    )
  }
  if (result.stderr !== '') process.stderr.write(result.stderr)
}

export const runCliAsync = asyncNativeFunction((addon) => addon.runCliAsync)
export const runCliSync = nativeFunction((addon) => addon.runCli)
