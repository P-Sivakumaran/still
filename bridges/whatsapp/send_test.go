package main

import (
	"strings"
	"testing"
	"time"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"still/pipe"
)

func TestSendRefusesWhatIsNotOneMessageToOneChat(t *testing.T) {
	for _, line := range []string{
		`nonsense`,
		`{"chat":"!wa/status@broadcast","text":"hi"}`,
		`{"chat":"!wa/1@newsletter","text":"hi"}`,
		`{"chat":"1@s.whatsapp.net","text":"hi"}`,
		`{"chat":"!wa/s.whatsapp.net","text":"hi"}`,
		`{"chat":"!wa/1@s.whatsapp.net","text":"  "}`,
		`{"chat":"!wa/1@s.whatsapp.net","text":"hi","delete":{"id":"$wa/1/A","mine":true}}`,
		`{"chat":"!wa/1@s.whatsapp.net","delete":{"id":"$wa/1/A","mine":false}}`,
		`{"chat":"!wa/1@s.whatsapp.net","text":"later","edit":{"id":"$wa/1/A","mine":false}}`,
		`{"chat":"!wa/1@s.whatsapp.net","edit":{"id":"$wa/1/A","mine":true}}`,
		`{"chat":"!wa/1@s.whatsapp.net","text":"later","edit":{"id":"$wa/1/A","mine":true},"file":{"name":"a","data":"eA=="}}`,
		`{"chat":"!wa/1@s.whatsapp.net","text":"hi","file":{"name":"v.ogg","voice":true,"seconds":3,"data":"T2dnUw=="}}`,
		`{"chat":"!wa/1@s.whatsapp.net","file":{"name":"v.ogg","voice":true,"data":"T2dnUw=="}}`,
		`{"chat":"!wa/1@s.whatsapp.net","new":true}`,
		`{"chat":"!wa/1@s.whatsapp.net","text":"hi","secret":true}`,
		`{"chat":"!wa/1@s.whatsapp.net","file":{"name":"x"}}`,
	} {
		if _, _, err := parse(line); err == nil {
			t.Fatal("accepted " + line)
		}
	}
	if _, _, err := parse(`{"chat":"!wa/1-2@g.us","text":"hi"}`); err != nil {
		t.Fatal(err)
	}
	if _, _, err := parse(`{"chat":"!wa/15551212000@s.whatsapp.net","text":"hi","new":true}`); err != nil {
		t.Fatal(err)
	}
}

func TestAReactionPointsAtTheHiddenChat(t *testing.T) {
	pn := types.NewJID("111", types.DefaultUserServer)
	hidden := types.NewJID("999", types.HiddenUserServer)
	if got := reactionChat(pn, hidden); got.String() != "999@lid" {
		t.Fatal(got)
	}
	group := types.NewJID("1-2", types.GroupServer)
	if reactionChat(group, hidden).Server != types.GroupServer {
		t.Fatal("a group stays a group")
	}
	key := keyOf(&pipe.Target{ID: "$wa/1-2@g.us/OLD", Mine: false}, group, types.NewJID("333", types.HiddenUserServer))
	if key.GetFromMe() || key.GetParticipant() != "333@lid" || key.GetID() != "OLD" || key.GetRemoteJID() != group.String() {
		t.Fatal(key)
	}
	own := types.NewJID("222", types.DefaultUserServer)
	if !samePerson(types.NewJID("888", types.HiddenUserServer), own, types.NewJID("888", types.HiddenUserServer), false) {
		t.Fatal("the hidden id is still you")
	}
	if _, _, err := parse(`{"chat":"!wa/1@hosted","text":"hi"}`); err != nil {
		t.Fatal(err)
	}
	if _, chat, err := parse(`{"chat":"!wa/1@c.us","text":"hi"}`); err != nil || chat.Server != types.DefaultUserServer {
		t.Fatal(chat, err)
	}
}

func TestPhoneNumbersAreInternational(t *testing.T) {
	if got, err := canonicalPhone("15551212000"); err != nil || got != "+15551212000" {
		t.Fatal(got, err)
	}
	if got, err := canonicalPhone("+15551212000"); err != nil || got != "+15551212000" {
		t.Fatal(got, err)
	}
	if _, err := canonicalPhone("123"); err == nil {
		t.Fatal("a short number was accepted")
	}
}

func TestSendBuildsWhatStillReadsBack(t *testing.T) {
	ann, me := types.NewJID("111", types.DefaultUserServer), types.NewJID("999", types.DefaultUserServer)
	build := func(line string) string {
		t.Helper()
		r, chat, err := parse(line)
		if err != nil {
			t.Fatal(err)
		}
		msg := compose(r, chat, ann, whatsmeow.UploadResponse{DirectPath: "/v/x", MediaKey: []byte("MEDIAKEY")})
		return dump(t, convert(&events.Message{Message: msg, Info: types.MessageInfo{
			ID: "NEW", Timestamp: time.Unix(1000, 0), MessageSource: types.MessageSource{Chat: chat, Sender: me, IsFromMe: true},
		}}, plain{}))
	}
	chat := `{"chat":"!wa/111@s.whatsapp.net",`
	old := `{"id":"$wa/111@s.whatsapp.net/OLD","sender":"@wa/111@s.whatsapp.net","text":"before","mine":`
	for line, wants := range map[string][]string{
		chat + `"text":"hello"}`:                                    {`"body":"hello"`, `"sender":"@wa/999@s.whatsapp.net"`},
		chat + `"text":"yes","timer":60,"reply":` + old + `false}}`: {`"event_id":"$wa/111@s.whatsapp.net/OLD"`, `"still.expires_ts":1060000`},
		chat + `"emoji":"x","react":` + old + `false}}`:             {`"m.reaction"`, `"key":"x"`},
		chat + `"delete":` + old + `true}}`:                         {`"redacts":"$wa/111@s.whatsapp.net/OLD"`},
		chat + `"text":"later","edit":` + old + `true}}`:            {`"m.replace"`, `"event_id":"$wa/111@s.whatsapp.net/OLD"`, `"body":"later"`},
		chat + `"text":"look","timer":60,"file":{"name":"a.jpg","mime":"image/jpeg","image":true,"thumb":"VEhVTUI=","data":"eA=="}}`: {
			`"m.image"`, `"body":"look"`, `"still.thumbnail":"VEhVTUI="`, `"still.expires_ts"`},
		chat + `"file":{"name":"a.pdf","mime":"application/pdf","data":"eA=="}}`:                                     {`"m.file"`, `"filename":"a.pdf"`},
		chat + `"file":{"name":"v.ogg","mime":"audio/ogg; codecs=opus","voice":true,"seconds":4,"data":"T2dnUw=="}}`: {`msc3245.voice`, `"duration":4000`},
	} {
		got := build(line)
		for _, want := range wants {
			if !strings.Contains(got, want) || strings.Contains(got, "MEDIAKEY") || strings.Contains(got, "TUVESUFLRVk") {
				t.Fatalf("%s\nmade %s\nwanted %s", line, got, want)
			}
		}
	}
}
