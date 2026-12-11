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

export class TiaArtifactPublisher {
  private readonly options: Omit<TiaArtifactPublisherOptions, 'sink'>
  private readonly sink: TiaArtifactSink | undefined

  constructor(options: TiaArtifactPublisherOptions) {
    const { sink, ...configuration } = options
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
      ? publishGraphAsync(this.options, promoted)
      : publishGraphAsync(
          this.options,
          promoted,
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
