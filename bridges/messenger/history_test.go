package main

import (
	"context"
	"errors"
	"strings"
	"testing"

	"go.mau.fi/mautrix-meta/pkg/messagix/securehistory"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/whatsmeow/types/events"
)

func TestHistoryPIN(t *testing.T) {
	send, note := offerPIN("12345", nil)
	if send || note != "The PIN is six digits. Leave it blank to keep encrypted chats empty." {
		t.Fatalf("a short pin must not be sent: %v %q", send, note)
	}
	if send, note = offerPIN("12345a", nil); send {
		t.Fatal("a pin with a letter must not be sent")
	}
	send, note = offerPIN("123456", nil)
	if !send || note != "" {
		t.Fatalf("one six-digit try is allowed before Messenger has answered: %v %q", send, note)
	}
	one := 1
	send, note = offerPIN("123456", &one)
	if !send || note != "" {
		t.Fatalf("one try remains, so one more may be sent: %v %q", send, note)
	}
	zero := 0
	send, note = offerPIN("123456", &zero)
	if send || note != "Messenger will not take another PIN. Reset it on a phone that already has these chats." {
		t.Fatalf("no tries left must not be sent: %v %q", send, note)
	}
	cookies := `{"c_user":"42","xs":"7"}`
	if got := cookiesOnly(cookies, "123456"); got != cookies || len(got) == 0 {
		t.Fatalf("the login changed: %s", got)
	}
	if cookiesOnly(cookies, "123456") != cookiesOnly(cookies, "") {
		t.Fatal("the pin changed what would be saved")
	}
	if pinFailure(nil) == "" || strings.Contains(pinFailure(&zero), "123456") {
		t.Fatal("a failure note must not carry a pin")
	}
}

type fakeBackup struct {
	calls  int
	got    string
	left   *int
	err    error
	broken bool
	reads  int
}

func (f *fakeBackup) enroll(_ context.Context, pin []byte) (*int, error) {
	f.calls++
	f.got = string(pin)
	return f.left, f.err
}

func (f *fakeBackup) read(context.Context, chat) ([]*events.FBMessage, error) {
	if f.broken {
		return nil, errors.New("offline")
	}
	f.reads++
	return []*events.FBMessage{secret("mid.2", "from the backup")}, nil
}

func TestHistoryOpen(t *testing.T) {
	b := testBridge(t)
	fake := &fakeBackup{broken: true}
	heard(t, func() { b.openHistory("12345", fake) })
	if fake.calls != 0 {
		t.Fatal("a short pin was sent")
	}
	// Facebook may list the chats only after the PIN, and the network may fail meanwhile.
	heard(t, func() { b.openHistory("123456", fake) })
	b.feed(t, thread(ann, table.ENCRYPTED_OVER_WA_ONE_TO_ONE, "inbox", 0))
	if err := b.readArchive(fake); err == nil || fake.calls != 1 || fake.got != "123456" {
		t.Fatalf("the pin was not sent once: %d %q", fake.calls, fake.got)
	}
	fake.broken = false
	batches := heard(t, func() { _ = b.readArchive(fake) })
	all := eventsOf(batches)
	if len(all) != 1 || all[0]["content"].(map[string]any)["body"] != "from the backup" || batches[0]["old"] != true {
		t.Fatal("a failed read has to go on later", batches)
	}
	if heard(t, func() { _ = b.readArchive(fake) }); fake.reads != 1 {
		t.Fatal("a chat was read twice")
	}
	login, err := b.saved.login(b.ctx)
	if err != nil || strings.Contains(login, "123456") {
		t.Fatal("the pin was saved in the login", login, err)
	}
	heard(t, func() { b.openHistory("123456", fake) })
	if fake.calls != 1 {
		t.Fatal("a second pin was sent after history opened")
	}

	stopped := testBridge(t)
	none := 0
	denied := &fakeBackup{left: &none, err: errors.New("denied")}
	heard(t, func() { stopped.openHistory("654321", denied) })
	heard(t, func() { stopped.openHistory("654321", denied) })
	if denied.calls != 1 {
		t.Fatal("a pin was sent after none remained", denied.calls)
	}
	if err = stopped.saved.setHistoryDevice(b.ctx, &securehistory.Device{ID: "device-1"}); err != nil {
		t.Fatal(err)
	}
	line := ""
	if _, err = stopped.saved.one(b.ctx, []any{&line}, "SELECT device FROM history"); err != nil || strings.Contains(line, "654321") || !strings.Contains(line, "device-1") {
		t.Fatal("the saved device is not the enrollment", line, err)
	}
}
