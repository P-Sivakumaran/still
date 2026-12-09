package main

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"go.mau.fi/mautrix-meta/pkg/instameow/slidetypes"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"still/pipe"
)

func fake(t *testing.T) *bridge {
	t.Helper()
	db, err := pipe.OpenDB(filepath.Join(t.TempDir(), "session.db"), strings.Repeat("ab", 32))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { db.Close() })
	keep, err := openSaved(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	return &bridge{ctx: context.Background(), saved: keep, me: 9}
}

func (b *bridge) read(t *testing.T, raw string) (*slidetypes.Message, string) {
	t.Helper()
	var m slidetypes.Message
	if err := json.Unmarshal([]byte(raw), &m); err != nil {
		t.Fatal(err)
	}
	events, err := b.convert(b.ctx, "77", &m)
	if err != nil {
		t.Fatal(err)
	}
	out, _ := json.Marshal(events)
	return &m, string(out)
}

func TestMessagesBecomeEventsWithoutLinks(t *testing.T) {
	b := fake(t)
	if err := b.saved.setNames(b.ctx, []*slidetypes.User{{InteropMessagingUserFBID: 5, FullName: "Ann"}}); err != nil {
		t.Fatal(err)
	}
	head := `{"id":"mid.1","sender_fbid":"5","timestamp_ms":"1000","content":`
	for raw, wants := range map[string][]string{
		head + `{"__typename":"SlideMessageText","text_body":"hi"},"replied_to_message_id":"mid.0","reactions":[{"reaction":"x","sender_fbid":"9","reaction_timestamp_ms":"1"}]}`: {
			`"body":"hi"`, `"still.name":"Ann"`, `"sender":"@ig/5"`, `"event_id":"$ig/77/mid.0"`, `$ig/77/mid.1/reaction/9`},
		// The addresses are not Meta's, so nothing is fetched.
		head + `{"__typename":"SlideMessageMultiMediaContent","ordered_photo_video_attachments":[
			{"attachment_cdn_url":"https://SECRET.example/1","preview_cdn_url":"https://SECRET.example/p"},{"__typename":"SlideVideo","attachment_cdn_url":"https://SECRET.example/2"}]}}`: {
			`"m.image"`, `"m.video"`, `"event_id":"$ig/77/mid.1+1"`},
		head + `{"__typename":"SlideMessageRavenImageContent","view_mode":0,"attachment":{"attachment_cdn_url":"https://SECRET.example/3"}}}`: {`view_limited`},
		head + `{"__typename":"SlideMessageAudiosContent","audio_attachments":[{"playable_duration_ms":3000,"attachment_cdn_url":"https://SECRET.example/4"}]}}`: {
			`msc3245.voice`, `"duration":3000`},
		head + `{"__typename":"SlideMessageXMAContent","xma":{"title_text":"a reel","target_url":"https://instagram.com/reel/1"}}}`:                                                                {`a reel\nhttps://instagram.com/reel/1`},
		head + `{"__typename":"SlideMessageXMAContent","xma":{"title_text":"a post","target_url":"https://www.instagram.com/p/Ab/","preview_image":{"url":"https://SECRET.example/6"}}}}`:          {`"m.text"`, `a post`},
		head + `{"__typename":"SlideMessageXMAContent","xma":{"title_text":"a story","target_url":"https://www.instagram.com/stories/ann/1","preview_image":{"url":"https://SECRET.example/7"}}}}`: {`"m.text"`},
		head + `{"__typename":"SlideMessageXMAContent","xma":{"title_text":"Cafe","target_url":"https://maps.google.com/?q=51.5,-0.07"}}}`:                                                         {`"m.location"`, `geo:51.500000,-0.070000`},
		head + `{"__typename":"Surprise"}}`: {`cannot show`},
	} {
		_, got := b.read(t, raw)
		for _, want := range wants {
			if !strings.Contains(got, want) || strings.Contains(got, "SECRET") {
				t.Fatalf("%s\nmade %s\nwanted %s", raw, got, want)
			}
		}
	}
}

func TestViewOnceLinksAreNeverKept(t *testing.T) {
	b := fake(t)
	b.read(t, `{"id":"mid.1","sender_fbid":"5","timestamp_ms":"1000","content":{"__typename":"SlideMessageRavenVideoContent","view_mode":1,"attachment":{"attachment_cdn_url":"https://x.fbcdn.net/3"}}}`)
	if link, err := b.saved.url(b.ctx, "$ig/77/mid.1"); err != nil || link != "" {
		t.Fatal(link, err)
	}
}

func TestEditsDeletesAndReactionsFindTheirMessage(t *testing.T) {
	b := fake(t)
	b.read(t, `{"id":"mid.1","sender_fbid":"5","timestamp_ms":"1000","content":{"__typename":"SlideMessageImageContent","attachments":[{"attachment_cdn_url":"https://no.example/1"},{"attachment_cdn_url":"https://no.example/2"}]},
		"reactions":[{"log_message_id":"r1","reaction":"x","sender_fbid":"5","reaction_timestamp_ms":"1"}]}`)
	edit, err := b.edit(b.ctx, "77", &slidetypes.EditMessageEvent{MessageID: "mid.1", TextBody: "new"})
	if err != nil || edit["sender"] != "@ig/5" {
		t.Fatal(edit, err)
	}
	if edit, err = b.edit(b.ctx, "77", &slidetypes.EditMessageEvent{MessageID: "mid.unknown"}); edit != nil || err != nil {
		t.Fatal(edit, err)
	}
	gone, err := b.reaction(b.ctx, "77", "other", &slidetypes.Reaction{LogMessageID: "r1"}, true)
	if err != nil || gone["event_id"] != "$ig/77/mid.1/reaction/5" {
		t.Fatal(gone, err)
	}
	if err = b.saved.forget(b.ctx, "$ig/77/mid.1"); err != nil {
		t.Fatal(err)
	}
	for _, id := range []string{"$ig/77/mid.1", "$ig/77/mid.1+1"} {
		if link, _ := b.saved.url(b.ctx, id); link != "" {
			t.Fatal("the link outlived its message")
		}
	}
	past := time.Now().Add(-time.Hour).UnixMilli()
	_ = b.saved.note(b.ctx, "$old", 5, past, "x")
	if err = b.saved.forgetExpired(b.ctx); err != nil {
		t.Fatal(err)
	}
	if sender, _ := b.saved.sender(b.ctx, "$old"); sender != 0 {
		t.Fatal("an expired message was kept")
	}
}

func TestAReactionDoesNotWaitForTheLongThreadId(t *testing.T) {
	if !usesShortID(pipe.Request{React: &pipe.Target{ID: "$ig/1/m"}}) || !usesShortID(pipe.Request{Text: "hi"}) {
		t.Fatal("a reaction, and ordinary words, use the id the room already has")
	}
	if usesShortID(pipe.Request{Text: "a", Reply: &pipe.Target{ID: "$ig/1/m"}}) || usesShortID(pipe.Request{Delete: &pipe.Target{ID: "$ig/1/m", Mine: true}}) {
		t.Fatal("a reply and a delete still wait for the long id")
	}
}

func TestSendRefusesOtherChatsAndFiles(t *testing.T) {
	for line, want := range map[string]bool{
		`{"chat":"!ig/77","text":"hi"}`: true, `{"chat":"!wa/77","text":"hi"}`: false, `{"chat":"!ig/7/7","text":"hi"}`: false,
		`{"chat":"!ig/77","text":"hi","reply":{"id":"$ig/77/mid.1"}}`:                          true,
		`{"chat":"!ig/77","text":"hi","reply":{"id":"$ig/78/mid.1"}}`:                          false,
		`{"chat":"!ig/77","delete":{"id":"$ig/77/mid.1","mine":false}}`:                        false,
		`{"chat":"!ig/77","text":"later","edit":{"id":"$ig/77/mid.1","mine":true}}`:            true,
		`{"chat":"!ig/77","text":"later","edit":{"id":"$ig/77/mid.1","mine":false}}`:           false,
		`{"chat":"!ig/77","edit":{"id":"$ig/77/mid.1","mine":true}}`:                           false,
		`{"chat":"!ig/77","text":"later","edit":{"id":"$ig/78/mid.1","mine":true}}`:            false,
		`{"chat":"!ig/77","text":"hi","new":true}`:                                             true,
		`{"chat":"!ig/77","new":true}`:                                                         false,
		`{"chat":"!ig/77","text":"hi","secret":true}`:                                          false,
		`{"chat":"!ig/77","file":{"name":"a.pdf","data":"eA=="}}`:                              false,
		`{"chat":"!ig/77","file":{"name":"a","image":true,"data":"eA=="}}`:                     true,
		`{"chat":"!ig/77","file":{"name":"v.ogg","voice":true,"seconds":3,"data":"T2dnUw=="}}`: false,
	} {
		if _, _, err := parse(line); (err == nil) != want {
			t.Fatal(line, err)
		}
	}
	if target(&pipe.Target{ID: "$ig/77/mid.1+2"}) != "mid.1" {
		t.Fatal("a photo of a message is that message")
	}
}

func TestALogoutIsUnlinked(t *testing.T) {
	if !errors.Is(explain(httpclient.ErrTokenInvalidatedRedirect), errUnlinked) || explain(context.DeadlineExceeded) != nil {
		t.Fatal("a logged-out session has to be linked again")
	}
}

func TestStickersCanBeFetched(t *testing.T) {
	m := &slidetypes.Message{}
	m.Content.Content = &slidetypes.MessageContentSticker{PreviewURL: "link"}
	if parts := contentOf(m); len(parts) != 1 || !parts[0].sticker || parts[0].url != "link" {
		t.Fatalf("a sticker is %+v", parts)
	}
}

func TestReceiptsComeOnlyFromOtherPeople(t *testing.T) {
	b := fake(t)
	pipe.Heard()
	for _, who := range []string{"5", "9"} {
		evt := &slidetypes.ReadReceiptEvent{}
		if err := json.Unmarshal([]byte(`{"read_receipt":{"participant_fbid":"`+who+`","watermark_timestamp_ms":"7000"}}`), evt); err != nil {
			t.Fatal(err)
		}
		if err := b.delta(b.ctx, &slidetypes.Delta{ThreadIGID: "77", Data: evt}); err != nil {
			t.Fatal(err)
		}
	}
	got := pipe.Heard()
	if len(got) != 1 || !got[0].Seen || got[0].Upto != 7000 || got[0].Room != "!ig/77" || got[0].Person != "@ig/5" {
		t.Fatal(got)
	}
}

func TestAReelIsKeptAsItsNumber(t *testing.T) {
	b := fake(t)
	share := func(link, image string) part {
		m := &slidetypes.Message{}
		m.Content.Content = &slidetypes.MessageContentXMA{XMA: &slidetypes.XMAContent{TitleText: "cats", TargetID: "123", TargetURL: link, PreviewImage: &slidetypes.XMAPreviewImage{URL: image}}}
		return contentOf(m)[0]
	}
	const picture = "https://x.fbcdn.net/p"
	if p := share("https://www.instagram.com/reel/Ab-1/?x=1", picture); p.url != "reel:123/Ab-1" || p.preview != picture || p.content["still.click"] != true || p.content["msgtype"] != "m.video" {
		t.Fatalf("a reel is %+v", p)
	}
	if p := share("https://www.instagram.com/p/Ab/", picture); p.url != picture || p.content["msgtype"] != "m.image" {
		t.Fatalf("a post is %+v", p)
	}
	if p := share("https://www.instagram.com/stories/ann/1", picture); p.url != "" || p.preview != "" || p.content["msgtype"] != "m.text" {
		t.Fatalf("a story is %+v", p)
	}
	for want, all := range map[string][]version{
		"fits": {{"big", 1080}, {"fits", 720}, {"small", 480}}, "most": {{"less", 320}, {"most", 640}}, "only": {{"", 720}, {"only", 0}}, "": nil,
	} {
		if got := fitting(all); got != want {
			t.Fatal(got, want)
		}
	}
	if _, err := b.reel("123/Ab-1"); err == nil {
		t.Fatal("a reel was asked for before the connection was up")
	}
	for _, bad := range [][2]string{{"https://evil.example/reel/a/", "1"}, {"https://www.instagram.com/reel/a/", "1/../x"}, {"https://www.instagram.com/p/a/", "1"}, {"https://www.instagram.com/reel/../x", "1"}} {
		if reelOf(bad[0], bad[1]) != "" {
			t.Fatal(bad)
		}
	}
}

func TestADirectChatIsOnePersonInTheAddressBook(t *testing.T) {
	ann := &slidetypes.User{FullName: "Ann Lee", Username: "ann.lee"}
	card := directCard(&slidetypes.ThreadInfo{ID: "5", Users: []*slidetypes.User{ann}})
	if card == nil || card["name"] != "Ann Lee" || card["handle"] != "@ann.lee" || card["id"] != roomID("5") {
		t.Errorf("%v", card)
	}
	group := &slidetypes.ThreadInfo{ID: "6", IsGroup: true, Users: []*slidetypes.User{ann, {Username: "bo"}}}
	if directCard(group) != nil {
		t.Error("a group became a person")
	}
}
