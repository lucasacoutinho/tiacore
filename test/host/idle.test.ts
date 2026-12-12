import { spawnSync } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { afterAll, describe, expect, test } from 'vitest'

const coreEntry = pathToFileURL(
  fileURLToPath(new URL('../../dist/entries/core.js', import.meta.url)),
).href
const directories: string[] = []
function scratch(): string {
  const path = mkdtempSync(join(tmpdir(), 'tiacore-idle-'))
  directories.push(path)
  return path
}
afterAll(() => {
  for (const path of directories.splice(0))
    rmSync(path, { force: true, recursive: true })
})

describe('a process that never disposes the runtime', () => {
  test('still writes the file exporters when it exits', () => {
    const directory = scratch()
    const metrics = join(directory, 'metrics.prom')
    const trace = join(directory, 'trace.json')
    const script = `
      import { TiaCore } from ${JSON.stringify(coreEntry)}
      await new TiaCore({ files: [], root: ${JSON.stringify(directory)}, runner: 'node' }).prepare()
      process.exit(0)
    `
    const result = spawnSync(
      process.execPath,
      ['--input-type=module', '-e', script],
      {
        cwd: directory,
        encoding: 'utf8',
        env: {
          ...process.env,
          TIACORE_METRICS_FILE: metrics,
          TIACORE_TRACE_FILE: trace,
        },
      },
    )
    expect(result.status, result.stderr).toBe(0)
    expect(readFileSync(metrics, 'utf8')).toMatch(
      /tia_runs_total\{outcome="success"\} 1/u,
    )
    expect(JSON.parse(readFileSync(trace, 'utf8'))).toMatchObject({
      spans: expect.any(Array),
    })
  })
})
