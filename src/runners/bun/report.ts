import {
  parseBunJunit as nativeJunit,
  parseBunLcov as nativeLcov,
} from '../../native/engine.ts'

export interface BunCase {
  /** The describe blocks around the case, outermost first; absent at the top level. */
  describes?: string[]
  duration?: number
  file: string
  fullName: string
  id: string
  line: number
  state: 'failed' | 'passed' | 'skipped'
}

/** The persisted bun:test id: `<file>:<line>:<name>` (Bun reports no column). */
export function bunTestId(file: string, line: number, name: string): string {
  return `${file}:${line}:${name}`
}

export function parseBunJunit(root: string, xml: string): BunCase[] {
  return nativeJunit(xml, root)
}

export function parseBunLcov(root: string, lcov: string): string[] {
  return nativeLcov(lcov, root)
}
