import * as Effect from 'effect/Effect'
import * as Flag from 'effect/cli/Flag'
import * as Option from 'effect/Option'
import * as Schema from 'effect/Schema'

import { parseImpactGraph } from '../wire/decode.ts'
import { TiaInvalid } from '../wire/errors.ts'
import { attempt, readJson } from './io.ts'

const ChangeSet = Schema.Union([
  Schema.mutable(Schema.Array(Schema.String)),
  Schema.Struct({ files: Schema.mutable(Schema.Array(Schema.String)) }),
])
const decodeChangeSet = Schema.decodeUnknownEffect(ChangeSet)

export const output = Flag.String('output').pipe(
  Flag.withDescription('write JSON to a file or -'),
  Flag.optional,
)

export const outputPath = (value: Option.Option<string>): string | undefined =>
  Option.getOrUndefined(value)

/** The changed paths of a change set file: a string array or `{ files }`. */
export const readChanges = Effect.fnUntraced(function* (path: string) {
  const value = yield* readJson(path)
  const changes = yield* decodeChangeSet(value).pipe(
    Effect.mapError(
      () =>
        new TiaInvalid({
          message:
            'TIA change set must be a string array or an object with files',
        }),
    ),
  )
  return Array.isArray(changes) ? changes : changes.files
})

export const readGraph = Effect.fnUntraced(function* (path: string) {
  const value = yield* readJson(path)
  return yield* attempt(() => parseImpactGraph(value))
})
