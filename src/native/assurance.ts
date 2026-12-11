import type { TiaExecutableCertificationOptions } from '../core/conformance.ts'
import { asyncNativeFunction, nativeFunction } from './binding.ts'

export type {
  TiaExecutableCertificationOptions,
  TiaExecutableScenario,
} from '../core/conformance.ts'

export const validateVerification = nativeFunction(
  (addon) => addon.validateVerification,
)
export const runVerification = nativeFunction((addon) => addon.runVerification)
export const runVerificationAsync = asyncNativeFunction(
  (addon) => addon.runVerificationAsync,
)
export const compareVerificationSnapshots = nativeFunction(
  (addon) => addon.compareVerificationSnapshots,
)
export const readVerificationSnapshot = nativeFunction(
  (addon) => addon.readVerificationSnapshot,
)
export const formatVerificationReceipt = nativeFunction(
  (addon) => addon.formatVerificationReceipt,
)
export const loadConformanceScenarios = nativeFunction(
  (addon) => addon.loadConformanceScenarios,
)
export const certifyAdapter = nativeFunction((addon) => addon.certifyAdapter)
const certifyAdapterAsync = asyncNativeFunction(
  (addon) => addon.certifyAdapterAsync,
)

export function executeAdapterCertification(
  options: TiaExecutableCertificationOptions,
) {
  return certifyAdapterAsync(options, false)
}

export const certifyAdapterReceipt = nativeFunction(
  (addon) => addon.certifyAdapterReceipt,
)
export const parseAdapterCertificationReceipt = nativeFunction(
  (addon) => addon.parseCertificationReceipt,
)
export const formatCertificationReceipt = nativeFunction(
  (addon) => addon.formatCertificationReceipt,
)
export const loadWorkspaceConfig = nativeFunction(
  (addon) => addon.loadWorkspaceConfig,
)
export const runWorkspace = nativeFunction((addon) => addon.runWorkspace)
export const runWorkspaceAsync = asyncNativeFunction(
  (addon) => addon.runWorkspaceAsync,
)
export const formatWorkspaceReceipt = nativeFunction(
  (addon) => addon.formatWorkspaceReceipt,
)
