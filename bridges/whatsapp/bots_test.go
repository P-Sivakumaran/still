package main

import (
	"context"
	"fmt"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"go.mau.fi/whatsmeow/proto/waAICommon"
	"go.mau.fi/whatsmeow/proto/waAICommonDeprecated"
	"go.mau.fi/whatsmeow/proto/waE2E"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"
	"still/pipe"
)

func answer(id string, msg *waE2E.Message) *events.Message {
	evt := message(id, msg)
	evt.Info.PushName = ""
	evt.Info.Chat, evt.Info.Sender = types.NewMetaAIJID, types.NewMetaAIJID
	return evt
}

func body(event object) any { return event["content"].(object)["body"] }

func TestMetaAIAnswerIsOneMessage(t *testing.T) {
	say := func(text string) *waE2E.Message { return &waE2E.Message{Conversation: &text} }
	first := convert(answer("A", say("The")), plain{})
	if first["still.name"] != "Meta AI" || first["still.newness"] != nil {
		t.Fatal(first)
	}
	later := answer("B", say("The sky"))
	later.Info.MsgBotInfo = types.MsgBotInfo{EditType: types.EditTypeLast, EditTargetID: "A", EditSenderTimestampMS: time.UnixMilli(7)}
	if grown := convert(later, plain{}); grown["event_id"] != first["event_id"] || grown["still.newness"] != int64(7) {
		t.Fatal(grown)
	}
	// The same piece can come wrapped as an edit, and as a forward inside that.
	forward := &waE2E.Message{BotForwardedMessage: &waE2E.FutureProofMessage{Message: say("The sky")}}
	for _, inner := range []*waE2E.Message{say("The sky"), forward} {
		later.Message = &waE2E.Message{ProtocolMessage: &waE2E.ProtocolMessage{
			Type: waE2E.ProtocolMessage_MESSAGE_EDIT.Enum(), EditedMessage: inner}}
		if grown := convert(later, plain{}); grown["event_id"] != first["event_id"] || grown["still.newness"] != int64(7) || body(grown) != "The sky" {
			t.Fatal(grown)
		}
	}
	// Nothing readable never takes the place of something readable.
	later.Message = &waE2E.Message{RichResponseMessage: &waE2E.AIRichResponseMessage{}}
	if empty := convert(later, plain{}); empty["still.newness"] != int64(-1) || body(empty) != unreadable {
		t.Fatal(empty)
	}
	lost := missed(&events.UndecryptableMessage{Info: later.Info}, plain{})
	if lost["event_id"] != first["event_id"] || lost["still.newness"] != int64(-1) {
		t.Fatal(lost)
	}
	// A person cannot rewrite a message this way.
	person := message("B", say("forged"))
	person.Info.MsgBotInfo = later.Info.MsgBotInfo
	forged := convert(person, plain{})
	if !strings.HasSuffix(forged["event_id"].(string), "/B") || forged["still.newness"] != nil {
		t.Fatal(forged)
	}
	// A person's message that stays on the phone, such as a login code, leaves a note.
	note := missed(&events.UndecryptableMessage{Info: person.Info}, plain{})
	if body(note) != phoneOnly || note["still.newness"] != int64(-1) || note["event_id"] != forged["event_id"] {
		t.Fatal(note)
	}
	if missed(&events.UndecryptableMessage{Info: person.Info, DecryptFailMode: events.DecryptFailHide}, plain{}) != nil {
		t.Fatal("a message WhatsApp asks to hide left a note")
	}
}

func TestMetaAIRichAnswerIsReadableWithoutLinks(t *testing.T) {
	link := &waAICommonDeprecated.AIRichResponseImageURL{ImagePreviewURL: proto.String("https://cdn.example/a"), ImageHighResURL: proto.String("https://cdn.example/b")}
	rich := &waE2E.AIRichResponseMessage{Submessages: []*waAICommonDeprecated.AIRichResponseSubMessage{
		{MessageType: waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_TEXT.Enum(), MessageText: proto.String("Like this:")},
		{MessageType: waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_CODE.Enum(), CodeMetadata: &waAICommonDeprecated.AIRichResponseCodeMetadata{
			CodeBlocks: []*waAICommonDeprecated.AIRichResponseCodeMetadata_AIRichResponseCodeBlock{{CodeContent: proto.String("let ")}, {CodeContent: proto.String("x")}}}},
		{MessageType: waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_TABLE.Enum(), TableMetadata: &waAICommonDeprecated.AIRichResponseTableMetadata{
			Rows: []*waAICommonDeprecated.AIRichResponseTableMetadata_AIRichResponseTableRow{{Items: []string{"a", "b"}}, {Items: []string{"1", "2"}}}}},
		{MessageType: waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_INLINE_IMAGE.Enum(), ImageMetadata: &waAICommonDeprecated.AIRichResponseInlineImageMetadata{
			ImageURL: link, ImageText: proto.String("a cat")}},
	}}
	// Passed on by a person, so it arrives wrapped.
	event := convert(message("A", &waE2E.Message{BotForwardedMessage: &waE2E.FutureProofMessage{Message: &waE2E.Message{RichResponseMessage: rich}}}), plain{})
	if body(event) != "Like this:\n\nlet x\n\na | b\n1 | 2\n\na cat\n\n[picture, open it on your phone]" || strings.Contains(dump(t, event), "cdn.example") {
		t.Fatal(event)
	}
	unified := &waE2E.AIRichResponseMessage{UnifiedResponse: &waAICommon.AIRichResponseUnifiedResponse{
		Data: []byte(`{"sections":[{"view_model":{"primitive":{"__typename":"GenAIMarkdownTextUXPrimitive","text":"Hello"}}},{"url":"https://cdn.example/c"}]}`)}}
	if event = convert(answer("A", &waE2E.Message{RichResponseMessage: unified}), plain{}); body(event) != "Hello" {
		t.Fatal(event)
	}
}

func TestMetaAIHasOneChat(t *testing.T) {
	if botNumber(types.NewMetaAIJID) != types.MetaAIJID || botAddress(types.MetaAIJID) != types.NewMetaAIJID {
		t.Fatal("the two addresses are two chats")
	}
	ann := types.NewJID("111", types.DefaultUserServer)
	if botNumber(ann) != ann || botAddress(ann) != ann || botName(ann) != "" || botName(types.MetaAIJID) != "Meta AI" {
		t.Fatal("a person became a bot")
	}
}

func TestBusinessMessagesShowTheirWords(t *testing.T) {
	list := &waE2E.Message{ListMessage: &waE2E.ListMessage{Title: proto.String("Order 7"), Description: proto.String("On its way")}}
	code := &waE2E.Message{TemplateMessage: &waE2E.TemplateMessage{HydratedTemplate: &waE2E.TemplateMessage_HydratedFourRowTemplate{HydratedContentText: proto.String("Your table is ready")}}}
	if got := body(convert(message("A", list), plain{})); got != "Order 7\nOn its way" {
		t.Fatal(got)
	}
	if got := body(convert(message("B", code), plain{})); got != "Your table is ready" {
		t.Fatal(got)
	}
}

func TestMetaAIPictureKeysKeepTheNewest(t *testing.T) {
	ctx := context.Background()
	db, err := pipe.OpenDB(filepath.Join(t.TempDir(), "session.db"), strings.Repeat("ab", 32))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	// A table from before bots had newness, with a key under the bot's newer id.
	old, _ := proto.Marshal(&waE2E.Message{ImageMessage: &waE2E.ImageMessage{DirectPath: proto.String("/v/old")}})
	if _, err = db.Exec("CREATE TABLE still_media (event_id TEXT PRIMARY KEY, sender TEXT NOT NULL, expires INTEGER NOT NULL, media BLOB NOT NULL)"); err != nil {
		t.Fatal(err)
	}
	bot, number := types.NewMetaAIJID, types.MetaAIJID
	if _, err = db.Exec("INSERT INTO still_media VALUES (?, ?, 0, ?)", eventID(bot, "OLD"), "@wa/"+bot.String(), old); err != nil {
		t.Fatal(err)
	}
	var keys keyring
	for range 2 {
		if keys, err = openKeyring(ctx, db); err != nil {
			t.Fatal(err)
		}
	}
	path := func(id string) string {
		t.Helper()
		found, err := keys.find(ctx, id)
		if err != nil {
			t.Fatal(id, err)
		}
		return found.GetDirectPath()
	}
	if path(eventID(bot, "OLD")) != "/v/old" || path(eventID(number, "OLD")) != "/v/old" {
		t.Fatal("an old key was lost")
	}
	for _, piece := range []struct {
		newness int64
		want    string
	}{{0, "/v/0"}, {20, "/v/20"}, {10, "/v/20"}, {0, "/v/20"}, {30, "/v/30"}} {
		evt := answer("B", &waE2E.Message{ImageMessage: &waE2E.ImageMessage{
			DirectPath: proto.String(fmt.Sprintf("/v/%d", piece.newness)), MediaKey: []byte("k"), FileEncSHA256: []byte("h")}})
		event := object{"event_id": eventID(number, "A"), "sender": "@wa/" + number.String(), "still.newness": piece.newness}
		if err = keys.note(ctx, evt, event); err != nil {
			t.Fatal(err)
		}
		if got := path(eventID(number, "A")); got != piece.want {
			t.Fatal(piece, got)
		}
	}
}
