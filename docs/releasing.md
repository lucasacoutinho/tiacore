# Release process

Get maintainer approval before publishing, creating or moving a release tag,
pushing a release commit, or dispatching the release workflow.

## Prepare the candidate

1. Set the version in `Cargo.toml` under `[workspace.package]`. Refresh the
   workspace crate versions in `Cargo.lock`.
2. Set the same version in `package.json`, both version fields in
   `package-lock.json`, each `npm/<triple>/package.json`, and
   `src/core/version.ts`. Update the version expectation in
   `test/package/stable-release.test.ts`.
3. Set the release heading in `CHANGELOG.md` to the version and date.
4. Check the trusted publisher for the root package and each platform package.
   See [Configure trusted publishing](#configure-trusted-publishing).
5. Start from a clean checkout of the candidate commit.

## Verify the candidate

Use Node.js 26, a stable Rust toolchain with Clippy and rustfmt, Bun 1.4.4, and
the Lean toolchain in `proofs/lean-toolchain`. Install Chromium so the browser
suites run.

```sh
npm ci
npx playwright install chromium
npm run release:check
npm run check:platform-packages
```

`release:check` runs the npm checks, including `check:proofs` and
`check:vectors`, then runs `npm audit --omit=dev` and `npm pack --dry-run`.
Require these jobs on the same candidate revision. The
[CI workflow](../.github/workflows/ci.yml) pins the verifier tools and shows the
Linux setup.

| Gate                     | Requirement                                                                                                                              |
| ------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------- |
| `npm run check:rust`     | Rust formatting, Clippy, and workspace tests excluding `tiacore-ephyra`.                                                                 |
| `npm run check:go`       | Builds `tiacore-cli` and runs `sdks/go` with `-race` and `go vet`.                                                                       |
| `npm run check:python`   | Builds `tiacore-cli` and runs the `sdks/python` unit, tracer, plugin, and verification suite.                                            |
| `npm run check:anneal`   | Anneal verification of `tiacore-scalar`. CI checks that Receipt v3 reports `crate_verified` with no taint and `linux_bwrap` elaboration. |
| `npm run check:verus`    | Verus verification of `tiacore-core`. CI rejects `external_body`, `admit()`, and `assume()`.                                             |
| `npm run check:proofs`   | Lean build and axiom audit, selection vectors, and Rust differential fuzzing against Lean.                                               |
| `npm run test:ephyra`    | Ephyra generator checks and coverage-guided properties.                                                                                  |
| `npm run test:tear`      | Tear runs the Rust and TypeScript suites.                                                                                                |
| `npm run test:tear:pins` | Tear replays the regression tokens in `tear.pins.json`.                                                                                  |

Require the Node.js 22.12, 24, and 26 CI checks and all five native builds.
Require the native smoke jobs for macOS arm64, Windows x64, and Linux arm64.
`npm run check:platform-packages` packs the root package and the host platform
package. It installs both offline using the npm cache from `npm ci`. It checks
that the root tarball stays below 2 MB and contains zero addon files. It also
runs both CLIs and checks a standalone protocol plan.

## Configure trusted publishing

Configure a GitHub Actions trusted publisher for `@lucasacoutinho/tiacore` and
each of the five platform packages in the table below. In each package's npm
settings, set the organization to `lucasacoutinho`, the repository to `tiacore`,
and the workflow filename to `publish.yml`. Set the environment to `npm` and
allow `npm publish`. See the
[npm trusted publishing guide](https://docs.npmjs.com/trusted-publishers/).

If a platform package has no npm settings yet, stage its first version from the
checked build. For example, run these commands for the Linux x64 prerelease.

```sh
npm pkg set "gitHead=$(git rev-parse HEAD)" --prefix .build/release/npm/linux-x64-gnu
npm stage publish .build/release/npm/linux-x64-gnu --access public --tag next
```

Use `--tag latest` for a stable release. Approve the staged version, then
configure the trusted publisher. See
[npm staged publishing](https://docs.npmjs.com/staged-publishing/).

## Publish the checked revision

The [Publish package workflow](../.github/workflows/publish.yml) builds a
napi-rs addon and a standalone Rust CLI for each target.

| Rust target                 | npm platform package                      |
| --------------------------- | ----------------------------------------- |
| `x86_64-unknown-linux-gnu`  | `@lucasacoutinho/tiacore-linux-x64-gnu`   |
| `aarch64-unknown-linux-gnu` | `@lucasacoutinho/tiacore-linux-arm64-gnu` |
| `aarch64-apple-darwin`      | `@lucasacoutinho/tiacore-darwin-arm64`    |
| `x86_64-apple-darwin`       | `@lucasacoutinho/tiacore-darwin-x64`      |
| `x86_64-pc-windows-msvc`    | `@lucasacoutinho/tiacore-win32-x64-msvc`  |

The publish job copies the downloaded Linux x64 build into `native/` and sets
`TIACORE_SKIP_NATIVE_BUILD=1` for the release checks. After the checks pass, the
job stages the packages. To stage locally, put the five downloaded
`native-<target>` artifact directories under `artifacts/`. Run the build to
generate `dist/`, then run the staging script.

```sh
node scripts/stage-platform-packages.ts --stage .build/release --artifacts artifacts
```

The staged platform packages are in `.build/release/npm/`. The root package in
`.build/release/root/` lists all five as exact-version optional dependencies.

For a tagged release, match `v<version>` to the `package.json` version. The
workflow also accepts a published GitHub release or a manual dispatch. It
publishes the five platform packages before the root package through GitHub
Actions OIDC. It uses the `next` dist-tag for prereleases and `latest` for
stable releases. If a version already exists, the job skips it when its
`gitHead` matches the checked commit. After publication, the workflow syncs the
matching GitHub Release. For a release that already exists on npm, use the
[Sync GitHub release workflow](../.github/workflows/github-release.yml) with the
published tag or commit as `revision`.
