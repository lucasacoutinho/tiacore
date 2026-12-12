import { spawnSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('../', import.meta.url))

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function isArgument(value: unknown): value is string {
  return (
    typeof value === 'string' && value.trim() !== '' && !value.startsWith('-')
  )
}

function checkPin(pin: unknown): void {
  if (!isRecord(pin)) throw new Error('expected a pin object')
  const { file, test, token, kind, bug } = pin
  if (!isArgument(file)) throw new Error('invalid file')
  if (test !== undefined && !isArgument(test))
    throw new Error('invalid test ID')
  if (typeof token !== 'string' || !/^tpbt1_[\w-]+$/u.test(token)) {
    throw new Error('invalid replay token')
  }
  if (kind !== 'property' && kind !== 'bug') throw new Error('invalid pin kind')
  if (bug !== undefined && typeof bug !== 'boolean' && !isArgument(bug)) {
    throw new Error('invalid planted bug')
  }

  const args = ['tear', 'test', file]
  if (test !== undefined) args.push('--test', test)
  if (bug === true) args.push('--plant-bug')
  if (typeof bug === 'string') args.push('--bug-name', bug)
  args.push('--replay', token, '--twice', '--json')

  const replay = spawnSync('npx', args, {
    cwd: root,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
  })
  if (replay.error) throw replay.error
  const expectFailure = kind === 'bug'
  const expectedExit = expectFailure ? 1 : 0
  if (replay.status !== expectedExit) {
    const detail = replay.stderr.trim()
    throw new Error(
      `Tear exited ${replay.signal ?? replay.status} (expected ${expectedExit})${detail ? `\n${detail}` : ''}`,
    )
  }

  const report: unknown = JSON.parse(replay.stdout)
  if (
    !isRecord(report) ||
    report['operation'] !== 'replay' ||
    report['token'] !== token ||
    (test !== undefined && report['testId'] !== test) ||
    report['replays'] !== 2 ||
    report['identical'] !== true ||
    report['staleToken'] !== false ||
    report['reproducedFailure'] !== expectFailure ||
    report['verdict'] !== (expectFailure ? 'fail' : 'pass')
  ) {
    throw new Error(
      `expected two identical ${kind} replays of the current token`,
    )
  }
}

function main(): void {
  const manifest: unknown = JSON.parse(
    readFileSync(new URL('../tear.pins.json', import.meta.url), 'utf8'),
  )
  if (
    !isRecord(manifest) ||
    manifest['version'] !== 1 ||
    !Array.isArray(manifest['pins']) ||
    manifest['pins'].length === 0
  ) {
    throw new Error('expected a version 1 manifest with at least one pin')
  }

  for (const [index, pin] of manifest['pins'].entries()) {
    const label =
      isRecord(pin) && typeof pin['id'] === 'string'
        ? pin['id']
        : `pin ${index + 1}`
    try {
      checkPin(pin)
      console.log(`PASS ${label} (2 identical replays)`)
    } catch (error) {
      console.error(
        `FAIL ${label}: ${error instanceof Error ? error.message : String(error)}`,
      )
      process.exitCode = 1
    }
  }
}

try {
  main()
} catch (error) {
  console.error(
    `tear.pins.json: ${error instanceof Error ? error.message : String(error)}`,
  )
  process.exitCode = 1
}
