//go:build !unix

package native

import "os/exec"

func cancelDescendants(_ *exec.Cmd) {}
