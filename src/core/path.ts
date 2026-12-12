export type PathRejection =
  | 'absolute'
  | 'empty'
  | 'escape'
  | 'nul'
  | 'too-long'
  | 'uri'

export type NormalizedPath =
  | { readonly _tag: 'Accepted'; readonly path: string }
  | { readonly _tag: 'Rejected'; readonly reason: PathRejection }
