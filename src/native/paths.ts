import { nativeFunction } from './binding.ts'

export function slash(path: string): string {
  return path.replaceAll('\\', '/')
}

export const projectRelative = nativeFunction((addon) => addon.projectRelative)
export const resolveCacheDir = nativeFunction((addon) => addon.resolveCacheDir)
export const trackedFile = nativeFunction((addon) => addon.trackedFile)

export function projectFile(root: string, path: string): string | null {
  const file = projectRelative(root, path)
  return file === '' ? null : file
}

export function isInside(root: string, path: string): boolean {
  return projectRelative(root, path) !== null
}
