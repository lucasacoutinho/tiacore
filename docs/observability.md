# Observability

The Rust observer records spans and metrics for the CLI and instrumented runner
stages. Environment variables enable file, devtools, and OTLP outputs.

## Environment variables

| Variable               | Value                                        | Output                                                                             |
| ---------------------- | -------------------------------------------- | ---------------------------------------------------------------------------------- |
| `TIACORE_DEVTOOLS`     | `1`, `true`, `yes`, `on`, or a WebSocket URL | Spans and metrics. A truthy word selects `ws://localhost:34437`.                   |
| `TIACORE_OTLP_URL`     | OTLP over HTTP base URL                      | Traces at `/v1/traces`. The CLI also exports run metrics at `/v1/metrics`.         |
| `TIACORE_OTLP_HEADERS` | Comma-separated `name=value` pairs           | Request headers for OTLP. Values are percent-decoded. `doctor` shows header names. |
| `TIACORE_TRACE_FILE`   | File path                                    | JSON with the newest 10,000 finished spans for the path in the current process.    |
| `TIACORE_METRICS_FILE` | File path                                    | A Prometheus text snapshot.                                                        |
| `TIACORE_CRASH_DIR`    | Directory path                               | Crash reports. The default is `.tia/crashes`.                                      |

The observer accepts multiple outputs. The CLI flushes at command completion.
The TypeScript runner instrumentation flushes at the end of its observed
operation. A flush replaces the trace and metrics files and sends pending
network spans. Export failures leave the run outcome unchanged.

```sh
TIACORE_TRACE_FILE=trace.json TIACORE_METRICS_FILE=metrics.prom npx vitest run
```

## Spans and metrics

`tia.prepare` measures preparation in the runtime adapters. `tia.vitest.commit`
and `tia.store.commit` measure Vitest recording. CLI spans use
`tia.cli.<command>`, such as `tia.cli.protocol.validate`.

| Metric                | Type      | Meaning                                                                                  |
| --------------------- | --------- | ---------------------------------------------------------------------------------------- |
| `tia_runs_total`      | Counter   | Observed operations by outcome, one of `success`, `failure`, `defect`, or `interrupted`. |
| `tia_run_duration_ms` | Histogram | Wall time in milliseconds.                                                               |
| `tia_heap_used_bytes` | Gauge     | V8 heap in use at the end of an operation, when the caller supplies it.                  |

Trace JSON includes `processInstance`, `spans`, and `tiacore`. Each span has
`name`, `durationMs`, `status`, `attributes`, `traceId`, `spanId`,
`parentSpanId`, and `startUnixNanos`. `status` is `success`, `failure`, or
`interrupted`.

## `tiacore devtools`

The command listens on loopback and prints a summary of completed spans and the
latest metrics. Start the server before running the client.

```sh
npx tiacore devtools
```

In a second terminal, enable the client.

```sh
TIACORE_DEVTOOLS=1 npx vitest run
```

| Flag         | Default     | Accepted values                                       |
| ------------ | ----------- | ----------------------------------------------------- |
| `--port`     | `34437`     | `0` through `65535`. `0` asks the OS for a free port. |
| `--host`     | `localhost` | `localhost` or `127.0.0.1`.                           |
| `--interval` | `1000`      | At least 50 milliseconds between summary checks.      |

In a terminal, the summary redraws in place. When piped, the command prints a
new block when the summary changes. Ctrl-C stops the server. If the client
cannot reach the server, it prints a diagnostic to stderr.

## `tiacore doctor`

`doctor` reports the package version, platform, Node.js, Git, repository status,
and installed peers. It checks whether the cache and crash directories are
writable. `--cache-dir` selects a cache directory. The command also reports
observability settings.

The npm CLI loads the native addon before it runs these checks. See
[native addon loading](public-api.md#native-addon-loading) to diagnose an addon
load failure.

| Flag              | Behavior                                                                                                                                                     |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `--perf`          | Times cold prepare, commit, and warm prepare in a temporary Git project with 40 test files. The command reports a warning if it cannot run the timing check. |
| `--json`          | Prints an object with `tiacore`, `ok`, and `checks`. Check statuses are `ok`, `info`, `warn`, and `fail`. A successful timing check adds `perf`.             |
| `--output <path>` | Writes the JSON report to a file.                                                                                                                            |
| `--graph <file>`  | Validates a runner-neutral graph instead of checking the install. Success prints `ok`, `protocolVersion`, and `suites` in JSON.                              |

The command exits with status 1 if a check fails. An invalid graph also returns
a nonzero exit status.

## Crash reports

The native observer can write a JSON report for a panic. A report includes the
cause, command arguments, platform, architecture, runtime, and tiacore version.
Expected errors such as a missing input file do not produce a report. tiacore
redacts values of flags whose names include `token`, `secret`, `password`,
`passwd`, `credential`, `auth`, or `key`. The crash directory retains the newest
20 reports.
