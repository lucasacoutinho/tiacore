# Go test impact analysis

The Go SDK and `tiacore-go` command require Go 1.23 or later and a native
`tiacore` binary with the `go` subcommand. Build the binary from this repository
with `cargo build -p tiacore-cli`. Set `TIACORE_BIN` to the built binary's
absolute path, or put it on `PATH`.

```sh
tiacore go --root . --packages './...' -- -v
```

## Install the SDK or launcher

The Go module lives at the repository root. Use the same release tag as your
native CLI. From your project's Go module, add the SDK with `go get`. To use the
optional `tiacore-go` launcher, run `go install`.

```sh
version="v$(tiacore --version)"
go get "github.com/lucasacoutinho/tiacore/v3/sdks/go@$version"
go install "github.com/lucasacoutinho/tiacore/v3/sdks/go/cmd/tiacore-go@$version"
```

To build the launcher from this directory instead, run
`go install -buildvcs=false ./cmd/tiacore-go`. The launcher accepts the same
flags as `tiacore go`.

## What runs

The first run executes all package patterns and records `.tia/go/state.json`
after a successful run. Later runs execute the packages affected by changes,
including compile-only packages. Go build flags such as `-tags` and `-race`
apply to discovery and execution. Local imports, including test-only imports,
are tracked even when they fall outside the requested package patterns.

Use `--force` or `TIA_FRESH=1` for a full run. Commands that narrow or skip test
execution, such as `-run`, `-short`, and `-list`, leave the baseline untouched.
Failed runs and runs during which source files change also leave it untouched.

An unknown changed file triggers a full run by default. Repeat `--ignore-change`
to exclude individual globs, or use `--on-unknown-change=ignore` to ignore all
unknown paths. Use `--cache-dir` for a separate baseline and `--json` to emit
the plan as the first line of stdout before the Go test output.

## CI environments

By default, the fingerprint includes the process environment apart from shell
bookkeeping and TIA run controls. Repeat `--env-allow` to include only named
variables. Include variables that can change build or test behavior. The Go
toolchain environment and test arguments are always included.

```sh
tiacore go --env-allow APP_ENV --env-allow CGO_CFLAGS -- -race
```

## Verify a selective run

Seed the baseline with a successful run. After making a change, run verification
with the same adapter options and test arguments. The verifier compares the
selective result with a fresh full run and leaves the baseline unchanged.

```sh
tiacore verify -- tiacore go
```

## Go API

```go
import tiacore "github.com/lucasacoutinho/tiacore/v3/sdks/go"

result := tiacore.New(tiacore.Options{
    Root:            ".",
    PackagePatterns: []string{"./..."},
    TestArguments:   []string{"-race"},
}).Run(ctx)
```

`Options.TiacoreBinary` takes precedence over `TIACORE_BIN` and `PATH`. Set
`Options.Stdout` and `Options.Stderr` to receive the live output. `Result`
returns the parsed plan, package arguments, and exit status.
