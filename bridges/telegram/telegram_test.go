package main

import (
	"context"
	"errors"
	"path/filepath"
	"strings"
	"testing"

	"github.com/gotd/td/telegram/updates"
	"github.com/gotd/td/tg"
	"github.com/gotd/td/tgerr"
	"still/pipe"
)

const me = 42

func testBridge(t *testing.T) *bridge {
	t.Helper()
	db, err := pipe.OpenDB(filepath.Join(t.TempDir(), "s.db"), strings.Repeat("ab", 32))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { db.Close() })
	keep, err := openSaved(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	return &bridge{ctx: context.Background(), saved: keep, me: me}
}

func TestRoomsNameTheKindOfChat(t *testing.T) {
	for _, room := range []string{roomID('u', 7), roomID('c', 7), roomID('s', 7)} {
		kind, id, ok := parseRoom(room)
		if !ok || id != 7 || roomID(kind, id) != room {
			t.Error(room, kind, id, ok)
		}
	}
	for _, bad := range []string{"!tg/x7", "!tg/u", "!tg/u-1", "!tg/u0", "!ig/u7", "!tg/u7/8", "!tg/s7 x"} {
		if _, _, ok := parseRoom(bad); ok {
			t.Error("accepted", bad)
		}
	}
	if eventID("!tg/s9", 3) != "$tg/s9/3" {
		t.Error(eventID("!tg/s9", 3))
	}
}

func TestMessagesBecomeEvents(t *testing.T) {
	b := testBridge(t)
	ctx := b.ctx
	users := []tg.UserClass{
		&tg.User{ID: me, Self: true, FirstName: "Me"},
		&tg.User{ID: 7, AccessHash: 70, FirstName: "Ann", LastName: "Lee", Username: "ann", Phone: "61400000001", Contact: true},
		&tg.User{ID: 8, AccessHash: 80, FirstName: "Help", Bot: true},
	}
	chats := []tg.ChatClass{&tg.Chat{ID: 5, Title: "Family"}, &tg.Channel{ID: 6, AccessHash: 60, Title: "News", Broadcast: true}, &tg.Channel{ID: 9, AccessHash: 90, Title: "Club", Megagroup: true}}
	rooms, people, err := b.learn(ctx, users, chats)
	if err != nil {
		t.Fatal(err)
	}
	if rooms["!tg/u7"] != "Ann Lee" || rooms["!tg/c5"] != "Family" || rooms["!tg/s9"] != "Club" || rooms["!tg/s6"] != nil || rooms["!tg/u42"] != nil {
		t.Fatal(rooms)
	}
	if len(people) != 1 || people[0]["handle"] != "@ann" || people[0]["phone"] != "+61400000001" || people[0]["saved"] != true {
		t.Fatal("only people, not bots or me, get cards", people)
	}
	in := &tg.Message{ID: 11, PeerID: &tg.PeerUser{UserID: 7}, Message: "hi", Date: 100, ReplyTo: &tg.MessageReplyHeader{ReplyToMsgID: 10}}
	event, err := b.convert(ctx, in)
	if err != nil || event["sender"] != "@tg/7" || event["still.name"] != "Ann Lee" || event["event_id"] != "$tg/u7/11" || event["origin_server_ts"] != int64(100000) {
		t.Fatal(event, err)
	}
	if relates := event["content"].(object)["m.relates_to"].(object); relates["m.in_reply_to"].(object)["event_id"] != "$tg/u7/10" {
		t.Fatal(relates)
	}
	mine := &tg.Message{ID: 12, Out: true, PeerID: &tg.PeerChat{ChatID: 5}, FromID: &tg.PeerUser{UserID: me}, Message: "", Media: &tg.MessageMediaPhoto{}, Date: 101}
	event, _ = b.convert(ctx, mine)
	if event["still.name"] != "me" || event["content"].(object)["body"] != "[photo]" {
		t.Fatal(event)
	}
	edit, err := b.edit(ctx, &tg.Message{ID: 11, PeerID: &tg.PeerUser{UserID: 7}, Message: "hello", EditDate: 200})
	if err != nil || edit["content"].(object)["m.new_content"].(object)["body"] != "hello" {
		t.Fatal(edit, err)
	}
	if edit, _ = b.edit(ctx, &tg.Message{ID: 99, PeerID: &tg.PeerUser{UserID: 7}}); edit != nil {
		t.Fatal("an edit of a message still never had is dropped")
	}
	if known, _ := b.saved.known(ctx, "!tg/u7", 11); !known {
		t.Fatal("a saved message is known")
	}
	if known, _ := b.saved.known(ctx, "!tg/s6", 11); known {
		t.Fatal("a message in another chat is not")
	}
	found, err := b.saved.rooms(ctx, []int{11, 12, 404})
	if err != nil || found[11] != "!tg/u7" || found[12] != "!tg/c5" || len(found) != 2 {
		t.Fatal("a deletion finds its chat by id", found, err)
	}
	if _, ok := shown(&tg.Message{Post: true}); ok {
		t.Fatal("broadcast posts are not shown")
	}
}

func TestMediaIsNamedUntilStillCanOpenIt(t *testing.T) {
	voice := &tg.MessageMediaDocument{Document: &tg.Document{Attributes: []tg.DocumentAttributeClass{&tg.DocumentAttributeAudio{Voice: true}}}}
	cases := map[string]*tg.Message{
		"hi":                 {Message: "hi"},
		"[photo] look":       {Message: "look", Media: &tg.MessageMediaPhoto{}},
		"[voice note]":       {Media: voice},
		"[location]":         {Media: &tg.MessageMediaGeo{}},
		"see https://x.test": {Message: "see https://x.test", Media: &tg.MessageMediaWebPage{}},
	}
	for want, m := range cases {
		if got := body(m); got != want {
			t.Errorf("%q, want %q", got, want)
		}
	}
}

func TestOnlyClearRequestsAreSent(t *testing.T) {
	ok := `{"n":1,"chat":"!tg/u7","text":"hi","reply":{"id":"$tg/u7/10"}}`
	if r, err := parse(ok); err != nil || messageOf(r.Reply) != 10 {
		t.Fatal(r, err)
	}
	for _, bad := range []string{
		`{"n":1,"chat":"!ig/7","text":"hi"}`,
		`{"n":1,"chat":"!tg/u7","text":"hi","reply":{"id":"$tg/u8/10"}}`,
		`{"n":1,"chat":"!tg/u7","text":"hi","reply":{"id":"$tg/u7/x"}}`,
		`{"n":1,"chat":"!tg/u7","react":{"id":"$tg/u7/10"},"emoji":"👍"}`,
		`{"n":1,"chat":"!tg/u7","file":{"name":"a.jpg","mime":"image/jpeg","image":true,"data":"eA=="}}`,
		`{"n":1,"chat":"!tg/u7","text":"hi","new":true}`,
	} {
		if _, err := parse(bad); err == nil {
			t.Error("accepted", bad)
		}
	}
	request := &tg.MessagesSendMessageRequest{Message: "hi", RandomID: 5, ReplyTo: &tg.InputReplyToMessage{ReplyToMsgID: 3}}
	sent := echo(&tg.Updates{Updates: []tg.UpdateClass{&tg.UpdateMessageID{ID: 77, RandomID: 5}}}, request, "!tg/s9", me)
	if sent == nil || sent.ID != 77 || !sent.Out || sent.PeerID.(*tg.PeerChannel).ChannelID != 9 {
		t.Fatal(sent)
	}
	if echo(&tg.Updates{}, request, "!tg/u7", me) != nil {
		t.Fatal("an answer without a number shows nothing yet")
	}
	if failed(tgerr.New(403, "CHAT_WRITE_FORBIDDEN")).Error() != "Not sent (CHAT_WRITE_FORBIDDEN)" || failed(context.DeadlineExceeded) != errUnsure {
		t.Fatal("a refusal is not sent; a lost answer may have arrived")
	}
	b := testBridge(t)
	if err := b.transmit(pipe.Request{Chat: "!tg/u7", Text: "hi"}); err == nil || !strings.Contains(err.Error(), "offline") {
		t.Fatal("nothing is sent before the connection is up", err)
	}
}

func TestKeysAndUpdateStateAreKept(t *testing.T) {
	b := testBridge(t)
	ctx := b.ctx
	if validKeys(0, "0123456789abcdef0123456789abcdef") || validKeys(1, "xyz") || !validKeys(12345, "0123456789abcdef0123456789abcdef") {
		t.Fatal("key shape")
	}
	if linked, _ := b.saved.linked(ctx); linked {
		t.Fatal("a new file is not linked")
	}
	if err := b.saved.SetState(ctx, me, updates.State{Pts: 1, Qts: 2, Date: 3, Seq: 4}); err != nil {
		t.Fatal(err)
	}
	_ = b.saved.SetPts(ctx, me, 10)
	_ = b.saved.SetDateSeq(ctx, me, 30, 40)
	st, found, err := b.saved.GetState(ctx, me)
	if !found || err != nil || st.Pts != 10 || st.Qts != 2 || st.Date != 30 || st.Seq != 40 {
		t.Fatal(st, found, err)
	}
	_ = b.saved.SetChannelAccessHash(ctx, me, 9, 90)
	if _, found, _ := b.saved.GetChannelPts(ctx, me, 9); found {
		t.Fatal("a hash alone is not a position")
	}
	_ = b.saved.SetChannelPts(ctx, me, 9, 5)
	seen := 0
	_ = b.saved.ForEachChannels(ctx, me, func(_ context.Context, id int64, pts int) error {
		seen++
		if id != 9 || pts != 5 {
			t.Error(id, pts)
		}
		return nil
	})
	if hash, found, _ := b.saved.GetChannelAccessHash(ctx, me, 9); seen != 1 || !found || hash != 90 {
		t.Fatal(seen, hash, found)
	}
	if linked, _ := b.saved.linked(ctx); !linked {
		t.Fatal("a saved state means linked")
	}
	if err := b.saved.forgetAll(ctx); err != nil {
		t.Fatal(err)
	}
	if linked, _ := b.saved.linked(ctx); linked {
		t.Fatal("unlinking keeps the state")
	}
}

func TestOnlyRefusalsStopTheBridge(t *testing.T) {
	if !errors.Is(explain(tgerr.New(401, "AUTH_KEY_UNREGISTERED")), errUnlinked) || !errors.Is(explain(tgerr.New(400, "API_ID_INVALID")), errUnlinked) {
		t.Fatal("a refused login unlinks")
	}
	if explain(nil) != nil || explain(context.DeadlineExceeded) != nil || explain(tgerr.New(500, "INTERNAL")) != nil {
		t.Fatal("a passing failure is tried again")
	}
	if explain(errLogin) == nil {
		t.Fatal("a login that did not finish stops")
	}
}
