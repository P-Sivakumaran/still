// still-simplex starts the simplex-chat built beside it.
// It keeps the key of that program's databases, and the password of its socket is new each time.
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
	keep, err := openSaved(db)
	if err != nil {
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
	bin := filepath.Join(filepath.Dir(exe), "simplex-chat"+suffix)
	if _, err = os.Stat(bin); err != nil {
		return errors.New("simplex-chat is missing; run scripts/build-bridge.sh")
	}
	key, err := keep.key()
	if err != nil {
		return errors.New("open session")
	}
	fresh := key == ""
	if fresh {
		if mode != "link" {
			return errPlain
		}
		// What an unfinished link left here cannot be opened with a new key.
		forget(dir)
		if key, err = newSecret(); err != nil {
			return errors.New("could not make a key")
		}
		if err = keep.setKey(key); err != nil {
			return errors.New("could not keep the key")
		}
	}
	ready, err := serve(mode, dir, bin, key, keep)
	// Only a profile made just now may go. An older one has people in it.
	if err != nil && fresh && !ready {
		forget(dir)
		_ = os.Remove(session)
	}
	return err
}

func serve(mode, dir, bin, key string, keep saved) (bool, error) {
	chat, err := openChat(bin, dir, key)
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
		if err = showInvite(chat, keep, id); err != nil {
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
		accept(keep, raw, &linked)
	}
	return true, errors.New("simplex-chat stopped")
}

func showInvite(chat *live, keep saved, userID int64) error {
	if link, err := keep.invite(); err == nil && link != "" {
		pipe.Emit(pipe.Object{"type": "qr", "code": link})
		return nil
	}
	resp, err := chat.ask(fmt.Sprintf("/_connect %d", userID))
	if err != nil || respType(resp) != "invitation" {
		return errors.New("could not create an invitation")
	}
	link := fullLink(resp)
	if link == "" || strings.ContainsAny(link, "\r\n") {
		return errors.New("could not create an invitation")
	}
	if err = keep.setInvite(link); err != nil {
		return errors.New("could not keep the invitation")
	}
	pipe.Emit(pipe.Object{"type": "qr", "code": link})
	return nil
}

func accept(keep saved, raw []byte, linked *bool) {
	batch, kind := batchOf(raw)
	if batch == nil {
		return
	}
	pipe.Deliver(batch)
	if kind != "contact" {
		return
	}
	// It works once, whenever the other person uses it.
	_ = keep.setInvite("")
	if !*linked {
		*linked = true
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

// forget deletes simplex-chat's files. Older builds also left an invitation and a log.
func forget(dir string) {
	for _, name := range []string{"invite", "chat.log"} {
		_ = os.Remove(filepath.Join(dir, name))
	}
	// Only on Windows, and empty. See start_windows.go.
	_ = os.RemoveAll(filepath.Join(dir, "AppData"))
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
