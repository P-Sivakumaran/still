package main

import (
	"bytes"
	"errors"
	"testing"

	"github.com/gotd/td/telegram/dcs"
	"github.com/gotd/td/tg"
	"still/pipe"
)

func doc(mime string, attributes ...tg.DocumentAttributeClass) *tg.MessageMediaDocument {
	return &tg.MessageMediaDocument{Document: &tg.Document{ID: 3, AccessHash: 4, FileReference: []byte{5}, MimeType: mime, Size: 100, Attributes: attributes}}
}

func TestMediaShowsAsWhatItIs(t *testing.T) {
	photo := &tg.MessageMediaPhoto{Photo: &tg.Photo{ID: 1, AccessHash: 2, FileReference: []byte{9}, Sizes: []tg.PhotoSizeClass{
		&tg.PhotoStrippedSize{Type: "i"}, &tg.PhotoSize{Type: "m", W: 320, H: 240, Size: 10}, &tg.PhotoSizeProgressive{Type: "y", W: 1280, H: 960, Sizes: []int{50, 90}},
		&tg.PhotoSize{Type: "w", W: 9000, H: 9000, Size: pipe.MaxMedia + 1},
	}}}
	kind, content, keep := shape(&tg.Message{Media: photo, Message: "look"})
	if kind != "m.room.message" || content["msgtype"] != "m.image" || content["body"] != "look" || keep == nil || keep.size != "y" || keep.kind != 'p' {
		t.Fatal("the biggest photo still downloads", kind, content, keep)
	}
	if loc, ok := keep.location().(*tg.InputPhotoFileLocation); !ok || loc.ID != 1 || loc.ThumbSize != "y" {
		t.Fatal(keep.location())
	}
	cases := []struct {
		media       tg.MessageMediaClass
		kind, type_ string
		body        string
		keeps       bool
	}{
		{doc("audio/ogg", &tg.DocumentAttributeAudio{Voice: true, Duration: 3}), "m.room.message", "m.audio", "voice note", true},
		{doc("video/mp4", &tg.DocumentAttributeVideo{W: 2, H: 2, Duration: 1.5}, &tg.DocumentAttributeAnimated{}), "m.room.message", "m.video", "gif", true},
		{doc("video/mp4", &tg.DocumentAttributeVideo{RoundMessage: true}), "m.room.message", "m.video", "video note", true},
		{doc("application/pdf", &tg.DocumentAttributeFilename{FileName: "a.pdf"}), "m.room.message", "m.file", "a.pdf", true},
		{doc("image/png", &tg.DocumentAttributeFilename{FileName: "b.png"}), "m.room.message", "m.image", "b.png", true},
		{doc("image/webp", &tg.DocumentAttributeSticker{Alt: "😀"}), "m.sticker", "", "sticker 😀", true},
		{doc("application/x-tgsticker", &tg.DocumentAttributeSticker{Alt: "😀"}), "m.room.message", "m.text", "[animated sticker 😀]", false},
		{&tg.MessageMediaPhoto{Photo: &tg.Photo{Sizes: []tg.PhotoSizeClass{&tg.PhotoSize{Type: "x", W: 1, H: 1}}}, TTLSeconds: 10}, "m.room.message", "m.text", viewOnce, false},
	}
	for _, c := range cases {
		kind, content, keep := shape(&tg.Message{Media: c.media})
		msgtype, _ := content["msgtype"].(string)
		if kind != c.kind || msgtype != c.type_ || content["body"] != c.body || (keep != nil) != c.keeps {
			t.Errorf("%s: %v %v %v", c.body, kind, content, keep)
		}
	}
	if _, content, _ := shape(&tg.Message{Media: doc("audio/ogg", &tg.DocumentAttributeAudio{Voice: true})}); content["filename"] != nil {
		t.Error("a voice note has no file name")
	}
	if _, content, _ := shape(&tg.Message{Media: &tg.MessageMediaGeo{}}); content != nil {
		t.Error("a place is still named in brackets")
	}
}

func TestMediaIsFetchedByItsEvent(t *testing.T) {
	b := testBridge(t)
	ctx := b.ctx
	m := &tg.Message{ID: 45, PeerID: &tg.PeerUser{UserID: 7}, Media: doc("application/pdf"), Date: 1}
	event, err := b.convert(ctx, m)
	if err != nil || event["content"].(object)["msgtype"] != "m.file" {
		t.Fatal(event, err)
	}
	room, id, ok := parseEvent(event["event_id"].(string))
	if !ok || room != "!tg/u7" || id != 45 {
		t.Fatal(room, id, ok)
	}
	for _, bad := range []string{"$tg/u7", "$tg/u7/x", "$tg/q7/1", "$wa/u7/1", "$tg/u7/0"} {
		if _, _, ok := parseEvent(bad); ok {
			t.Error("accepted", bad)
		}
	}
	f, err := b.saved.file(ctx, room, id)
	if err != nil || f == nil || f.kind != 'd' || f.id != 3 || !bytes.Equal(f.ref, []byte{5}) {
		t.Fatal(f, err)
	}
	_ = b.saved.forget(ctx, room, id)
	if f, _ = b.saved.file(ctx, room, id); f != nil {
		t.Fatal("a deleted message's file is forgotten")
	}
	if _, err := b.download("$tg/u7/45"); !errors.Is(err, errOffline) {
		t.Fatal("nothing downloads offline", err)
	}
	var out capped
	if _, err := out.Write(make([]byte, pipe.MaxMedia)); err != nil {
		t.Fatal(err)
	}
	if _, err := out.Write([]byte{1}); !errors.Is(err, pipe.ErrTooBig) {
		t.Fatal("a download stops at the limit")
	}
}

func TestReactionsChangeOnePersonAtATime(t *testing.T) {
	b := testBridge(t)
	ctx := b.ctx
	room := "!tg/c5"
	_ = b.saved.note(ctx, room, 1, 7)
	heart := &tg.ReactionEmoji{Emoticon: "❤"}
	both := &tg.MessageReactions{
		Results:         []tg.ReactionCount{{Reaction: heart, Count: 2, ChosenOrder: 1}},
		RecentReactions: []tg.MessagePeerReaction{{PeerID: &tg.PeerUser{UserID: 7}, Reaction: heart}, {PeerID: &tg.PeerUser{UserID: me}, Reaction: heart}},
	}
	both.Results[0].SetChosenOrder(1)
	events, err := b.reacted(ctx, room, 1, both, 1000)
	if err != nil || len(events) != 2 {
		t.Fatal(events, err)
	}
	if again, _ := b.reacted(ctx, room, 1, both, 2000); len(again) != 0 {
		t.Fatal("nothing new, nothing shown", again)
	}
	// Ann took hers back, and the list names everyone, so hers goes.
	mine := &tg.MessageReactions{Results: []tg.ReactionCount{{Reaction: heart, Count: 1}}, RecentReactions: []tg.MessagePeerReaction{{PeerID: &tg.PeerUser{UserID: me}, Reaction: heart}}}
	mine.Results[0].SetChosenOrder(1)
	events, _ = b.reacted(ctx, room, 1, mine, 3000)
	if len(events) != 1 || events[0]["sender"] != "@tg/7" || events[0]["content"].(object)["m.relates_to"].(object)["key"] != "" {
		t.Fatal(events)
	}
	// A list that leaves people out takes nobody's away, except yours, which Telegram always says.
	partial := &tg.MessageReactions{Results: []tg.ReactionCount{{Reaction: heart, Count: 9}}}
	events, _ = b.reacted(ctx, room, 1, partial, 4000)
	if len(events) != 1 || events[0]["sender"] != "@tg/42" || events[0]["event_id"] != "$tg/c5/1/reaction/42" {
		t.Fatal(events)
	}
	if events, _ = b.reacted(ctx, room, 99, both, 1); len(events) != 0 {
		t.Fatal("reactions to a message still never had are dropped")
	}
	if event, _ := b.myReaction(ctx, room, 1, "👍"); event["content"].(object)["m.relates_to"].(object)["key"] != "👍" {
		t.Fatal(event)
	}
	if now, _ := b.saved.reactions(ctx, room, 1); now[me] != "👍" {
		t.Fatal(now)
	}
}

func TestDirectChatReactionsNeedNoList(t *testing.T) {
	b := testBridge(t)
	ctx := b.ctx
	room := "!tg/u7"
	_ = b.saved.note(ctx, room, 1, 7)
	theirs := &tg.MessageReactions{Results: []tg.ReactionCount{{Reaction: &tg.ReactionEmoji{Emoticon: "👍"}, Count: 1}}}
	events, _ := b.reacted(ctx, room, 1, theirs, 1)
	if len(events) != 1 || events[0]["sender"] != "@tg/7" || events[0]["content"].(object)["m.relates_to"].(object)["key"] != "👍" {
		t.Fatal(events)
	}
	same := &tg.MessageReactions{Results: []tg.ReactionCount{{Reaction: &tg.ReactionEmoji{Emoticon: "👍"}, Count: 2}}}
	same.Results[0].SetChosenOrder(1)
	if events, _ = b.reacted(ctx, room, 1, same, 2); len(events) != 1 || events[0]["sender"] != "@tg/42" {
		t.Fatal("both chose the same one", events)
	}
	if events, _ = b.reacted(ctx, room, 1, &tg.MessageReactions{}, 3); len(events) != 2 {
		t.Fatal("both took theirs back", events)
	}
}

func TestOnlyPort443IsUsed(t *testing.T) {
	list := dcs.List{Options: []tg.DCOption{{ID: 2, Port: 443}, {ID: 2, Port: 80}, {ID: 2, Port: 5222, MediaOnly: true}}}
	kept := trim(list)
	if len(kept.Options) != 1 || kept.Options[0].Port != 443 || len(list.Options) != 3 {
		t.Fatal(kept)
	}
}
