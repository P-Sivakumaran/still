package main

import (
	"testing"

	"github.com/gotd/td/tg"
)

func TestAGapStaysUntilItIsRead(t *testing.T) {
	b := testBridge(t)
	ctx := b.ctx
	room := "!tg/c5"
	_ = b.saved.advance(ctx, room, 100)
	if low, gap, _ := b.saved.from(ctx, room); low != 100 || gap {
		t.Fatal(low, gap)
	}
	_ = b.saved.openGap(ctx, room, 100)
	// A page arrives and moves the newest on, then the sync stops early.
	_ = b.saved.advance(ctx, room, 300)
	if low, gap, _ := b.saved.from(ctx, room); low != 100 || !gap {
		t.Fatal("the next sync starts from the bottom of the gap", low, gap)
	}
	_ = b.saved.openGap(ctx, room, 300)
	if low, _, _ := b.saved.from(ctx, room); low != 100 {
		t.Fatal("trying again keeps the first bottom", low)
	}
	_ = b.saved.closeGap(ctx, room)
	if low, gap, _ := b.saved.from(ctx, room); low != 300 || gap {
		t.Fatal(low, gap)
	}
}

func TestPostsAsAChannelHaveTheChannelsName(t *testing.T) {
	b := testBridge(t)
	ctx := b.ctx
	if _, _, err := b.learn(ctx, nil, []tg.ChatClass{&tg.Channel{ID: 6, Title: "News", Broadcast: true}, &tg.Channel{ID: 9, AccessHash: 90, Title: "Club", Megagroup: true}}); err != nil {
		t.Fatal(err)
	}
	if p, _ := b.saved.peer(ctx, 's', 6); p != nil {
		t.Fatal("a broadcast channel is not a chat")
	}
	post := &tg.Message{ID: 3, PeerID: &tg.PeerChannel{ChannelID: 9}, FromID: &tg.PeerChannel{ChannelID: 6}, Message: "hello", Date: 1}
	event, err := b.convert(ctx, post)
	if err != nil || event["sender"] != "@tg/-6" || event["still.name"] != "News" {
		t.Fatal(event, err)
	}
	anonymous := &tg.Message{ID: 4, PeerID: &tg.PeerChannel{ChannelID: 9}, FromID: &tg.PeerChannel{ChannelID: 9}, Message: "rules", Date: 1}
	if event, _ = b.convert(ctx, anonymous); event["still.name"] != "Club" {
		t.Fatal(event)
	}
	edit, err := b.edit(ctx, &tg.Message{ID: 3, PeerID: &tg.PeerChannel{ChannelID: 9}, Message: "hello all", EditDate: 9})
	if err != nil || edit == nil || edit["sender"] != "@tg/-6" {
		t.Fatal("a channel's post can be edited", edit, err)
	}
}

func TestOnlyRealEditsAreEdits(t *testing.T) {
	b := testBridge(t)
	ctx := b.ctx
	_, _ = b.convert(ctx, &tg.Message{ID: 1, PeerID: &tg.PeerUser{UserID: 7}, Message: "see x.test", Date: 1})
	for _, m := range []*tg.Message{
		{ID: 1, PeerID: &tg.PeerUser{UserID: 7}, Message: "see x.test", EditDate: 5, EditHide: true},
		{ID: 1, PeerID: &tg.PeerUser{UserID: 7}, Message: "see x.test"},
	} {
		if edit, _ := b.edit(ctx, m); edit != nil {
			t.Error("not an edit", edit)
		}
	}
	if edit, _ := b.edit(ctx, &tg.Message{ID: 1, PeerID: &tg.PeerUser{UserID: 7}, Message: "see y.test", EditDate: 5}); edit == nil {
		t.Fatal("a real edit")
	}
}

func TestMediaWithoutACaptionShowsNone(t *testing.T) {
	photo := &tg.MessageMediaPhoto{Photo: &tg.Photo{Sizes: []tg.PhotoSizeClass{&tg.PhotoSize{Type: "m", W: 2, H: 2, Size: 1}}}}
	cases := []tg.MessageMediaClass{photo,
		doc("video/mp4", &tg.DocumentAttributeVideo{}, &tg.DocumentAttributeAnimated{}),
		doc("video/mp4", &tg.DocumentAttributeVideo{}),
		doc("audio/mpeg", &tg.DocumentAttributeAudio{}),
		doc("application/zip"),
	}
	for _, media := range cases {
		_, content, _ := shape(&tg.Message{Media: media})
		if content["body"] != content["filename"] {
			t.Errorf("a made-up caption: %v", content)
		}
	}
	for in, out := range map[string]string{"😂": "🤣", "😮": "😱", "❤️": "❤", "👍": "👍"} {
		if got := telegramEmoji(in); got != out {
			t.Errorf("%s became %s", in, got)
		}
	}
}
