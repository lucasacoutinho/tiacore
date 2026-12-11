const nativeTag = /^(TiaInvalid|TiaIo|TiaUntrusted|TiaFailed): /u

export function nativeError(cause: unknown): unknown {
  if (!(cause instanceof Error)) return cause
  const tag = nativeTag.exec(cause.message)?.[1]
  if (tag === undefined) return cause
  return Object.assign(
    new Error(cause.message.slice(tag.length + 2), { cause }),
    {
      _tag: tag,
      ...('code' in cause ? { code: cause.code } : {}),
    },
  )
}

export function errorMessage(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

export function fromNative<T>(invoke: () => T): T {
  try {
    return invoke()
  } catch (cause) {
    throw nativeError(cause)
  }
}

export async function fromNativeAsync<T>(invoke: () => Promise<T>): Promise<T> {
  try {
    return await invoke()
  } catch (cause) {
    throw nativeError(cause)
  }
}
