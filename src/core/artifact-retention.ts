export const MANIFEST_KEY = 'manifest.json'

export const DEFAULT_KEEP_ARCHIVES = 20

/**
 * An archive written this recently is never pruned. A concurrent publish
 * writes its archive before its manifest, so for that gap nothing references
 * the archive yet; a reader that listed the directory moments ago may also
 * still be about to open it.
 */
export const RETENTION_GRACE_MS = 10 * 60 * 1_000

export interface RetentionPolicy {
  keep: number
  maxAgeMs: number | undefined
}

export interface ArchiveFile {
  key: string
  modifiedMs: number
}
