package main

import (
	"os"
	"os/exec"
	"path/filepath"
	"syscall"
)

const suffix = ".exe"

// detached means a program without a terminal, and without the extra process that would hold one.
const detached = 0x8

func hide(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{CreationFlags: detached}
	// It asks Windows where a person's settings go before it reads its options, and stops if there is
	// no such folder. The sandbox hides the real one, so it gets an empty one in the bridge's own folder.
	_ = os.MkdirAll(filepath.Join(cmd.Dir, "AppData", "Roaming"), 0o700)
	cmd.Env = append(cmd.Env, "USERPROFILE="+cmd.Dir, "APPDATA="+filepath.Join(cmd.Dir, "AppData", "Roaming"), "TEMP="+cmd.Dir, "TMP="+cmd.Dir)
}
