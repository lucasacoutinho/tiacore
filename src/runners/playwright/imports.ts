import { resolve } from 'node:path'

import {
  createImportMemo,
  importedFilesFingerprint as fingerprint,
} from '../../native/engine.ts'

export type ImportMemo = Map<string, readonly string[]>

const nativeMemos = new WeakMap<
  ImportMemo,
  ReturnType<typeof createImportMemo>
>()

export async function importedProjectFiles(
  entry: string,
  root: string,
  memo: ImportMemo = new Map(),
): Promise<string[]> {
  let native = nativeMemos.get(memo)
  if (native === undefined) {
    native = createImportMemo()
    nativeMemos.set(memo, native)
  }
  return native.projectFiles(resolve(entry), root)
}

export async function importedFilesFingerprint(
  entry: string,
  root: string,
): Promise<string> {
  return fingerprint(resolve(entry), root)
}
