package main

import (
	"bytes"
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"

	"go.mau.fi/whatsmeow/proto/waCommon"
	"go.mau.fi/whatsmeow/proto/waE2E"
	"go.mau.fi/whatsmeow/store/sqlstore"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"
	"still/pipe"
)

type plain struct{}

func (plain) canonical(jid types.JID) types.JID { return jid.ToNonAD() }
func (plain) name(types.JID) string             { return "" }

func message(id string, msg *waE2E.Message) *events.Message {
	ann := types.NewJID("111", types.DefaultUserServer)
	return &events.Message{Message: msg, Info: types.MessageInfo{
		ID: id, PushName: "Ann", Timestamp: time.Unix(1000, 0), MessageSource: types.MessageSource{Chat: ann, Sender: ann},
	}}
}

func dump(t *testing.T, value any) string {
	t.Helper()
	raw, err := json.Marshal(value)
	if err != nil {
		t.Fatal(err)
	}
	return string(raw)
}

func TestNoMediaKeyOrUrlLeavesTheBridge(t *testing.T) {
	image := func(once bool) *waE2E.Message {
		return &waE2E.Message{ImageMessage: &waE2E.ImageMessage{
			Caption: proto.String("secret caption"), URL: proto.String("https://mmg.example/x"), DirectPath: proto.String("/v/x"),
			MediaKey: []byte("MEDIAKEY"), JPEGThumbnail: []byte("THUMB"), ViewOnce: proto.Bool(once),
		}}
	}
	normal := dump(t, convert(message("A", image(false)), plain{}))
	if !strings.Contains(normal, "secret caption") || !strings.Contains(normal, `"still.thumbnail":"VEhVTUI="`) {
		t.Fatal(normal)
	}
	wrapped := message("C", image(false))
	wrapped.IsViewOnce = true
	for _, text := range []string{dump(t, convert(message("B", image(true)), plain{})), dump(t, convert(wrapped, plain{}))} {
		if strings.Contains(text, "secret caption") || strings.Contains(text, "still.thumbnail") || !strings.Contains(text, "com.beeper.view_limited") {
			t.Fatal("view-once content left the bridge: " + text)
		}
		normal += text
	}
	for _, leak := range []string{"mmg.example", "/v/x", "TUVESUFLRVk", "MEDIAKEY"} {
		if strings.Contains(normal, leak) {
			t.Fatal("leaked " + leak)
		}
	}
}

func TestRevokeReactionExpiryAndStatus(t *testing.T) {
	key := &waCommon.MessageKey{ID: proto.String("A")}
	revoke := convert(message("R", &waE2E.Message{ProtocolMessage: &waE2E.ProtocolMessage{Type: waE2E.ProtocolMessage_REVOKE.Enum(), Key: key}}), plain{})
	if revoke["redacts"] != "$wa/111@s.whatsapp.net/A" || revoke["still.admin"] != false {
		t.Fatal(revoke)
	}
	react := func(id, text string) object {
		return convert(message(id, &waE2E.Message{ReactionMessage: &waE2E.ReactionMessage{Key: key, Text: proto.String(text)}}), plain{})
	}
	if react("X", "a")["event_id"] != react("Y", "b")["event_id"] {
		t.Fatal("a second reaction must replace the first")
	}
	timed := convert(message("T", &waE2E.Message{ExtendedTextMessage: &waE2E.ExtendedTextMessage{
		Text: proto.String("hi"), ContextInfo: &waE2E.ContextInfo{Expiration: proto.Uint32(60)},
	}}), plain{})
	if timed["still.expires_ts"] != int64(1060000) {
		t.Fatal(timed)
	}
	status := message("S", &waE2E.Message{Conversation: proto.String("status")})
	status.Info.Chat = types.StatusBroadcastJID
	if convert(status, plain{}) != nil {
		t.Fatal("a status post is not a chat")
	}
}

func TestSessionFileIsEncryptedAndPrivate(t *testing.T) {
	path := filepath.Join(t.TempDir(), "session.db")
	open := func(key string) error {
		db, err := pipe.OpenDB(path, key)
		if err != nil {
			return err
		}
		defer db.Close()
		return sqlstore.NewWithDB(db, "sqlite3", nil).Upgrade(context.Background())
	}
	if err := open(strings.Repeat("ab", 32)); err != nil {
		t.Fatal(err)
	}
	raw, _ := os.ReadFile(path)
	if len(raw) == 0 || bytes.Contains(raw, []byte("SQLite format")) || bytes.Contains(raw, []byte("whatsmeow")) {
		t.Fatal("the session file is readable without the key")
	}
	// Windows keeps no such mode. There the folder is the person's own.
	if info, _ := os.Stat(path); runtime.GOOS != "windows" && info.Mode().Perm() != 0o600 {
		t.Fatal(info.Mode())
	}
	if open(strings.Repeat("cd", 32)) == nil {
		t.Fatal("a wrong key opened the session")
	}
	if err := open(strings.Repeat("ab", 32)); err != nil {
		t.Fatal(err)
	}
}

func TestReceiptsComeOnlyFromOtherPeople(t *testing.T) {
	ann := types.NewJID("111", types.DefaultUserServer)
	evt := &events.Receipt{MessageIDs: []string{"A", "B"}, Timestamp: time.Unix(5, 0), Type: types.ReceiptTypeRead,
		MessageSource: types.MessageSource{Chat: ann, Sender: types.NewADJID("111", 0, 3)}}
	r, ok := receipt(evt, plain{})
	if !ok || !r.Seen || !r.Direct || r.At != 5000 || r.Room != "!wa/111@s.whatsapp.net" || r.Person != "@wa/111@s.whatsapp.net" || len(r.IDs) != 2 || r.IDs[0] != "$wa/111@s.whatsapp.net/A" {
		t.Fatal(r, ok)
	}
	evt.Type = types.ReceiptTypeDelivered
	if r, ok = receipt(evt, plain{}); !ok || r.Seen {
		t.Fatal("delivered is not seen")
	}
	for _, kind := range []types.ReceiptType{types.ReceiptTypeRetry, types.ReceiptTypeSender, types.ReceiptTypeReadSelf, types.ReceiptTypeServerError} {
		evt.Type = kind
		if _, ok = receipt(evt, plain{}); ok {
			t.Fatalf("%q is not a receipt from someone else", kind)
		}
	}
	evt.Type, evt.IsFromMe = types.ReceiptTypeRead, true
	if _, ok = receipt(evt, plain{}); ok {
		t.Fatal("your own phone read something")
	}
}

func TestAPersonCardShowsANumberOnlyWhenWhatsAppGaveOne(t *testing.T) {
	phone := types.NewJID("61400000001", types.DefaultUserServer)
	card := personCard(phone, "Ann", types.ContactInfo{FullName: "Ann Lee"})
	if card["phone"] != "+61400000001" || card["saved"] != true || card["id"] != "!wa/61400000001@s.whatsapp.net" {
		t.Fatal(card)
	}
	hidden := types.NewJID("123456789", types.HiddenUserServer)
	if card := personCard(hidden, "Bo", types.ContactInfo{PushName: "Bo"}); card["phone"] != nil || card["saved"] != false {
		t.Fatal("a hidden id became a number, or a stranger became a contact", card)
	}
	if personCard(types.NewJID("1203630", types.GroupServer), "Club", types.ContactInfo{}) != nil {
		t.Fatal("a group became a person")
	}
}

func TestOnlyAPlainRequestForHistoryIsSent(t *testing.T) {
	info, ok := parseResending(`{"chat":"!wa/61400000001@s.whatsapp.net","id":"3EB0ABC","ts":1733700000000,"from_me":true}`)
	if !ok || info.Chat.User != "61400000001" || info.ID != "3EB0ABC" || !info.IsFromMe || info.Timestamp.Unix() != 1733700000 || info.IsGroup {
		t.Fatal(info)
	}
	for _, bad := range []string{
		`{"chat":"!ig/1","id":"A","ts":1}`,
		`{"chat":"!wa/status@broadcast","id":"A","ts":1}`,
		`{"chat":"!wa/1@s.whatsapp.net","id":"A/B","ts":1}`,
		`{"chat":"!wa/1@s.whatsapp.net","id":"A","ts":0}`,
		`not json`,
	} {
		if _, ok := parseResending(bad); ok {
			t.Fatal("accepted", bad)
		}
	}
}
