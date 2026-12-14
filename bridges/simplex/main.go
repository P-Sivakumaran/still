// still-simplex starts the simplex-chat built beside it.
// Link shows a one-time invitation. Text in both directions is saved.
// shortcut: the invitation is shown only in link mode. A later sync stays connected and does not show it again.
package main

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"still/pipe"
)

func main() {
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "still starts this program: still --simplex link")
		os.Exit(2)
	}
	if err := run(os.Args[1], os.Args[2]); err != nil {
		pipe.Emit(pipe.Object{"type": "error", "text": oneLine(err.Error()), "unlinked": errors.Is(err, errUnlinked)})
		os.Exit(1)
	}
}

var errUnlinked = errors.New("SimpleX is not linked")

func run(mode, dir string) error {
	if mode != "link" && mode != "sync" && mode != "unlink" {
		return errors.New("unknown mode")
	}
	session := filepath.Join(dir, "session.db")
	db, err := pipe.Open(session)
	if err != nil {
		return err
	}
	defer db.Close()
	if err = db.Ping(); err != nil {
		if mode == "link" {
			_ = os.Remove(session)
		}
		return errors.New("open session")
	}
	if mode == "unlink" {
		forget(dir)
		pipe.Emit(pipe.Object{"type": "unlinked"})
		return nil
	}
	exe, err := os.Executable()
	if err != nil {
		return errors.New("cannot find this program")
	}
	bin := filepath.Join(filepath.Dir(exe), "simplex-chat")
	if _, err = os.Stat(bin); err != nil {
		return errors.New("simplex-chat is missing; run scripts/build-bridge.sh")
	}
	ready, err := serve(mode, dir, bin)
	if err != nil && mode == "link" && !ready {
		_ = os.Remove(session)
		_ = os.Remove(filepath.Join(dir, "invite"))
	}
	return err
}

func serve(mode, dir, bin string) (bool, error) {
	chat, err := openChat(bin, dir)
	if err != nil {
		return false, err
	}
	defer chat.Close()
	user, err := chat.ask("/user")
	if err != nil {
		return false, err
	}
	if respType(user) != "activeUser" {
		return false, errUnlinked
	}
	id, ok := userID(user)
	if !ok {
		return false, errUnlinked
	}
	contacts, groups := receiptsOff(id)
	for _, cmd := range []string{contacts, groups} {
		resp, err := chat.ask(cmd)
		if err != nil || respType(resp) != "cmdOk" {
			return false, errors.New("could not turn receipts off")
		}
	}
	if mode == "link" {
		if err = showInvite(chat, dir, id); err != nil {
			return false, err
		}
	} else {
		pipe.Emit(pipe.Object{"type": "caught_up"})
	}
	pipe.Emit(pipe.Object{"type": "status", "online": true})
	go pipe.Serve(func(line string) { outgoing(chat, line) })
	go func() {
		for fetch := range pipe.Fetches {
			pipe.Emit(pipe.Object{"type": fetch[0], "id": fetch[1], "error": "still cannot open this yet"})
		}
	}()
	linked := mode != "link"
	for raw := range chat.events {
		accept(dir, raw, &linked)
	}
	return true, errors.New("simplex-chat stopped")
}

func showInvite(chat *live, dir string, userID int64) error {
	path := filepath.Join(dir, "invite")
	if saved, err := os.ReadFile(path); err == nil {
		link := strings.TrimSpace(string(saved))
		if link != "" && !strings.ContainsAny(link, "\r\n") {
			pipe.Emit(pipe.Object{"type": "qr", "code": link})
			return nil
		}
	}
	resp, err := chat.ask(fmt.Sprintf("/_connect %d", userID))
	if err != nil || respType(resp) != "invitation" {
		return errors.New("could not create an invitation")
	}
	link := fullLink(resp)
	if link == "" || strings.ContainsAny(link, "\r\n") {
		return errors.New("could not create an invitation")
	}
	if err = os.WriteFile(path, []byte(link), 0o600); err != nil {
		return errors.New("could not keep the invitation")
	}
	pipe.Emit(pipe.Object{"type": "qr", "code": link})
	return nil
}

func accept(dir string, raw []byte, linked *bool) {
	batch, kind := batchOf(raw)
	if batch == nil {
		return
	}
	pipe.Deliver(batch)
	if kind == "contact" && !*linked {
		*linked = true
		_ = os.Remove(filepath.Join(dir, "invite"))
		pipe.Emit(pipe.Object{"type": "linked"})
	}
}

func outgoing(chat *live, line string) {
	req, err := pipe.Parse(line)
	fail := func(why string) {
		pipe.Emit(pipe.Object{"type": "sent", "n": req.N, "error": why})
	}
	if !canSend(req, err) {
		fail("still cannot send this yet")
		return
	}
	id, _ := contactOf(req.Chat)
	cmd, err := sendCmd(id, req.Text)
	if err != nil {
		fail("still cannot send this yet")
		return
	}
	resp, err := chat.ask(cmd)
	if err != nil || respType(resp) != "newChatItems" {
		fail("SimpleX did not accept the message")
		return
	}
	if batch, _ := batchOf(resp); batch != nil {
		pipe.Deliver(batch)
	}
	pipe.Emit(pipe.Object{"type": "sent", "n": req.N})
}

func forget(dir string) {
	_ = os.Remove(filepath.Join(dir, "invite"))
	matches, _ := filepath.Glob(filepath.Join(dir, "chat_*.db*"))
	for _, name := range matches {
		_ = os.Remove(name)
	}
}

func oneLine(s string) string {
	s = strings.ReplaceAll(s, "\n", " ")
	if len(s) > 200 {
		return s[:200]
	}
	return s
}
