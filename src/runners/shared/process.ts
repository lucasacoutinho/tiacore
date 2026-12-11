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
  group?: 'own' | 'shared'
  maxOutputBytes?: number
  signal?: AbortSignal
  stdio: 'capture' | 'discard' | 'forward' | 'terminal'
  timeoutMs?: number
}

const streams = {
  capture: ['ignore', 'pipe', 'pipe'],
  discard: ['ignore', 'ignore', 'ignore'],
  forward: ['ignore', 'inherit', 'inherit'],
  terminal: ['inherit', 'inherit', 'inherit'],
} as const

export interface ProcessOutcome {
  code: number | null
  output: string
  overflowed: boolean
  status: number
  timedOut: boolean
}

export function runProcess(spec: ProcessSpec): Promise<ProcessOutcome> {
  return new Promise((resolve, reject) => {
    spec.signal?.throwIfAborted()
    const detached =
      (spec.group ?? (spec.stdio === 'terminal' ? 'shared' : 'own')) ===
        'own' && process.platform !== 'win32'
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
    let bytes = 0
    let overflowed = false
    let timedOut = false
    let drain: NodeJS.Timeout | undefined
    const chunks: Buffer[] = []
    const collect = (chunk: Buffer) => {
      if (overflowed) return
      bytes += chunk.byteLength
      if (bytes > (spec.maxOutputBytes ?? Infinity)) {
        overflowed = true
        kill()
      } else chunks.push(chunk)
    }
    child.stdout?.on('data', collect)
    child.stderr?.on('data', collect)

    const abort = () => kill()
    spec.signal?.addEventListener('abort', abort, { once: true })
    const deadline =
      spec.timeoutMs === undefined
        ? undefined
        : setTimeout(() => {
            timedOut = true
            kill()
          }, spec.timeoutMs)
    const cleanup = () => {
      clearTimeout(deadline)
      clearTimeout(drain)
      spec.signal?.removeEventListener('abort', abort)
    }
    child.once('error', (cause) => {
      cleanup()
      reject(
        Object.assign(new Error(cause.message, { cause }), { _tag: 'TiaIo' }),
      )
    })
    child.once('exit', () => {
      clearTimeout(deadline)
      if (detached) kill()
      if (spec.stdio === 'capture') {
        drain = setTimeout(() => {
          child.stdout?.destroy()
          child.stderr?.destroy()
        }, 1000)
      }
    })
    child.once('close', (code) => {
      cleanup()
      if (spec.signal?.aborted) {
        reject(spec.signal.reason)
      } else {
        const exit = timedOut ? null : code
        resolve({
          code: exit,
          output: Buffer.concat(chunks).toString(),
          overflowed,
          status: exit ?? 128,
          timedOut,
        })
      }
    })
  })
}

export async function runAttached(
  spec: Omit<ProcessSpec, 'group' | 'stdio'>,
): Promise<number> {
  return (await runProcess({ ...spec, group: 'shared', stdio: 'terminal' }))
    .status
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
