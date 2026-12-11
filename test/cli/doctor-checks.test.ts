import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterEach, describe, expect, test } from 'vitest'

import { runCliAsync } from '../../src/native/cli.ts'
import { NODE_ENGINES } from '../../src/core/version.ts'

const directories: string[] = []
function scratch(): string {
  const path = mkdtempSync(join(tmpdir(), 'tiacore-doctor-checks-'))
  directories.push(path)
  return path
}
afterEach(() => {
  for (const path of directories.splice(0)) {
    chmodSync(path, 0o755)
    rmSync(path, { force: true, recursive: true })
  }
})
interface Check {
  id: string
  title: string
  status: string
  detail: string
}
async function doctor(
  cwd: string,
  args: string[] = [],
  env: Record<string, string | null> = {},
) {
  const result = await runCliAsync(['doctor', '--json', ...args], {
    capture: true,
    cwd,
    env,
  })
  const report: { checks: Check[]; ok: boolean } = JSON.parse(result.stdout)
  return {
    result,
    report,
    check: (id: string) => report.checks.find((row) => row.id === id),
  }
}

describe('doctor checks', () => {
  test('checks the actual Node runtime and an existing writable directory', async () => {
    const cwd = scratch()
    const { check } = await doctor(cwd, ['--cache-dir', cwd])
    expect(check('node')).toMatchObject({
      status: 'ok',
      detail: expect.stringContaining(NODE_ENGINES),
    })
    expect(check('cache')).toMatchObject({
      status: 'ok',
      detail: `${cwd} is writable`,
    })
  })

  test('judges a missing directory by its nearest parent without creating it', async () => {
    const cwd = scratch()
    const missing = join(cwd, 'a', 'b')
    const { check } = await doctor(cwd, ['--cache-dir', missing])
    expect(check('cache')).toMatchObject({
      status: 'ok',
      detail: `${missing} does not exist yet; ${cwd} is writable`,
    })
    expect(readdirSync(cwd)).toEqual([])
  })

  test('fails when the nearest existing directory is read only', async () => {
    if (process.getuid?.() === 0) return
    const cwd = scratch()
    chmodSync(cwd, 0o555)
    try {
      const { result, check } = await doctor(cwd, [
        '--cache-dir',
        join(cwd, 'cache'),
      ])
      expect(result.exitCode).toBe(1)
      expect(check('cache')).toMatchObject({
        status: 'fail',
        detail: `${cwd} is not writable`,
      })
    } finally {
      chmodSync(cwd, 0o755)
    }
  })

  test('finds peers installed above the project and ignores damaged manifests', async () => {
    const root = scratch()
    const nested = join(root, 'packages', 'app')
    mkdirSync(nested, { recursive: true })
    mkdirSync(join(root, 'node_modules', 'vitest'), { recursive: true })
    writeFileSync(
      join(root, 'node_modules', 'vitest', 'package.json'),
      '{"version":"3.9.0"}',
    )
    mkdirSync(join(root, 'node_modules', 'vite'), { recursive: true })
    writeFileSync(join(root, 'node_modules', 'vite', 'package.json'), '{oops')
    const { check } = await doctor(nested)
    expect(check('peer:vitest')).toMatchObject({
      detail: expect.stringContaining('3.9.0 does not satisfy'),
      status: 'fail',
    })
    expect(check('peer:vite')).toMatchObject({ status: 'info' })
    expect(check('peer:@playwright/test')).toMatchObject({ status: 'info' })
  })

  test('redacts observability URLs and names headers without their values', async () => {
    const server = createServer((request, response) => {
      request.resume()
      request.on('end', () => response.end('{}'))
    })
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
    try {
      const address = server.address()
      if (address === null || typeof address === 'string')
        throw new Error('collector has no port')
      const { check } = await doctor(scratch(), [], {
        TIACORE_DEVTOOLS: 'ws://ops:devtools-secret@127.0.0.1:1',
        TIACORE_OTLP_URL: `http://user:pass-secret@127.0.0.1:${address.port}/otel`,
        TIACORE_OTLP_HEADERS: 'authorization=Bearer%20secret,x-tenant=a',
      })
      const detail = check('observability')?.detail ?? ''
      expect(detail).toContain('devtools=ws://<redacted>@127.0.0.1:1/')
      expect(detail).toContain(
        `otlp=http://<redacted>@127.0.0.1:${address.port}/otel`,
      )
      expect(detail).toContain('otlpHeaders=authorization x-tenant')
      expect(detail).not.toMatch(/secret|user|ops/u)
    } finally {
      server.closeAllConnections()
      await new Promise<void>((resolve) => server.close(() => resolve()))
    }
  }, 30_000)

  test('warns for a symlinked Vitest project on Vite 7 but not Vite 8', async () => {
    const host = scratch()
    const real = join(host, 'real')
    const link = join(host, 'link')
    mkdirSync(join(real, 'node_modules/vitest'), { recursive: true })
    mkdirSync(join(real, 'node_modules/vite'), { recursive: true })
    writeFileSync(
      join(real, 'node_modules/vitest/package.json'),
      JSON.stringify({ name: 'vitest', version: '4.1.0' }),
    )
    writeFileSync(
      join(real, 'node_modules/vite/package.json'),
      JSON.stringify({ name: 'vite', version: '7.1.0' }),
    )
    symlinkSync(real, link, 'dir')
    const warned = await doctor(link)
    expect(warned.check('vitest-symlink-root')).toMatchObject({
      detail: expect.stringContaining('Vite 6 and 7 drop source dependencies'),
      status: 'warn',
      title: 'Vitest symlinked root',
    })
    writeFileSync(
      join(real, 'node_modules/vite/package.json'),
      JSON.stringify({ name: 'vite', version: '8.3.8' }),
    )
    expect((await doctor(link)).check('vitest-symlink-root')).toBeUndefined()
  })
})
