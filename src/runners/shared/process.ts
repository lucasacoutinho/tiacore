import { spawn } from 'node:child_process'
import { mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

export function inheritedEnvironment(
  overlay: Readonly<Record<string, string | undefined>> = {},
): Record<string, string | undefined> {
  return { ...process.env, ...overlay }
}

export interface ProcessSpec {
  args: readonly string[]
  command: string
  cwd: string
  env: Readonly<Record<string, string | undefined>>
  stdio: 'capture' | 'discard' | 'forward' | 'terminal'
  timeoutMs?: number
}

const streams = {
  capture: ['ignore', 'pipe', 'pipe'],
  discard: ['ignore', 'ignore', 'ignore'],
  forward: ['ignore', 'inherit', 'inherit'],
  terminal: ['inherit', 'inherit', 'inherit'],
} as const

export function runProcess(
  spec: ProcessSpec,
): Promise<{ code: number | null; output: string; status: number }> {
  return new Promise((resolve, reject) => {
    const detached = spec.stdio !== 'terminal' && process.platform !== 'win32'
    const child = spawn(spec.command, spec.args, {
      cwd: spec.cwd,
      detached,
      env: spec.env,
      stdio: [...streams[spec.stdio]],
    })
    const kill = () => {
      if (child.pid === undefined) return
      try {
        if (detached) process.kill(-child.pid, 'SIGKILL')
        else child.kill()
      } catch (error) {
        if (
          !(error instanceof Error && 'code' in error && error.code === 'ESRCH')
        ) {
          reject(error)
        }
      }
    }
    const chunks: Buffer[] = []
    child.stdout?.on('data', (chunk: Buffer) => chunks.push(chunk))
    child.stderr?.on('data', (chunk: Buffer) => chunks.push(chunk))
    const deadline =
      spec.timeoutMs === undefined
        ? undefined
        : setTimeout(kill, spec.timeoutMs)
    child.once('error', (error) => {
      clearTimeout(deadline)
      reject(error)
    })
    child.once('exit', () => {
      clearTimeout(deadline)
      if (detached) kill()
    })
    child.once('close', (code) => {
      clearTimeout(deadline)
      resolve({
        code,
        output: Buffer.concat(chunks).toString(),
        status: code ?? 128,
      })
    })
  })
}

export async function runAttached(
  spec: Omit<ProcessSpec, 'stdio'>,
): Promise<number> {
  return (await runProcess({ ...spec, stdio: 'terminal' })).status
}

export async function temporaryDirectory<T>(
  prefix: string,
  use: (directory: string) => Promise<T>,
): Promise<T> {
  const path = await mkdtemp(join(tmpdir(), prefix))
  try {
    return await use(path)
  } finally {
    await rm(path, { recursive: true, force: true })
  }
}

export async function mapConcurrent<T, R>(
  items: readonly T[],
  concurrency: number,
  run: (item: T, index: number) => Promise<R>,
): Promise<R[]> {
  const results: R[] = []
  const pending = items.entries()
  async function work(): Promise<void> {
    for (const [index, item] of pending) results[index] = await run(item, index)
  }
  const workers = await Promise.allSettled(
    Array.from({ length: Math.min(concurrency, items.length) }, work),
  )
  const failure = workers.find((worker) => worker.status === 'rejected')
  if (failure !== undefined) throw failure.reason
  return results
}
