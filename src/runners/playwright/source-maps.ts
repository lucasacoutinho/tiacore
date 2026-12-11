import { resolveSourceMapAsync } from '../../native/engine.ts'

export const MAX_SOURCE_MAP_BYTES = 32 * 1024 * 1024
export const SOURCE_MAP_CACHE_LIMIT = 256

export interface PlaywrightCoverageFunction {
  ranges: Array<{
    count: number
    endOffset: number
    startOffset: number
  }>
}

const memo = new Map<string, Promise<string[]>>()

export function clearSourceMapCaches(): void {
  memo.clear()
}

export function sourceMapCacheSize(): number {
  return memo.size
}

export async function coveredSourceMapFiles(
  scriptUrl: string,
  script: string | undefined,
  functions: PlaywrightCoverageFunction[],
  root: string,
): Promise<string[]> {
  return resolveSourceMapAsync({
    root,
    scriptUrl,
    ...(script === undefined ? {} : { script }),
    ranges: functions.flatMap(({ ranges }) => ranges),
  })
}

export function sourceMapFiles(
  scriptUrl: string,
  root: string,
): Promise<string[]> {
  const key = `${root}\0${scriptUrl}`
  const cached = memo.get(key)
  const pending = cached ?? resolveSourceMapAsync({ root, scriptUrl })
  memo.delete(key)
  memo.set(key, pending)
  if (memo.size > SOURCE_MAP_CACHE_LIMIT) {
    const oldest = memo.keys().next()
    if (!oldest.done) memo.delete(oldest.value)
  }
  return pending
}
