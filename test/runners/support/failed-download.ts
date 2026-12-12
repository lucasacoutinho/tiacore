import { once } from 'node:events'
import { createServer, type AddressInfo } from 'node:net'

import { onTestFinished } from 'vitest'

/** Fail downloads immediately even on hosts that silently drop traffic to closed ports. */
export async function failedDownloadOrigin(): Promise<string> {
  const server = createServer((socket) => socket.destroy())
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  onTestFinished(() => server[Symbol.asyncDispose]())
  return `http://127.0.0.1:${(server.address() as AddressInfo).port}`
}
