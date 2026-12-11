import { describe, expect, test } from 'vitest'

import { errorMessage } from '../../src/native/errors.ts'
import { readVerificationSnapshot } from '../../src/native/assurance.ts'
import { parseImpactGraph } from '../../src/native/protocol.ts'

describe('errorMessage', () => {
  test('is an Error message, or the value as text', () => {
    expect(errorMessage(new Error('boom'))).toBe('boom')
    expect(errorMessage('plain')).toBe('plain')
    expect(errorMessage(42)).toBe('42')
    expect(errorMessage(null)).toBe('null')
  })
})

describe('native failures', () => {
  test('retains the tag and the original cause of a filesystem failure', () => {
    expect(() =>
      readVerificationSnapshot('/nonexistent/tiacore-errors-test'),
    ).toThrow(
      expect.objectContaining({
        _tag: 'TiaIo',
        cause: expect.any(Error),
        message: expect.stringMatching(
          /No such file or directory|cannot find the (?:file|path) specified/u,
        ),
      }),
    )
  })

  test('retains the validation tag and reason after crossing the addon boundary', () => {
    expect(() => parseImpactGraph(null)).toThrow(
      expect.objectContaining({
        _tag: 'TiaInvalid',
        cause: expect.any(Error),
        message: expect.stringContaining('TIA impact graph'),
      }),
    )
  })
})
