# Release process

Get maintainer approval before publishing, creating or moving a release tag,
pushing a release commit, or dispatching the release workflow.

## Prepare the candidate

1. Set `version` under `[workspace.package]` in `Cargo.toml`. Run
   `cargo check --workspace --exclude tiacore-ephyra` to refresh `Cargo.lock`.
2. Set the same version in `package.json`, all five `npm/*/package.json` files,
   and `src/core/version.ts`. Run
   `npm install --package-lock-only --ignore-scripts` to refresh both version
   fields in `package-lock.json`.
3. Set `version` under `[project]` in `sdks/python/pyproject.toml` using
   PEP 440. For example, write `3.0.0-rc.2` as `3.0.0rc2`.
4. Update the version assertion in `test/package/stable-release.test.ts` and the
   install commands in `README.md` and `docs/migration/2.x-to-3.0.md`.
5. Move the release notes under a version and date in `CHANGELOG.md`. Leave an
   empty `## Unreleased` heading above them.
6. Check the trusted publisher for the root package and each platform package.
   See [Configure trusted publishing](#configure-trusted-publishing).
7. Start verification from a clean checkout of the candidate commit.

## Verify the candidate

Use Node.js 26, a stable Rust toolchain with Clippy and rustfmt, Bun 1.4.4, and
the Lean toolchain in `proofs/lean-toolchain`. Install Go 1.23+ and Python 3.10+
for the SDK checks. Install pytest to include the plugin integration tests.

```sh
npm ci
npx playwright install chromium
npm run release:check
npm run check:go
npm run check:python
npm run check:platform-packages
npm run check:standalone-archives
npx vitest run test/package/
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

`npm run check:standalone-archives` uses the host CLI from `npm run build`. It
checks the archive checksum, extracts the CLI, and runs `--version` and `doctor`
with an empty `PATH`. On Linux and macOS it also runs `scripts/install.sh`
against the local archive and compares the binaries.

Run `native/bin/tiacore --help`. Check that the subcommand list includes `go`,
`cargo`, `gradle`, `maestro`, and `k6`. An unknown command followed by `--help`
can print the top-level help and exit successfully.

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

### Check the GitHub Release assets

The publish job builds the `tiacore-pytest` wheel and source distribution from
`sdks/python`. It installs the wheel and pytest in a clean virtual environment
and runs the SDK tests outside the source tree.

To reproduce the `release-assets` artifact locally, install the Python `build`
package. Use the same five native artifact directories as above.

```sh
python3 -m build --outdir .build/python-dist sdks/python
node scripts/stage-standalone-archives.ts --stage .build/release-assets --artifacts artifacts --python-dist .build/python-dist
(cd .build/release-assets && sha256sum --check SHA256SUMS.txt)
```

Check that `SHA256SUMS.txt` lists seven files for the candidate version.

- Four `tiacore-v<version>-<target>.tar.gz` archives for Linux and macOS
- One `tiacore-v<version>-x86_64-pc-windows-msvc.zip` archive
- The `tiacore-pytest` wheel (`.whl`) and source distribution (`.tar.gz`)

### Publish the packages and attach the assets

For a tagged release, match `v<version>` to the `package.json` version. The
workflow also accepts a published GitHub release or a manual dispatch. It
publishes the five platform packages before the root package through GitHub
Actions OIDC. It uses the `next` dist-tag for prereleases and `latest` for
stable releases. If a version already exists, the job skips it when its
`gitHead` matches the checked commit.

After npm publication, the
[Sync GitHub release workflow](../.github/workflows/github-release.yml) verifies
the checksums and uploads the seven files and `SHA256SUMS.txt`. For an existing
npm publication, a manual sync takes the tag or commit as `revision`. A manual
sync has no `release-assets` artifact and skips the asset upload.
