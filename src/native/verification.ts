import type {
  TiaVerificationOptions,
  TiaVerificationReceipt,
} from '../core/verification.ts'
import { runVerificationAsync, validateVerification } from './assurance.ts'
import type { NativeVerificationOptions } from './binding-types.ts'

function nativeOptions(
  options: TiaVerificationOptions,
): NativeVerificationOptions {
  const { environment, ...configuration } = options
  return environment === undefined
    ? configuration
    : {
        ...configuration,
        environment: Object.fromEntries(
          Object.entries(environment).map(([key, value]) => [
            key,
            value ?? null,
          ]),
        ),
      }
}

export class TiaVerifier {
  constructor(private readonly options: TiaVerificationOptions) {
    validateVerification(nativeOptions(options))
  }

  run(): Promise<TiaVerificationReceipt> {
    return runVerificationAsync(nativeOptions(this.options))
  }
}

export function tia(options: TiaVerificationOptions): TiaVerifier {
  return new TiaVerifier(options)
}
