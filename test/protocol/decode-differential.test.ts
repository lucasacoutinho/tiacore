import * as fc from 'fast-check'
import { describe, expect, it } from 'vitest'

import { parseImpactGraph } from '../../src/native/protocol.ts'
import { legacy } from '../support/legacy.ts'

const legacyValidate = await legacy<{
  parseImpactGraph: (value: unknown) => unknown
}>('protocol/validate.js')

const id = fc.constantFrom('s1', 's2', 's3', '')
const path = fc.constantFrom(
  'src/a.ts',
  './src/a.ts',
  'src\\b.ts',
  'lib/c.ts',
  '/abs.ts',
  '../out.ts',
)
const suite = fc.record({
  dependsOn: fc.array(id, { maxLength: 2 }),
  file: path,
  id,
  withDependsOn: fc.boolean(),
})
const observation = fc.record({
  confidence: fc.constantFrom('exact', 'observed', 'guessed'),
  kind: fc.constantFrom('import', 'executed'),
  source: path,
  suiteId: id,
})
const graph = fc
  .record({
    extraField: fc.boolean(),
    knownSources: fc.array(path, { maxLength: 3 }),
    observations: fc.array(observation, { maxLength: 4 }),
    suites: fc.array(suite, { maxLength: 3 }),
    version: fc.constantFrom(1, 1, 1, 2),
  })
  .map((input) => ({
    complete: true,
    environmentFingerprint: '',
    fingerprint: 'project',
    knownSources: input.knownSources,
    observations: input.observations,
    protocolVersion: input.version,
    suites: input.suites.map(
      ({ dependsOn, file, id: suiteId, withDependsOn }) => ({
        adapter: 'example',
        ...(withDependsOn ? { dependsOn } : {}),
        file,
        id: suiteId,
        project: 'example',
      }),
    ),
    ...(input.extraField ? { unexpected: true } : {}),
  }))

// Sorts object keys and array items so that only content is compared: 1.x
// sorts with localeCompare and builds objects in a different key order.
function canonical(value: unknown): unknown {
  if (Array.isArray(value)) {
    return value
      .map(canonical)
      .sort((left, right) =>
        JSON.stringify(left) < JSON.stringify(right) ? -1 : 1,
      )
  }
  if (value !== null && typeof value === 'object') {
    return Object.fromEntries(
      Object.keys(value)
        .sort()
        .map((key) => [
          key,
          canonical((value as Record<string, unknown>)[key]),
        ]),
    )
  }
  return value
}

function outcome(parse: (value: unknown) => unknown, value: unknown): unknown {
  try {
    return canonical(parse(value))
  } catch {
    return 'rejected'
  }
}

describe('parseImpactGraph', () => {
  it('accepts and canonicalizes exactly the graphs 1.x accepts', () => {
    fc.assert(
      fc.property(graph, (candidate) => {
        expect(outcome(parseImpactGraph, candidate)).toEqual(
          outcome(legacyValidate.parseImpactGraph, candidate),
        )
      }),
      { numRuns: 500 },
    )
  })
})
