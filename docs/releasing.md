# Release process

Get maintainer approval before publishing, creating or moving a release tag,
pushing a release commit, or dispatching the release workflow.

## Prepare the candidate

1. Set the version in `Cargo.toml` under `[workspace.package]`. Refresh the
   workspace crate versions in `Cargo.lock`.
2. Set the same version in `package.json`, both version fields in
   `package-lock.json`, and `src/core/version.ts`. Update the version
   expectation in `test/package/stable-release.test.ts`.
3. Set the release heading in `CHANGELOG.md` to the version and date.
4. Check that the npm trusted publisher names `lucasacoutinho/tiacore` and
   `publish.yml`. Check that the repository has an `npm` Actions environment and
   that `package.json` names the same repository.
5. Start from a clean checkout of the candidate commit.

## Verify the candidate

Use Node.js 26, a stable Rust toolchain with Clippy and rustfmt, Bun 1.4.4, and
the Lean toolchain in `proofs/lean-toolchain`. Install Chromium so the browser
suites run.

```sh
npm ci
npx playwright install chromium
npm run release:check
```

`release:check` runs the npm checks, including `check:proofs` and
`check:vectors`, then runs `npm audit --omit=dev` and `npm pack --dry-run`.
Require these jobs on the same candidate revision. The
[CI workflow](../.github/workflows/ci.yml) pins the verifier tools and shows the
Linux setup.

| Gate                   | Requirement                                                                                                                              |
| ---------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| `npm run check:rust`   | Rust formatting, Clippy, and workspace tests excluding `tiacore-ephyra`.                                                                 |
| `npm run check:anneal` | Anneal verification of `tiacore-scalar`. CI checks that Receipt v3 reports `crate_verified` with no taint and `linux_bwrap` elaboration. |
| `npm run check:verus`  | Verus verification of `tiacore-core`. CI rejects `external_body`, `admit()`, and `assume()`.                                             |
| `npm run check:proofs` | Lean build and axiom audit, selection vectors, and Rust differential fuzzing against Lean.                                               |
| `npm run test:ephyra`  | Ephyra generator checks and coverage-guided properties.                                                                                  |
| `npm run test:tear`    | Tear runs the Rust and TypeScript suites.                                                                                                |

Require the Node.js 22.12, 24, and 26 CI checks and all five native builds.
Inspect the tarball for the addon files. Check that it excludes `.tia/`,
coverage, test fixtures, and execution logs. Install the tarball in a scratch
project and run `tiacore --version`, a Vitest record and replay cycle, and
`tiacore verify`.

## Publish the checked revision

The [Publish package workflow](../.github/workflows/publish.yml) builds these
napi-rs targets separately.

| Rust target                 | Binary suffix     |
| --------------------------- | ----------------- |
| `x86_64-unknown-linux-gnu`  | `linux-x64-gnu`   |
| `aarch64-unknown-linux-gnu` | `linux-arm64-gnu` |
| `aarch64-apple-darwin`      | `darwin-arm64`    |
| `x86_64-apple-darwin`       | `darwin-x64`      |
| `x86_64-pc-windows-msvc`    | `win32-x64-msvc`  |

The publish job downloads all five binaries into `dist/native/` and sets
`TIACORE_SKIP_NATIVE_BUILD=1`. It runs the Rust checks and `release:check`, then
verifies that each expected binary exists and is nonempty.

For a tagged release, match `v<version>` to the `package.json` version. The
workflow also accepts a published GitHub release or a manual dispatch. It
publishes to npm through GitHub Actions OIDC and uses the `next` dist-tag for
prereleases. After publication, it syncs the matching GitHub Release. For a
release that already exists on npm, use the
[Sync GitHub release workflow](../.github/workflows/github-release.yml) with the
published tag or commit as `revision`.
