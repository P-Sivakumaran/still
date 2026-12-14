// still-simplex starts the simplex-chat built beside it and talks to its localhost socket.
// shortcut: no invitation and no messages yet, add them when linking is the open box.
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

func main() {
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "still starts this program: still --simplex link")
		os.Exit(2)
	}
	mode, dir := os.Args[1], os.Args[2]
	if mode != "link" && mode != "sync" && mode != "unlink" {
		emit(map[string]any{"type": "error", "text": "unknown mode"})
		os.Exit(1)
	}
	exe, err := os.Executable()
	if err != nil {
		emit(map[string]any{"type": "error", "text": "cannot find this program"})
		os.Exit(1)
	}
	bin := filepath.Join(filepath.Dir(exe), "simplex-chat")
	if _, err = os.Stat(bin); err != nil {
		emit(map[string]any{"type": "error", "text": "simplex-chat is missing; run scripts/build-bridge.sh"})
		os.Exit(1)
	}
	typ, err := Talk(bin, dir)
	if err != nil || typ == "" {
		text := "simplex-chat did not answer"
		if err != nil {
			text = oneLine(err.Error())
		}
		emit(map[string]any{"type": "error", "text": text})
		os.Exit(1)
	}
	if mode == "link" {
		emit(map[string]any{"type": "error", "text": "an invitation is not ready"})
		os.Exit(1)
	}
	emit(map[string]any{"type": "error", "text": "SimpleX is not linked", "unlinked": true})
	os.Exit(1)
}

func emit(v map[string]any) {
	line, err := json.Marshal(v)
	if err != nil {
		os.Exit(1)
	}
	_, _ = os.Stdout.Write(append(line, '\n'))
}

func oneLine(s string) string {
	s = strings.ReplaceAll(s, "\n", " ")
	if len(s) > 200 {
		return s[:200]
	}
	return s
}
