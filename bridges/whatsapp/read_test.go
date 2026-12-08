package main

import (
	"encoding/json"
	"testing"
	"time"

	"go.mau.fi/whatsmeow/proto/waSyncAction"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"
)

func TestReadOnThePhone(t *testing.T) {
	ann := types.NewJID("111", types.DefaultUserServer)
	evt := &events.Receipt{MessageIDs: []string{"A"}, MessageSource: types.MessageSource{Chat: ann, IsFromMe: true}}
	for kind, read := range map[types.ReceiptType]bool{types.ReceiptTypeRead: true, types.ReceiptTypeReadSelf: true, types.ReceiptTypePlayed: true,
		types.ReceiptTypeDelivered: false, types.ReceiptTypeSender: false, types.ReceiptTypeInactive: false} {
		evt.Type = kind
		r, ok := readElsewhere(evt, plain{})
		if ok != read || (ok && (!r.Mine || r.Person != "" || r.Room != "!wa/111@s.whatsapp.net" || r.IDs[0] != "$wa/111@s.whatsapp.net/A")) {
			t.Fatalf("%q: %v %v", kind, r, ok)
		}
	}
	evt.Type, evt.IsFromMe = types.ReceiptTypeRead, false
	if _, ok := readElsewhere(evt, plain{}); ok {
		t.Fatal("someone else read it, not you")
	}
	mark := &events.MarkChatAsRead{JID: ann, Timestamp: time.Unix(9, 0), Action: &waSyncAction.MarkChatAsReadAction{Read: proto.Bool(true)}}
	if r, ok := markedElsewhere(mark, plain{}); !ok || !r.Mine || r.Upto != 9000 {
		t.Fatal(r, ok)
	}
	mark.Action.MessageRange = &waSyncAction.SyncActionMessageRange{LastMessageTimestamp: proto.Int64(5)}
	if r, _ := markedElsewhere(mark, plain{}); r.Upto != 5999 {
		t.Fatal(r)
	}
	mark.Action.Read = proto.Bool(false)
	if _, ok := markedElsewhere(mark, plain{}); ok {
		t.Fatal("marked unread")
	}
}

func TestReadingNamesOnlyOtherPeople(t *testing.T) {
	parse := func(line string) (types.JID, map[types.JID][]types.MessageID, bool) {
		var r reading
		_ = json.Unmarshal([]byte(line), &r)
		return parseReading(r)
	}
	chat, by, ok := parse(`{"chat":"!wa/5-6@g.us","messages":[{"id":"$wa/5-6@g.us/A","sender":"@wa/111@s.whatsapp.net"},
		{"id":"$wa/5-6@g.us/B","sender":"@wa/222@s.whatsapp.net"},{"id":"$wa/5-6@g.us/C","sender":"@wa/111@s.whatsapp.net"},
		{"id":"$wa/5-6@g.us/D","sender":"@wa/9@s.whatsapp.net","mine":true},null]}`)
	if ann := by[types.NewJID("111", types.DefaultUserServer)]; !ok || chat.Server != types.GroupServer || len(by) != 2 || len(ann) != 2 || ann[1] != "C" {
		t.Fatal(chat, by, ok)
	}
	for _, bad := range []string{"", "{}", `{"chat":"!wa/111@s.whatsapp.net"}`, `{"chat":"!ig/1","messages":[{"id":"$a/b","sender":"@wa/1@s.whatsapp.net"}]}`,
		`{"chat":"!wa/status@broadcast","messages":[{"id":"$a/b","sender":"@wa/1@s.whatsapp.net"}]}`} {
		if _, _, ok := parse(bad); ok {
			t.Fatal(bad)
		}
	}
}
