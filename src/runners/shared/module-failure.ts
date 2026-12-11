import type { CachedTestResult } from '../../core/runtime.ts'

export const moduleFailureId = (file: string): string => `module:${file}`

/** Whether `id` is any file's module-failure id. */
export const isModuleFailureId = (id: string): boolean =>
  id.startsWith('module:')

/** The failed result that stands for a test file that did not load or run. */
export function moduleFailureResult(file: string): CachedTestResult {
  return {
    file,
    fullName: `${file} (module failure)`,
    id: moduleFailureId(file),
    state: 'failed',
  }
}
