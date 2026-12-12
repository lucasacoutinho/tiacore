// Implements proofs/Tia/Verdict.lean `Compare.issues` / `Compare.verified`. The
// verdict of `tiacore verify` for one runner: every failing guard is reported,
// in the model's order, and the runner is verified exactly when none fails.
// `suiteOutcomesEqual` implements the model's `outcomesEq`, the outcome guard
// of the suite-granular runners.

import type { TiaSuiteOutcome } from './verification.ts'

export interface VerdictInput {
  /** Tests the change obliges, derived from the union of both graphs. */
  readonly expected: readonly string[]
  /** Tests the selective phase ran. */
  readonly executed: readonly string[]
  readonly selectiveComplete: boolean
  readonly fullComplete: boolean
  readonly outcomesEqual: boolean
  readonly dependenciesEqual: boolean
  readonly coverageChecked: boolean
  readonly coverageEqual: boolean
}

export type VerdictIssue =
  | { readonly code: 'selection-miss'; readonly missed: readonly string[] }
  | {
      readonly code: 'incomplete-graph'
      readonly phase: 'full' | 'selective'
    }
  | { readonly code: 'outcome-mismatch' }
  | { readonly code: 'dependency-mismatch' }
  | { readonly code: 'coverage-mismatch' }

export interface Verdict {
  readonly issues: readonly VerdictIssue[]
  /** Expected tests the selective phase did not run, in `expected` order. */
  readonly missed: readonly string[]
  readonly verified: boolean
}

/** One phase of a suite-granular run, as far as outcomes go (`SuitePhase`). */
export interface SuitePhaseOutcomes {
  /** The suites the phase's plan covered, run or not. */
  readonly scope: readonly string[]
  /** The suites the phase ran. */
  readonly executed: readonly string[]
  /** How each executed suite ended; a missing entry is `unknown`. */
  readonly outcomes: Readonly<Record<string, TiaSuiteOutcome>>
}
