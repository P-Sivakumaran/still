package main

import (
	"context"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waCommon"
	"go.mau.fi/whatsmeow/proto/waE2E"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"
	"still/pipe"
)

func TestPhotoKeysFollowTheirMessage(t *testing.T) {
	ctx := context.Background()
	db, err := pipe.OpenDB(filepath.Join(t.TempDir(), "session.db"), strings.Repeat("ab", 32))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	keys, err := openKeyring(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	photo := func(id string, once bool, seconds uint32) *events.Message {
		evt := message(id, &waE2E.Message{ImageMessage: &waE2E.ImageMessage{
			DirectPath: proto.String("/v/" + id), MediaKey: []byte("k"), FileEncSHA256: []byte("h"), ViewOnce: proto.Bool(once),
			ContextInfo: &waE2E.ContextInfo{Expiration: proto.Uint32(seconds)},
		}})
		evt.Info.Timestamp = time.Now().Add(-time.Minute)
		return evt
	}
	note := func(evt *events.Message) {
		t.Helper()
		if err := keys.note(ctx, evt, convert(evt, plain{})); err != nil {
			t.Fatal(err)
		}
	}
	has := func(id string) bool {
		t.Helper()
		_, err := keys.find(ctx, "$wa/111@s.whatsapp.net/"+id)
		if err != nil && !errors.Is(err, errNoKey) {
			t.Fatal(err)
		}
		return err == nil
	}
	wrapped := photo("WRAPPED", false, 0)
	wrapped.IsViewOnce = true
	for _, evt := range []*events.Message{photo("A", false, 0), photo("LATER", false, 3600), photo("PAST", false, 1), photo("ONCE", true, 0), wrapped} {
		note(evt)
	}
	if !has("A") || !has("LATER") || has("PAST") || has("ONCE") || has("WRAPPED") {
		t.Fatal("wrong keys kept")
	}
	if err = keys.forgetExpired(ctx); err != nil {
		t.Fatal(err)
	}
	var rows int
	if err = db.QueryRow("SELECT COUNT(*) FROM still_media").Scan(&rows); err != nil || rows != 2 {
		t.Fatal(rows, err)
	}
	revoke := message("R", &waE2E.Message{ProtocolMessage: &waE2E.ProtocolMessage{
		Type: waE2E.ProtocolMessage_REVOKE.Enum(), Key: &waCommon.MessageKey{ID: proto.String("A")},
	}})
	stranger := *revoke
	stranger.Info.Sender = types.NewJID("222", types.DefaultUserServer)
	if note(&stranger); !has("A") {
		t.Fatal("a stranger removed a key")
	}
	if note(revoke); has("A") {
		t.Fatal("a deleted photo kept its key")
	}
}

func TestPhotoDownloadIsCapped(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		_, _ = w.Write(make([]byte, maxMedia+2048))
	}))
	defer server.Close()
	client := http.Client{Transport: pipe.Capped{RoundTripper: http.DefaultTransport}}
	for _, limited := range []bool{true, false} {
		ctx := context.Background()
		if limited {
			ctx = context.WithValue(ctx, pipe.Limited{}, true)
		}
		req, _ := http.NewRequestWithContext(ctx, http.MethodGet, server.URL, nil)
		resp, err := client.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		_, err = io.ReadAll(resp.Body)
		resp.Body.Close()
		if errors.Is(err, pipe.ErrTooBig) != limited {
			t.Fatal(limited, err)
		}
	}
}

func TestOldPhotoKeysMoveToTheNewTable(t *testing.T) {
	ctx := context.Background()
	db, err := pipe.OpenDB(filepath.Join(t.TempDir(), "session.db"), strings.Repeat("ab", 32))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	media, _ := proto.Marshal(&waE2E.ImageMessage{DirectPath: proto.String("/v/x")})
	if _, err = db.Exec("CREATE TABLE still_photos (event_id TEXT, sender TEXT, expires INTEGER, media BLOB)"); err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec("INSERT INTO still_photos VALUES ('$a', '@a', 0, ?)", media); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		keys, err := openKeyring(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		if found, err := keys.find(ctx, "$a"); err != nil || found.GetDirectPath() != "/v/x" {
			t.Fatal(found, err)
		}
	}
}

func TestMediaThePhoneUploadsAgainIsKeptAtItsNewPlace(t *testing.T) {
	ctx := context.Background()
	db, err := pipe.OpenDB(filepath.Join(t.TempDir(), "session.db"), strings.Repeat("ab", 32))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	keys, err := openKeyring(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	evt := message("OLD", &waE2E.Message{ImageMessage: &waE2E.ImageMessage{
		DirectPath: proto.String("/v/old"), MediaKey: []byte("k"), FileEncSHA256: []byte("h")}})
	if err := keys.note(ctx, evt, convert(evt, plain{})); err != nil {
		t.Fatal(err)
	}
	id := "$wa/111@s.whatsapp.net/OLD"
	msg, sender, err := keys.message(ctx, id)
	if err != nil || sender == "" {
		t.Fatal(err, sender)
	}
	setPath(msg, "/v/new")
	if err := keys.moved(ctx, id, msg); err != nil {
		t.Fatal(err)
	}
	if found, err := keys.find(ctx, id); err != nil || found.GetDirectPath() != "/v/new" || string(found.GetMediaKey()) != "k" {
		t.Fatal("the new place was not kept, or the key was lost", err)
	}
	if !gone(whatsmeow.ErrMediaDownloadFailedWith410) || gone(whatsmeow.ErrMediaDownloadFailedWith403) || gone(nil) {
		t.Fatal("only a server that let the file go asks the phone")
	}

	b := &bridge{}
	answer := make(chan *events.MediaRetry, 1)
	b.retries = map[types.MessageID]chan *events.MediaRetry{"OLD": answer}
	b.answerRetry(&events.MediaRetry{MessageID: "OTHER"})
	b.answerRetry(&events.MediaRetry{MessageID: "OLD"})
	b.answerRetry(&events.MediaRetry{MessageID: "OLD"})
	if got := <-answer; got.MessageID != "OLD" || len(answer) != 0 {
		t.Fatal("an answer went to the wrong request, or a repeat blocked")
	}
	b.quietUntil = time.Now().Add(time.Minute)
	if _, err := b.uploadAgain(ctx, id, sender, []byte("k")); !errors.Is(err, errPhoneQuiet) {
		t.Fatal("asked a phone that just failed to answer", err)
	}
}
