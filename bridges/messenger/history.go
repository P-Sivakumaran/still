package main

import (
	"context"
	"fmt"
	"time"

	"go.mau.fi/whatsmeow/types/events"
	"still/pipe"
)

// A Messenger PIN is six digits the person types. still never stores it.
//
// Meta's Labyrinth paper stores the recovery code in Backup Key Vault and
// limits that vault to 10 incorrect guesses. The live answer reports how many
// are left. At none left, that PIN cannot open the backup until it is reset
// on a phone that already has the chats. A wrong guess does not delete the
// messages.
//
// A correct PIN enrolls this Mac as another member of the backup
// (EBAddDevice), separate from the device added while linking, and the same
// step reads the messages. The recovery code is dropped as soon as enrollment
// finishes. Tests use a stand-in and do not contact Messenger.

// offerPIN reports whether one try may be sent. left is the tries Messenger
// already reported, or nil when none have been spent from here.
func offerPIN(pin string, left *int) (send bool, note string) {
	if !sixDigits(pin) {
		return false, "The PIN is six digits. Leave it blank to keep encrypted chats empty."
	}
	if left != nil && *left <= 0 {
		return false, "Messenger will not take another PIN. Reset it on a phone that already has these chats."
	}
	return true, ""
}

func sixDigits(pin string) bool {
	if len(pin) != 6 {
		return false
	}
	for _, r := range pin {
		if r < '0' || r > '9' {
			return false
		}
	}
	return true
}

// cookiesOnly is what is saved. The PIN is an argument so a later edit that
// writes it into the login fails the test.
func cookiesOnly(cookies, pin string) string {
	_ = pin
	return cookies
}

// pinFailure is what the person reads. It never includes the PIN.
func pinFailure(left *int) string {
	if left != nil && *left <= 0 {
		return "Messenger will not take another PIN. Reset it on a phone that already has these chats."
	}
	if left != nil {
		return fmt.Sprintf("That PIN was not accepted. %d tries remain. It was not saved.", *left)
	}
	return "Couldn't open encrypted history. The PIN was not saved."
}

// backup is Meta's encrypted backup.
type backup interface {
	// enroll uses the PIN once and must not keep it.
	enroll(ctx context.Context, pin []byte) (left *int, err error)
	// read returns one chat's messages, in the shape a live message uses.
	read(ctx context.Context, thread chat) ([]*events.FBMessage, error)
}

const (
	archiveEvery = 15 * time.Second
	// How long to wait after a chat could not be read.
	archiveRest = 10 * time.Minute
)

// historian opens the backup when a PIN comes. Then it reads each chat once,
// including chats Facebook lists later, and goes on after a restart.
func (b *bridge) historian(box backup) {
	next := time.Now()
	for {
		select {
		case pin := <-pipe.Pins:
			b.openHistory(pin, box)
		case <-time.After(archiveEvery):
			b.mu.Lock()
			online := b.online
			b.mu.Unlock()
			if online && b.historyOn.Load() && time.Now().After(next) && b.readArchive(box) != nil {
				next = time.Now().Add(archiveRest)
			}
		}
	}
}

func backupNote(text string) { emit(object{"type": "history", "backup": true, "text": text}) }

// openHistory spends at most one try. A correct one enrolls this Mac and starts
// reading. The digits are wiped before this returns.
func (b *bridge) openHistory(pin string, box backup) {
	if b.historyOn.Load() {
		backupNote("Encrypted history is already open.")
		return
	}
	send, note := offerPIN(pin, b.pinLeft)
	if !send {
		backupNote(note)
		return
	}
	digits := []byte(pin)
	left, err := box.enroll(b.ctx, digits)
	clear(digits)
	if left != nil {
		n := *left
		b.pinLeft = &n
	}
	if err != nil {
		backupNote(pinFailure(b.pinLeft))
		return
	}
	b.historyOn.Store(true)
	b.pinLeft = nil
	if b.readArchive(box) != nil {
		backupNote("Encrypted history is open. The rest loads by itself.")
		return
	}
	backupNote("Encrypted history is open.")
}

// readArchive reads the chats that are left. Each is marked only after still has saved it.
func (b *bridge) readArchive(box backup) error {
	threads, err := b.saved.secretThreads(b.ctx)
	if err != nil {
		return err
	}
	for _, thread := range threads {
		messages, err := box.read(b.ctx, thread)
		if err != nil {
			return err
		}
		var found []object
		for _, evt := range messages {
			part, err := b.secretMessage(b.ctx, evt)
			if err != nil {
				fail(errFile)
			}
			for _, event := range part {
				if expires, ok := event["still.expires_ts"].(int64); !ok || expires > time.Now().UnixMilli() {
					found = append(found, event)
				}
			}
		}
		if len(found) > 0 {
			pipe.Deliver(object{"events": found, "me": userID(b.own()), "old": true})
		}
		if b.saved.do(b.ctx, "INSERT OR IGNORE INTO history_read VALUES (?)", thread.room) != nil {
			fail(errFile)
		}
	}
	return nil
}
