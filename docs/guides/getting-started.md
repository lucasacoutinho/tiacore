# Getting started

tiacore adapters all expose `tia()`, but they integrate at the boundary native
to each runner. Start with one runner, record a full baseline, then run the same
command again to verify replay before adding CI restoration.

## Requirements

- The npm package requires Node.js `^22.12.0 || >=24.0.0`. It is ESM only. From
  CommonJS, use `require()` on Node.js 22.12 or newer.
- Vitest requires version 4.1 or 5.
- The standalone `node:test` adapter gets precise non-executing discovery on
  Node.js 22.15 and newer.
- Playwright requires version 1.46 or newer.
- CI tests the Bun adapter on Bun 1.4.4. The Vitest plugin under Bun
  (`bunx --bun vitest run`) is best-effort.

## Install

Install the package from npm. The release tarball includes the native addon for
[five platform targets](../public-api.md#native-addon-loading).

```sh
npm install -D @lucasacoutinho/tiacore
```

To install from Git, first install a stable Rust toolchain. The package's
`prepare` script builds the native addon and the ESM package for the host.

```sh
npm install -D github:lucasacoutinho/tiacore#<commit>
```

Bun does not install a Git dependency's development dependencies, so `prepare`
installs the pinned build toolchain with npm, builds, and removes it. Bun runs
the `prepare` script only for packages listed in `trustedDependencies`.

To install a tarball from a checkout, build it and pack it.

```sh
npm ci
npm run build
npm pack
npm install --save-dev /path/to/tiacore/lucasacoutinho-tiacore-<version>.tgz
```

Add `.tia/` to `.gitignore`. For a custom addon path, set
`TIACORE_NATIVE_BINDING` before you start the runner.

## Vitest

```ts
// vitest.config.ts
import { defineConfig } from 'vitest/config'
import { tia } from '@lucasacoutinho/tiacore/vitest'

export default defineConfig({
  plugins: [tia()],
  test: {
    include: ['src/**/*.test.ts'],
  },
})
```

Run your existing Vitest command.

```sh
npx vitest run
```

The root `@lucasacoutinho/tiacore` export remains a compatibility alias, but new
configs should use `/vitest`. Watch mode and explicit Vitest file, project,
name, related-file, changed-file, tag, or exclusion filters remain native Vitest
operations and do not replace the reusable full-suite graph. Tiacore prints one
line that names the bypass, such as
`tiacore: bypassed, native selection (--exclude) in use; graph not updated`, and
leaves the graph unchanged. `log: false` hides the line.

On Vitest 4.1 with Vite 6 or 7, running from a project root reached through a
symbolic link drops source dependencies because Vite leaves `config.root` in the
symlink spelling while module IDs use the real path. `tiacore doctor` warns when
it sees that setup. Run from the real path or upgrade to Vite 8 and Vitest 5.

## Playwright

Wrap the test fixture once.

```ts
// e2e/fixture.ts
import { expect, test as base } from '@playwright/test'
import { tia } from '@lucasacoutinho/tiacore/playwright'

export const test = tia(base)
export { expect }
```

Append the tiacore reporter to the existing reporters.

```ts
// playwright.config.ts
import { defineConfig } from '@playwright/test'
import { tia } from '@lucasacoutinho/tiacore/playwright'

export default defineConfig({
  reporter: [['line'], ['html', { open: 'never' }], tia()],
  testDir: './e2e',
})
```

Run Playwright through the adapter.

```ts
// e2e/run-tia.ts
import { tia } from '@lucasacoutinho/tiacore/playwright'

const result = await tia({
  config: 'playwright.config.ts',
  name: 'qa',
  root: process.cwd(),
}).run(process.argv.slice(2))

process.exitCode = result.success ? 0 : 1
```

Chromium traces executed ranges through source maps. Other browsers use the
conservative source-map file list. Later runs preserve Playwright workers,
projects, retries, and dependencies. A no-change replay does not launch the
configured web servers.

## Node and Bun

Keep the runner imports in your tests. Create `run-tia.mjs`.

```js
// run-tia.mjs
import { tia } from '@lucasacoutinho/tiacore/node'

const result = await tia({
  concurrency: 4,
  files: ['test/**/*.test.mjs'],
}).run()

process.exitCode = result.success ? 0 : 1
```

Use `node run-tia.mjs`. For Bun, change the import to
`@lucasacoutinho/tiacore/bun`, use Bun test globs, and run `bun run-tia.mjs`.
Files run concurrently up to the configured bound. Cases within one file stay
sequential.

## Jest

Run Jest as a standalone command or schedule it as a workspace lane. To add
runtime selection and cached outcomes, implement the
[TypeScript adapter contract](custom-adapters.md).

## Workspace orchestration

Use the workspace adapter to run independent lanes concurrently while preserving
dependencies and exclusive resources.

```js
// tiacore.config.mjs
import { tia } from '@lucasacoutinho/tiacore/workspace'

export default tia({
  concurrency: 4,
  lanes: [
    { id: 'unit', command: 'npm', arguments: ['run', 'test:unit'] },
    { id: 'types', command: 'npm', arguments: ['run', 'typecheck'] },
    {
      id: 'browser-qa',
      command: 'npm',
      arguments: ['run', 'test:e2e'],
      dependsOn: ['types'],
      resourceLocks: ['qa-web-server'],
    },
  ],
})
```

Run `tiacore run --config tiacore.config.mjs`. A lane may contain a command or
another adapter runner. Each adapter owns its impact plan.

## Rebuild a baseline

Use `TIA_FRESH=1` to record a replacement graph with a full run.

```sh
TIA_FRESH=1 npm test
```

Use `TIA=0` to bypass tiacore entirely. This does not update the graph.
