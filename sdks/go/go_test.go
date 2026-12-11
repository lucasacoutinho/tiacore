package tiacore

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
)

func nativeBinary(t *testing.T) string {
	t.Helper()
	if path := os.Getenv("TIACORE_BIN"); path != "" {
		return path
	}
	for _, profile := range []string{"debug", "release"} {
		path, err := filepath.Abs(filepath.Join("..", "..", "target", profile, executable("tiacore")))
		if err != nil {
			t.Fatal(err)
		}
		if _, err := os.Stat(path); err == nil {
			return path
		}
	}
	t.Fatal("Build cargo build -p tiacore-cli or set TIACORE_BIN to the native binary")
	return ""
}

func executable(name string) string {
	if runtime.GOOS == "windows" {
		return name + ".exe"
	}
	return name
}

func configureGo(t *testing.T) {
	t.Helper()
	t.Setenv("GOFLAGS", "-p=2")
	t.Setenv("GOWORK", "off")
	t.Setenv("GOTOOLCHAIN", "local")
	t.Setenv("GOMAXPROCS", "2")
	for _, name := range []string{"TIA_FRESH", "TIA_VERIFICATION_DIRECTORY", "TIA_VERIFICATION_PHASE", "TIA_VERIFICATION_SNAPSHOT_PATH", "TIA_CACHE_DIR"} {
		if previous, exists := os.LookupEnv(name); exists {
			t.Cleanup(func() { _ = os.Setenv(name, previous) })
			if err := os.Unsetenv(name); err != nil {
				t.Fatal(err)
			}
		}
	}
}

func writeFixture(t *testing.T, root, name, content string) {
	t.Helper()
	path := filepath.Join(root, name)
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}

func project(t *testing.T) string {
	t.Helper()
	root := t.TempDir()
	writeFixture(t, root, "go.mod", "module example.com/sdk\n\ngo 1.23\n")
	for _, pkg := range []string{"alpha", "beta"} {
		writeFixture(t, root, pkg+"/value_test.go", fmt.Sprintf("package %s\nimport \"testing\"\nfunc TestValue(t *testing.T) {}\n", pkg))
	}
	return root
}

func TestRunnerPlansStreamsAndPreservesSuccessfulState(t *testing.T) {
	configureGo(t)
	binary := nativeBinary(t)
	t.Setenv("TIACORE_BIN", "missing-native-binary")
	var stdout, stderr bytes.Buffer
	options := Options{
		TiacoreBinary: binary,
		Root:          project(t),
		JSONPlan:      true,
		TestArguments: []string{"-json"},
		Stdout:        &stdout,
		Stderr:        &stderr,
	}
	run := func() Result {
		stdout.Reset()
		stderr.Reset()
		return New(options).Run(context.Background())
	}
	cold := run()
	if !cold.Success || cold.Plan.Mode != "full" || cold.Plan.Protocol != ProtocolVersion {
		t.Fatalf("cold run: %+v\n%s", cold, &stderr)
	}
	line, events, ok := strings.Cut(stdout.String(), "\n")
	var envelope planLine
	if err := json.Unmarshal([]byte(line), &envelope); !ok || err != nil || envelope.Plan.Mode != cold.Plan.Mode {
		t.Fatalf("plan line %q: %v", line, err)
	}
	if !strings.Contains(events, `"Action":"pass"`) || !strings.Contains(events, `"Package":"example.com/sdk/alpha"`) {
		t.Fatalf("go test events missing: %s", events)
	}
	if clean := run(); !clean.Success || clean.Plan.Mode != "skip" || len(clean.Packages) != 0 {
		t.Fatalf("clean run: %+v\n%s", clean, &stderr)
	}

	writeFixture(t, options.Root, "alpha/value_test.go", "package alpha\nimport \"testing\"\nfunc TestValue(t *testing.T) { t.Fatal(\"broken\") }\n")
	path := filepath.Join(options.Root, ".tia", "go", "state.json")
	before, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	failed := run()
	if failed.Success || failed.Status != 1 || failed.Plan.Mode != "selective" ||
		strings.Join(failed.Packages, ",") != "example.com/sdk/alpha" || !strings.Contains(stdout.String(), "broken") {
		t.Fatalf("failing run: %+v\n%s\n%s", failed, &stdout, &stderr)
	}
	after, err := os.ReadFile(path)
	if err != nil || !bytes.Equal(before, after) {
		t.Fatalf("failing run changed the successful state: %v", err)
	}
}

func TestNativeVerificationComparesSelectiveAndFullRuns(t *testing.T) {
	configureGo(t)
	binary := nativeBinary(t)
	t.Setenv("TIACORE_BIN", binary)
	root := project(t)
	var output bytes.Buffer
	if cold := New(Options{Root: root, Stdout: &output, Stderr: &output}).Run(context.Background()); !cold.Success {
		t.Fatalf("seed baseline: %+v\n%s", cold, &output)
	}
	statePath := filepath.Join(root, ".tia", "go", "state.json")
	before, err := os.ReadFile(statePath)
	if err != nil {
		t.Fatal(err)
	}
	writeFixture(t, root, "alpha/value_test.go", "package alpha\nimport \"testing\"\nfunc TestValue(t *testing.T) {} // updated\n")
	receiptPath := filepath.Join(t.TempDir(), "receipt.json")
	command := exec.Command(binary, "verify", "--cwd", root, "--output", receiptPath, "--", binary, "go")
	if result, err := command.CombinedOutput(); err != nil {
		t.Fatalf("tiacore verify: %v\n%s", err, result)
	}
	body, err := os.ReadFile(receiptPath)
	if err != nil {
		t.Fatal(err)
	}
	var receipt struct {
		Verified    bool
		Success     bool
		Performance struct {
			SelectiveExecutedTests int
			FullExecutedTests      int
		}
	}
	if err := json.Unmarshal(body, &receipt); err != nil {
		t.Fatal(err)
	}
	if !receipt.Verified || !receipt.Success || receipt.Performance.SelectiveExecutedTests != 1 ||
		receipt.Performance.FullExecutedTests != 2 {
		t.Fatalf("unexpected verification receipt: %s", body)
	}
	after, err := os.ReadFile(statePath)
	if err != nil || !bytes.Equal(before, after) {
		t.Fatalf("verification changed the baseline: %v", err)
	}
}

func TestRunnerStreamsBeforeThePackageCompletes(t *testing.T) {
	configureGo(t)
	root := project(t)
	marker := filepath.Join(t.TempDir(), "output-received")
	writeFixture(t, root, "alpha/value_test.go", `package alpha
import ("os"; "testing"; "time")
func TestValue(t *testing.T) {
	t.Log("live-output-marker")
	path := os.Getenv("TIACORE_TEST_MARKER")
	for i := 0; i < 200; i++ {
		if _, err := os.Stat(path); err == nil { return }
		time.Sleep(20 * time.Millisecond)
	}
	t.Fatal("stdout was not forwarded")
}
`)
	var stdout, stderr bytes.Buffer
	writer := writerFunc(func(data []byte) (int, error) {
		count, err := stdout.Write(data)
		if err == nil && bytes.Contains(stdout.Bytes(), []byte("live-output-marker")) {
			err = os.WriteFile(marker, nil, 0o644)
		}
		return count, err
	})
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	options := Options{
		TiacoreBinary:   nativeBinary(t),
		Root:            root,
		PackagePatterns: []string{"./alpha"},
		TestArguments:   []string{"-json", "-count=1"},
		Environment:     map[string]string{"TIACORE_TEST_MARKER": marker},
		Stdout:          writer,
		Stderr:          &stderr,
	}
	if result := New(options).Run(ctx); !result.Success {
		t.Fatalf("live output: %+v\n%s\n%s", result, &stdout, &stderr)
	}
}

func TestCommandForwardsFlagsAndExitStatus(t *testing.T) {
	configureGo(t)
	t.Setenv("TIACORE_BIN", nativeBinary(t))
	wrapper := filepath.Join(t.TempDir(), executable("tiacore-go"))
	if result, err := exec.Command("go", "build", "-buildvcs=false", "-o", wrapper, "./cmd/tiacore-go").CombinedOutput(); err != nil {
		t.Fatalf("build wrapper: %v\n%s", err, result)
	}
	root := project(t)
	writeFixture(t, root, "alpha/value_test.go", "package alpha\nimport \"testing\"\nfunc TestValue(t *testing.T) { t.Fatal(\"expected exit status\") }\n")
	output, err := exec.Command(wrapper, "-root", root, "-packages", "./alpha", "--json", "--", "-count=1").CombinedOutput()
	exit, ok := err.(*exec.ExitError)
	if !ok || exit.ExitCode() != 1 || !bytes.Contains(output, []byte("expected exit status")) {
		t.Fatalf("wrapper exit: %v\n%s", err, output)
	}
}
