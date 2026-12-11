export interface SelectionItem {
  readonly id: string
  /** Key of the group the item belongs to. */
  readonly group: string
  /** Recorded dependencies of the item itself. */
  readonly deps: readonly string[]
  /** Items that must also run when this one runs. */
  readonly needs: readonly string[]
  /** A previous failure that must run again. */
  readonly rerun: boolean
}

export interface SelectionGroup {
  readonly key: string
  /** A changed path equal to this file selects the whole group. */
  readonly file: string | undefined
  /** Group-level dependencies, such as a test file's module-level edges. */
  readonly coarse: readonly string[]
  /** False when per-item edges are incomplete for this group. */
  readonly exact: boolean
  /** A whole-group failure that must run again. */
  readonly rerun: boolean
}

export interface SelectionProblem {
  readonly items: readonly SelectionItem[]
  readonly groups: readonly SelectionGroup[]
  /** Paths known to be unrelated to every item, in addition to all recorded paths. */
  readonly known: Iterable<string>
  /** Changed paths that matched an invalidator, with the invalidator's reason. */
  readonly structural: ReadonlyMap<string, string>
  readonly onUnknown: 'full' | 'ignore'
  /** Normalized changed paths in the order the caller wants trips reported. */
  readonly changes: readonly string[]
}

export type FullCause =
  | {
      readonly _tag: 'Structural'
      readonly path: string
      readonly reason: string
    }
  | { readonly _tag: 'Unknown'; readonly path: string }

export type GroupReason =
  | { readonly _tag: 'Rerun' }
  | { readonly _tag: 'File'; readonly path: string }
  | { readonly _tag: 'Residue'; readonly path: string }

export type ItemReason =
  | { readonly _tag: 'Rerun' }
  | { readonly _tag: 'Dependency'; readonly path: string }
  | { readonly _tag: 'Group'; readonly reason: GroupReason }
  | { readonly _tag: 'NeededBy'; readonly id: string }

export type Selection =
  | { readonly _tag: 'Full'; readonly cause: FullCause }
  | {
      readonly _tag: 'Only'
      /** Selected item ids in code-unit order. */
      readonly items: readonly string[]
      /** Keys of groups selected as a whole, in code-unit order. */
      readonly groups: readonly string[]
      readonly itemReasons: ReadonlyMap<string, readonly ItemReason[]>
      readonly groupReasons: ReadonlyMap<string, readonly GroupReason[]>
    }
