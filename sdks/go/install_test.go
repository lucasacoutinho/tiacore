package tiacore

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func TestInstallFromReleaseTag(t *testing.T) {
	configureGo(t)
	const project = "github.com/lucasacoutinho/tiacore"
	const sdk = project + "/v3/sdks/go"
	const tag = "v3.0.1"
	repo, consumer := t.TempDir(), t.TempDir()

	// Fetch the public path from a local Git tag, without a go.mod replace.
	t.Setenv("GOMODCACHE", t.TempDir())
	t.Setenv("GOBIN", t.TempDir())
	t.Setenv("GOFLAGS", os.Getenv("GOFLAGS")+" -modcacherw")
	t.Setenv("GOPROXY", "off")
	t.Setenv("GONOPROXY", project)
	t.Setenv("GONOSUMDB", project)
	config := filepath.Join(t.TempDir(), "gitconfig")
	env := []string{"GIT_ALLOW_PROTOCOL=file", "GIT_CONFIG_NOSYSTEM=1", "GIT_CONFIG_GLOBAL=" + config}
	for _, entry := range os.Environ() {
		if !strings.HasPrefix(entry, "GIT_") {
			env = append(env, entry)
		}
	}
	run := func(dir, name string, args ...string) {
		t.Helper()
		cmd := exec.Command(name, args...)
		cmd.Dir = dir
		cmd.Env = env
		if output, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("%s: %v\n%s", cmd, err, output)
		}
	}

	if err := os.CopyFS(filepath.Join(repo, "sdks", "go"), os.DirFS(".")); err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{"go.mod", "sdks/go.mod"} {
		data, err := os.ReadFile(filepath.Join("..", "..", path))
		if os.IsNotExist(err) {
			continue
		}
		if err != nil {
			t.Fatal(err)
		}
		writeFixture(t, repo, path, string(data))
	}
	run(repo, "git", "config", "--file", config, "url."+filepath.ToSlash(repo)+".insteadOf", "https://"+project)
	run(repo, "git", "config", "--file", config, "maintenance.auto", "false")
	run(repo, "git", "config", "--file", config, "gc.auto", "0")
	run(repo, "git", "init", "-q")
	run(repo, "git", "add", ".")
	run(repo, "git", "-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "release")
	run(repo, "git", "tag", tag)

	run(consumer, "go", "mod", "init", "example.com/consumer")
	run(consumer, "go", "get", sdk+"@"+tag)
	run(consumer, "go", "build", sdk)
	run(consumer, "go", "install", sdk+"/cmd/tiacore-go@"+tag)
}
