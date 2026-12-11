import { defineConfig, r, use } from '@lucasacoutinho/archer'

const allowed: Record<string, readonly string[]> = {
  core: [],
  evidence: [],
  probe: ['core'],
  native: ['core'],
  runners: ['core', 'native', 'probe', 'evidence'],
}

const loader = 'src/native/binding.ts'
const staticSources = { all: ['src/**', { not: loader }] }

export default defineConfig({
  // A baseline would accept violations silently.
  baseline: false,
  // The package sources only, as the rules below select them.
  projects: ['tsconfig.build.json'],
  rules: [
    r.acyclic('strict/no-cycles', 'src/**'),
    r.resolvable('strict/resolvable-dependencies', staticSources),
    r.resolvable('native/resolvable-dependencies', loader, {
      allowComputed: true,
      reason:
        'The addon path depends on the host platform and can be overridden by the user.',
    }),
    r.forbidUse('strict/strict-equality', 'src/**', use.looseEquality),
    // A layer may import local files only from itself and the layers listed.
    // Files outside every layer, such as `src/entries`, are not allowed either.
    ...Object.entries(allowed).map(([layer, dependencies]) =>
      r.onlyDependOn(
        `layers/${layer}`,
        `src/${layer}/**`,
        [layer, ...dependencies].map((name) => `src/${name}/**`),
        { localOnly: true },
      ),
    ),
    r.forbid(
      'boundaries/no-entrypoint-backedges',
      { all: [staticSources, { not: 'src/entries/**' }] },
      'src/entries/**',
      {
        reason:
          'Package entry points stay thin leaves of the dependency graph.',
      },
    ),
    r.forbid('native/no-entrypoint-backedges', loader, 'src/entries/**', {
      localOnly: true,
    }),
    // At most 799 lines, so every file stays under 800.
    r.maxLines('maintainability/source-size', 'src/**', 799),
  ],
})
