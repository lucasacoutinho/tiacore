// Package tiacore runs the native tiacore Go test adapter.
package tiacore

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"strings"
	"sync"

	"github.com/lucasacoutinho/tiacore/v3/sdks/go/internal/native"
)

const ProtocolVersion = 1

type Plan struct {
	Cached        []string            `json:"cached"`
	ChangedFiles  []string            `json:"changedFiles"`
	Mode          string              `json:"mode"`
	Protocol      int                 `json:"protocolVersion"`
	Reason        string              `json:"reason"`
	Reasons       map[string][]string `json:"reasons"`
	ResourceLocks []string            `json:"resourceLocks"`
	Selected      []string            `json:"selected"`
}

type Result struct {
	Plan     Plan
	Packages []string
	Status   int
	Success  bool
}

type Options struct {
	// TiacoreBinary overrides TIACORE_BIN and the lookup on PATH.
	TiacoreBinary   string
	Root            string
	CacheDirectory  string
	GoBinary        string
	PackagePatterns []string
	Project         string
	TestArguments   []string
	// Environment overrides the environment of the Go subprocesses.
	Environment map[string]string
	// EnvironmentAllowlist limits which process environment variables enter
	// the fingerprint. The Go toolchain environment is always included.
	EnvironmentAllowlist         []string
	EnvironmentFingerprintSuffix string
	ForceFull                    bool
	IgnoreChanges                []string
	OnUnknownChange              string
	JSONPlan                     bool
	Stdout                       io.Writer
	Stderr                       io.Writer
}

type Runner struct {
	options Options
}

func New(options Options) *Runner {
	return &Runner{options: options}
}

type planLine struct {
	Plan     Plan     `json:"plan"`
	Packages []string `json:"packages"`
}

func (runner *Runner) Run(ctx context.Context) Result {
	options := runner.options
	stdout, stderr := options.Stdout, options.Stderr
	if stdout == nil {
		stdout = os.Stdout
	}
	if stderr == nil {
		stderr = os.Stderr
	}
	binary, err := native.Resolve(options.TiacoreBinary)
	if err != nil {
		return reportError(stderr, fmt.Errorf("resolve native tiacore: %w", err))
	}
	cmd := native.Command(ctx, binary, options.arguments()...)
	if len(options.Environment) != 0 {
		encoded, err := json.Marshal(options.Environment)
		if err != nil {
			return reportError(stderr, err)
		}
		cmd.Env = append(cmd.Environ(), "TIACORE_GO_ENVIRONMENT="+string(encoded))
	}

	var writes sync.Mutex
	var diagnostic strings.Builder
	cmd.Stderr = writerFunc(func(data []byte) (int, error) {
		writes.Lock()
		defer writes.Unlock()
		const diagnosticLimit = 4096
		if remaining := diagnosticLimit - diagnostic.Len(); remaining > 0 {
			diagnostic.Write(data[:min(remaining, len(data))])
		}
		return stderr.Write(data)
	})
	output, err := cmd.StdoutPipe()
	if err != nil {
		return reportError(stderr, err)
	}
	if err := cmd.Start(); err != nil {
		return reportError(stderr, err)
	}

	stream := writerFunc(func(data []byte) (int, error) {
		writes.Lock()
		defer writes.Unlock()
		return stdout.Write(data)
	})
	plan, readErr := readOutput(bufio.NewReader(output), stream, options.JSONPlan)
	if readErr != nil && !errors.Is(readErr, io.EOF) {
		// Continue draining both pipes even if the caller's output writer fails.
		_, _ = io.Copy(io.Discard, output)
	}
	waitErr := cmd.Wait()
	if ctx.Err() != nil {
		return reportError(stderr, ctx.Err())
	}
	status := 0
	if waitErr != nil {
		var exit *exec.ExitError
		if !errors.As(waitErr, &exit) {
			return reportError(stderr, waitErr)
		}
		status = exit.ExitCode()
	}
	if readErr != nil {
		if errors.Is(readErr, io.EOF) && status != 0 {
			reason := strings.TrimSpace(diagnostic.String())
			if reason == "" {
				reason = waitErr.Error()
			}
			return failed(reason, status)
		}
		return reportError(stderr, fmt.Errorf("read native Go adapter output: %w", readErr))
	}
	return Result{Plan: plan.Plan, Packages: plan.Packages, Status: status, Success: status == 0}
}

func (options Options) arguments() []string {
	args := []string{"go", "--json"}
	for _, flag := range []struct{ name, value string }{
		{"root", options.Root},
		{"cache-dir", options.CacheDirectory},
		{"go", options.GoBinary},
		{"project", options.Project},
		{"env-fingerprint-suffix", options.EnvironmentFingerprintSuffix},
		{"on-unknown-change", options.OnUnknownChange},
	} {
		if flag.value != "" {
			args = append(args, "--"+flag.name+"="+flag.value)
		}
	}
	for _, flag := range []struct {
		name   string
		values []string
	}{
		{"packages", options.PackagePatterns},
		{"ignore-change", options.IgnoreChanges},
		{"env-allow", options.EnvironmentAllowlist},
	} {
		for _, value := range flag.values {
			args = append(args, "--"+flag.name+"="+value)
		}
	}
	if options.ForceFull {
		args = append(args, "--force")
	}
	return append(append(args, "--"), options.TestArguments...)
}

func readOutput(reader *bufio.Reader, destination io.Writer, jsonPlan bool) (planLine, error) {
	line, err := reader.ReadBytes('\n')
	if err != nil {
		return planLine{}, err
	}
	var plan planLine
	if err := json.Unmarshal(line, &plan); err != nil {
		return planLine{}, err
	}
	if plan.Plan.Protocol != ProtocolVersion || plan.Plan.Mode == "" {
		return planLine{}, errors.New("missing or incompatible native Go plan")
	}
	if jsonPlan {
		_, err = destination.Write(line)
	} else if plan.Plan.Reason != "Go package discovery failed" {
		err = writeSummary(destination, plan)
	}
	if err != nil {
		return planLine{}, err
	}
	_, err = io.Copy(destination, reader)
	return plan, err
}

func writeSummary(destination io.Writer, plan planLine) error {
	summary := fmt.Sprintf("tiacore-go: %s: %s", plan.Plan.Mode, plan.Plan.Reason)
	if len(plan.Packages) != 0 {
		summary += fmt.Sprintf(" (%d Go packages)", len(plan.Packages))
	}
	_, err := fmt.Fprintln(destination, summary)
	return err
}

type writerFunc func([]byte) (int, error)

func (write writerFunc) Write(data []byte) (int, error) { return write(data) }

func failed(reason string, status int) Result {
	return Result{Plan: Plan{Mode: "error", Protocol: ProtocolVersion, Reason: reason, Reasons: map[string][]string{}}, Status: status}
}

func reportError(stderr io.Writer, err error) Result {
	fmt.Fprintln(stderr, "tiacore-go:", err)
	return failed(err.Error(), 1)
}
