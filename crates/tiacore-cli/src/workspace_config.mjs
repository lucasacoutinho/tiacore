import { createInterface } from 'node:readline'
import { pathToFileURL } from 'node:url'

const [location, config] = process.argv.slice(1)
const write = process.stdout.write.bind(process.stdout)
const send = (message) => write(JSON.stringify(message) + '\n')
process.stdout.write = (chunk, encoding, callback) => {
  const text = typeof chunk === 'string' ? chunk : Buffer.from(chunk).toString()
  const written = send({ stdout: text })
  const done = typeof encoding === 'function' ? encoding : callback
  done?.()
  return written
}
const message = (error) =>
  error instanceof Error ? error.message : String(error)
const runners = new Map()

try {
  const module = await import(pathToFileURL(location).href)
  const configured = module.default ?? module.workspace
  if (configured === undefined) {
    throw new Error(
      `TIA workspace config ${config} must export default or workspace`,
    )
  }
  if (typeof configured?.run === 'function' && !('lanes' in configured)) {
    const receipt = await configured.run()
    send({ id: 0, result: { receipt, success: Boolean(receipt?.success) } })
  } else {
    const { lanes, concurrency, failFast, root } = configured
    if (!Array.isArray(lanes))
      throw new Error('TIA workspace options lanes Expected array')
    if (concurrency !== undefined && !Number.isFinite(concurrency)) {
      throw new Error(
        'TIA workspace options concurrency Expected a finite number',
      )
    }
    const options = {
      concurrency,
      failFast,
      root,
      lanes: lanes.map((lane) => {
        const {
          id,
          command,
          arguments: args,
          cwd,
          dependsOn,
          environment,
          resourceLocks,
          runner,
        } = lane
        if ((command === undefined) === (runner === undefined)) {
          throw new Error(
            `TIA workspace lane ${id} must define exactly one command or runner`,
          )
        }
        if (runner !== undefined) {
          if (typeof runner?.run !== 'function') {
            throw new Error(
              'TIA workspace options runner Expected an object with a run() method',
            )
          }
          runners.set(id, runner)
        }
        return {
          id,
          command: command ?? 'node',
          arguments: args,
          cwd,
          dependsOn,
          environment,
          resourceLocks,
        }
      }),
    }
    send({ id: 0, result: { options, runners: [...runners.keys()] } })
    if (runners.size > 0) {
      const input = createInterface({ input: process.stdin })
      input.on('line', async (line) => {
        const { id, lane } = JSON.parse(line)
        try {
          send({ id, result: await runners.get(lane).run() })
        } catch (error) {
          send({ id, error: message(error) })
        }
      })
    }
  }
} catch (error) {
  send({ id: 0, error: message(error) })
}
