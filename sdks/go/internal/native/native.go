package native

import (
	"context"
	"os"
	"os/exec"
)

func Resolve(binary string) (string, error) {
	if binary == "" {
		binary = os.Getenv("TIACORE_BIN")
	}
	if binary == "" {
		binary = "tiacore"
	}
	return exec.LookPath(binary)
}

func Command(ctx context.Context, binary string, args ...string) *exec.Cmd {
	cmd := exec.CommandContext(ctx, binary, args...)
	cancelDescendants(cmd)
	return cmd
}
