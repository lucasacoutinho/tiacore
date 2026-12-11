import type {
  TiaArtifactPublisherOptions,
  TiaArtifactPublishReceipt,
  TiaArtifactSink,
  TiaFilesystemArtifactSinkOptions,
} from '../core/artifacts.ts'
import { asyncNativeFunction, binding } from './binding.ts'
import { fromNative } from './errors.ts'

const publishGraphAsync = asyncNativeFunction(
  (addon) => addon.publishGraphAsync,
)
const putFilesystemArtifact = asyncNativeFunction(
  (addon) => addon.putFilesystemArtifact,
)

function invalidNumber(value: unknown): boolean {
  return typeof value === 'number' && !Number.isSafeInteger(value)
}

export class TiaArtifactPublisher {
  private readonly options: Omit<TiaArtifactPublisherOptions, 'sink'>
  private readonly sink: TiaArtifactSink | undefined

  constructor(options: TiaArtifactPublisherOptions) {
    const { sink, ...configuration } = options
    const { artifactId, group, parents = [], signing } = configuration
    if (invalidNumber(artifactId)) {
      throw new Error('TIA artifact id must be a safe integer')
    }
    if (invalidNumber(signing?.expiresInSeconds)) {
      throw new Error(
        'TIA artifact signing expiry must be between 1 second and 1 year',
      )
    }
    if (invalidNumber(group) || parents.some(invalidNumber)) {
      throw new Error(
        'TIA artifact group and parent ids must be safe integers or text',
      )
    }
    fromNative(() => binding().validatePublisher(configuration))
    this.sink = sink
    this.options = configuration
  }

  publish(): Promise<TiaArtifactPublishReceipt> {
    return this.write(false)
  }

  promote(): Promise<TiaArtifactPublishReceipt> {
    return this.write(true)
  }

  private write(promoted: boolean): Promise<TiaArtifactPublishReceipt> {
    const sink = this.sink
    return sink === undefined
      ? publishGraphAsync(this.options, promoted, Date.now())
      : publishGraphAsync(
          this.options,
          promoted,
          Date.now(),
          sink.name,
          async ([body, input]) => sink.put({ ...input, body }),
        )
  }
}

export function tia(
  options: TiaArtifactPublisherOptions,
): TiaArtifactPublisher {
  return new TiaArtifactPublisher(options)
}

export function createFilesystemArtifactSink(
  options: TiaFilesystemArtifactSinkOptions = {},
  root = process.cwd(),
): TiaArtifactSink {
  const { keep, maxAgeDays } = options.retention || {}
  if (keep !== undefined && !Number.isFinite(keep)) {
    throw new Error('TIA artifact retention keep must be a positive integer')
  }
  if (maxAgeDays !== undefined && !Number.isFinite(maxAgeDays)) {
    throw new Error(
      'TIA artifact retention maxAgeDays must be a positive number',
    )
  }
  const problem = fromNative(() =>
    binding().retentionProblem(options.retention),
  )
  if (problem !== null) throw new Error(problem)
  return {
    name: 'filesystem artifact sink',
    put: (input) =>
      putFilesystemArtifact(
        options,
        root,
        Buffer.from(input.body),
        input.key,
        input.contentType,
        input.sha256,
      ),
  }
}
