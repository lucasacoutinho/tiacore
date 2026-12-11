import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

interface Pin {
  id: string
  file: string
  test: string
  token: string
  concurrency?: number
  conditions?: string[]
}

const manifest: { pins: Pin[] } = JSON.parse(
  readFileSync(new URL('../../tear.pins.json', import.meta.url), 'utf8'),
)
const tear = fileURLToPath(
  new URL('../../node_modules/@anomaly/tear/bin/tear.mjs', import.meta.url),
)
for (const pin of manifest.pins) {
  console.log(`Replay Tear pin ${pin.id}`)
  const args = [
    'test',
    pin.file,
    '--test',
    pin.test,
    '--replay',
    pin.token,
    '--fixed',
  ]
  if (pin.concurrency !== undefined)
    args.push('--concurrency', String(pin.concurrency))
  if (pin.conditions?.length)
    args.push('--conditions', pin.conditions.join(','))
  execFileSync(process.execPath, [tear, ...args], { stdio: 'inherit' })
}
