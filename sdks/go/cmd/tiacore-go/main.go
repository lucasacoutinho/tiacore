package main

import (
	"errors"
	"fmt"
	"os"
	"os/exec"

	"github.com/lucasacoutinho/tiacore/v3/sdks/go/internal/native"
)

func main() {
	binary, err := native.Resolve("")
	if err == nil {
		command := exec.Command(binary, append([]string{"go"}, os.Args[1:]...)...)
		command.Stdin, command.Stdout, command.Stderr = os.Stdin, os.Stdout, os.Stderr
		err = command.Run()
	}
	if err == nil {
		return
	}
	var exit *exec.ExitError
	if errors.As(err, &exit) && exit.ExitCode() >= 0 {
		os.Exit(exit.ExitCode())
	}
	fmt.Fprintln(os.Stderr, "tiacore-go:", err)
	os.Exit(1)
}
