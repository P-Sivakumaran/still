//go:build !windows

package main

import "os/exec"

const suffix = ""

func hide(*exec.Cmd) {}
