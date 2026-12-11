import { cpSync, existsSync } from 'node:fs'
import { join } from 'node:path'

import { core, observeSelection } from './workspace.ts'

const root = process.cwd()
const { TIA_CACHE_DIR, TIA_VERIFICATION_PHASE } = process.env
if (
  !TIA_CACHE_DIR ||
  (TIA_VERIFICATION_PHASE !== 'selective' && TIA_VERIFICATION_PHASE !== 'full')
) {
  throw new Error('expected a TiaVerifier phase')
}

const baseline = join(root, '.tia')
const fresh = TIA_VERIFICATION_PHASE === 'full'
if (!fresh && existsSync(baseline)) {
  cpSync(baseline, TIA_CACHE_DIR, { recursive: true })
}
const runtime = core(root, { cacheDir: TIA_CACHE_DIR, fresh })
const plan = await runtime.prepare()
const { observations, whole } = observeSelection(root, plan)
if ((await runtime.commit(observations, whole)) === null) {
  throw new Error('verification phase did not commit a graph')
}
process.exitCode = observations.some(({ state }) => state === 'failed') ? 1 : 0
