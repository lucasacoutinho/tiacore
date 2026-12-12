import { PLAIN_PROJECT } from '../../support/bench-vitest.ts'
import { vitestWorkload } from './vitest.ts'

export const asyncVitest = vitestWorkload({
  name: 'async',
  shape: { ...PLAIN_PROJECT, kind: 'async' },
  summary: 'Vitest tests running sixteen concurrent promise chains per test',
})
