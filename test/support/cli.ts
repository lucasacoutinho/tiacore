import { runCliAsync } from '../../src/native/cli.ts'

/** Invoke the embeddable CLI with the test's cwd and environment. */
export async function execute(argv: readonly string[]): Promise<{
  code: number
  message?: string
  silent?: true
}> {
  const result = await runCliAsync(argv, {
    capture: true,
    cwd: process.cwd(),
    env: Object.fromEntries(
      Object.entries(process.env).map(([key, value]) => [key, value ?? null]),
    ),
  })
  if (result.stdout) process.stdout.write(result.stdout)
  if (result.exitCode === 0 || result.silentFailure) {
    if (result.stderr) process.stderr.write(result.stderr)
    return {
      code: result.exitCode,
      ...(result.silentFailure ? { silent: true } : {}),
    }
  }
  return {
    code: result.exitCode,
    message: result.stderr.split('\n\n', 1)[0]?.trim() ?? '',
  }
}
