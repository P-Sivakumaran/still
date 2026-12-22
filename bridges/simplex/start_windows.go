package main

import (
	"os/exec"
	"syscall"
)

const suffix = ".exe"

// detached means a program without a terminal, and without the extra process that would hold one.
const detached = 0x8

func hide(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{CreationFlags: detached}
	// What Windows' own libraries ask for. All of it is the bridge's own folder.
	cmd.Env = append(cmd.Env, "APPDATA="+cmd.Dir, "LOCALAPPDATA="+cmd.Dir, "USERPROFILE="+cmd.Dir, "TEMP="+cmd.Dir, "TMP="+cmd.Dir)
}
