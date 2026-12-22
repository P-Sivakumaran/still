package main

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"still/pipe"
)

func TestLiveInvitationAndText(t *testing.T) {
	if os.Getenv("STILL_SIMPLEX_NET") != "1" {
		t.Skip()
	}
	bin, err := filepath.Abs(filepath.Join("..", "..", "client", "target", "simplex", "bin", "simplex-chat"+suffix))
	if err != nil {
		t.Fatal(err)
	}
	if _, err = os.Stat(bin); err != nil {
		t.Fatal("run scripts/build-simplex.sh")
	}
	a := startLive(t, bin)
	b := startLive(t, bin)
	defer a.Close()
	defer b.Close()
	ua := mustUser(t, a)
	ub := mustUser(t, b)
	mustReceipts(t, a, ua)
	mustReceipts(t, b, ub)
	link := mustInvite(t, a, ua)
	got := make(chan []byte, 1)
	go func() {
		raw, err := b.ask(fmt.Sprintf("/_connect %d %s", ub, link))
		if err != nil {
			t.Errorf("connect: %v", err)
			got <- nil
			return
		}
		got <- raw
	}()
	ab := waitContact(t, a)
	ba := waitContact(t, b)
	select {
	case raw := <-got:
		if raw == nil {
			t.Fatal("connect failed")
		}
	case <-time.After(90 * time.Second):
		t.Fatal("connect did not answer")
	}
	if err = say(a, ab, "ping"); err != nil {
		t.Fatal(err)
	}
	if body := waitText(t, b); body != "ping" {
		t.Fatalf("b heard %q", body)
	}
	if err = say(b, ba, "pong"); err != nil {
		t.Fatal(err)
	}
	if body := waitText(t, a); body != "pong" {
		t.Fatalf("a heard %q", body)
	}
}

func startLive(t *testing.T, bin string) *live {
	t.Helper()
	chat, err := openChat(bin, t.TempDir(), testKey)
	if err != nil {
		t.Fatal(err)
	}
	return chat
}

func mustUser(t *testing.T, chat *live) int64 {
	t.Helper()
	raw, err := chat.ask("/user")
	if err != nil || respType(raw) != "activeUser" {
		t.Fatal(respType(raw), err)
	}
	id, ok := userID(raw)
	if !ok {
		t.Fatal("no user")
	}
	return id
}

func mustReceipts(t *testing.T, chat *live, id int64) {
	t.Helper()
	contacts, groups := receiptsOff(id)
	for _, cmd := range []string{contacts, groups} {
		raw, err := chat.ask(cmd)
		if err != nil || respType(raw) != "cmdOk" {
			t.Fatal(respType(raw), err)
		}
	}
}

func mustInvite(t *testing.T, chat *live, id int64) string {
	t.Helper()
	raw, err := chat.ask(fmt.Sprintf("/_connect %d", id))
	if err != nil || respType(raw) != "invitation" {
		t.Fatal(respType(raw), err)
	}
	link := fullLink(raw)
	if len(link) < 20 || strings.ContainsAny(link, "\r\n ") || !strings.Contains(strings.ToLower(link), "simplex") {
		t.Fatalf("invitation missing, len %d", len(link))
	}
	return link
}

func say(chat *live, contact int64, text string) error {
	cmd, err := sendCmd(contact, text)
	if err != nil {
		return err
	}
	raw, err := chat.ask(cmd)
	if err != nil {
		return err
	}
	if respType(raw) != "newChatItems" {
		return fmt.Errorf("send: %s", respType(raw))
	}
	return nil
}

func waitContact(t *testing.T, chat *live) int64 {
	t.Helper()
	dead := time.After(90 * time.Second)
	for {
		select {
		case raw, ok := <-chat.events:
			if !ok {
				t.Fatal("socket closed")
			}
			batch, kind := batchOf(raw)
			if kind != "contact" {
				continue
			}
			for room := range batch["rooms"].(pipe.Object) {
				if id, ok := contactOf(room); ok {
					return id
				}
			}
		case <-dead:
			t.Fatal("nobody connected")
		}
	}
}

func waitText(t *testing.T, chat *live) string {
	t.Helper()
	dead := time.After(60 * time.Second)
	for {
		select {
		case raw, ok := <-chat.events:
			if !ok {
				t.Fatal("socket closed")
			}
			batch, kind := batchOf(raw)
			if kind != "text" {
				continue
			}
			events := batch["events"].([]pipe.Object)
			body, _ := events[0]["content"].(pipe.Object)["body"].(string)
			if body != "" {
				return body
			}
		case <-dead:
			t.Fatal("no text")
		}
	}
}
