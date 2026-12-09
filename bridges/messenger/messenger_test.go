package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/armadilloutil"
	"go.mau.fi/whatsmeow/proto/waAdv"
	"go.mau.fi/whatsmeow/proto/waArmadilloApplication"
	"go.mau.fi/whatsmeow/proto/waArmadilloXMA"
	"go.mau.fi/whatsmeow/proto/waCommon"
	"go.mau.fi/whatsmeow/proto/waConsumerApplication"
	"go.mau.fi/whatsmeow/proto/waMediaTransport"
	"go.mau.fi/whatsmeow/proto/waMsgApplication"
	"go.mau.fi/whatsmeow/store/sqlstore"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	waLog "go.mau.fi/whatsmeow/util/log"
	"google.golang.org/protobuf/proto"
	"still/pipe"
)

const me, ann = 42, 7

func testBridge(t *testing.T) *bridge {
	t.Helper()
	db, err := pipe.OpenDB(filepath.Join(t.TempDir(), "s.db"), strings.Repeat("ab", 32))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { db.Close() })
	container := sqlstore.NewWithDB(db, "sqlite3", waLog.Noop)
	if err = container.Upgrade(context.Background()); err != nil {
		t.Fatal(err)
	}
	keep, err := openSaved(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	b := &bridge{ctx: context.Background(), saved: keep, container: container, me: me, again: make(chan error, 1), wake: make(chan struct{}, 1)}
	b.sync.restart()
	return b
}

// heard runs do while playing still: it saves every batch and acks it.
func heard(t *testing.T, do func()) (batches []object) {
	t.Helper()
	old := os.Stdout
	read, write, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	os.Stdout = write
	done := make(chan struct{})
	go func() {
		lines := bufio.NewScanner(read)
		lines.Buffer(nil, 1<<20)
		for lines.Scan() {
			var line object
			if json.Unmarshal(lines.Bytes(), &line) == nil && line["type"] == "batch" {
				batches = append(batches, line)
				pipe.Ack(uint64(line["n"].(float64)))
			}
		}
		close(done)
	}()
	do()
	os.Stdout = old
	write.Close()
	<-done
	return batches
}

func eventsOf(batches []object) (all []map[string]any) {
	for _, batch := range batches {
		for _, event := range batch["events"].([]any) {
			all = append(all, event.(map[string]any))
		}
	}
	return all
}

func (b *bridge) feed(t *testing.T, tbl *table.LSTable) (batches []object, asks []int64) {
	t.Helper()
	batches = heard(t, func() {
		var err error
		if asks, err = b.update(b.ctx, tbl); err != nil {
			t.Error(err)
		}
	})
	return batches, asks
}

func thread(key int64, kind table.ThreadType, folder string, last int64) *table.LSTable {
	return &table.LSTable{LSDeleteThenInsertThread: []*table.LSDeleteThenInsertThread{{ThreadKey: key, ThreadType: kind, FolderName: folder, LastActivityTimestampMs: last}}}
}

func says(key int64, id, text string, when int64) *table.LSTable {
	return &table.LSTable{LSInsertMessage: []*table.LSInsertMessage{{ThreadKey: key, MessageId: id, SenderId: ann, Text: text, TimestampMs: when}}}
}

func secret(id, text string) *events.FBMessage {
	return &events.FBMessage{
		Message: wrap(&waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_MessageText{MessageText: &waCommon.MessageText{Text: &text}}}),
		Info: types.MessageInfo{ID: id, Timestamp: time.Now(), MessageSource: types.MessageSource{
			Chat: types.NewJID("7", types.MessengerServer), Sender: types.NewJID("7", types.MessengerServer),
		}},
	}
}

func TestPlainMessagesEditsAndDeletes(t *testing.T) {
	b := testBridge(t)
	b.feed(t, thread(ann, table.ONE_TO_ONE, "inbox", 0))
	got := says(ann, "mid.1", "hello", 1000)
	got.LSVerifyContactRowExists = []*table.LSVerifyContactRowExists{{ContactId: ann, Name: "Ann"}}
	batches, _ := b.feed(t, got)
	all := eventsOf(batches)
	if len(all) != 1 || all[0]["event_id"] != "$fb/m/mid.1" || all[0]["room_id"] != "!fb/7" || all[0]["still.name"] != "Ann" || batches[0]["me"] != "@fb/42" {
		t.Fatal(batches)
	}
	batches, _ = b.feed(t, &table.LSTable{
		LSEditMessage:    []*table.LSEditMessage{{MessageID: "mid.1", Text: "hi", EditCount: 1}},
		LSUpsertReaction: []*table.LSUpsertReaction{{MessageId: "mid.1", ActorId: me, Reaction: "👍"}},
	})
	all = eventsOf(batches)
	if len(all) != 2 || all[0]["sender"] != "@fb/7" || all[1]["event_id"] != "$fb/m/mid.1/reaction/42" {
		t.Fatal(all)
	}
	batches, _ = b.feed(t, &table.LSTable{LSDeleteMessage: []*table.LSDeleteMessage{{ThreadKey: ann, MessageId: "mid.1"}}})
	all = eventsOf(batches)
	if m, _ := b.saved.message(b.ctx, "$fb/m/mid.1"); len(all) != 1 || all[0]["redacts"] != "$fb/m/mid.1" || m != nil {
		t.Fatal(all)
	}
}

func TestHistoryIsReadBackToTheLastSeenMessage(t *testing.T) {
	b := testBridge(t)
	b.feed(t, thread(ann, table.ONE_TO_ONE, "inbox", 0))
	_, asks := b.feed(t, says(ann, "mid.9", "new", 9000))
	if len(asks) != 1 || b.sync.gaps[ann].from != "mid.9" {
		t.Fatal("a chat with a gap has to ask for its history", asks)
	}
	if c, _ := b.saved.chat(b.ctx, ann); c.seen != 0 {
		t.Fatal("seen moved over a gap")
	}
	page := says(ann, "mid.5", "old", 5000)
	page.LSInsertNewMessageRange = []*table.LSInsertNewMessageRange{{ThreadKey: ann, MinTimestampMs: 5000, MaxTimestampMs: 5000, MinMessageId: "mid.5", MaxMessageId: "mid.5", HasMoreBefore: true}}
	_, asks = b.feed(t, page)
	if c, _ := b.saved.chat(b.ctx, ann); len(asks) != 0 || c.seen != 9000 || !b.sync.live[ann] {
		t.Fatal("one page is enough for a new chat", asks, c)
	}
	b.sync.restart()
	if _, asks = b.feed(t, thread(ann, table.ONE_TO_ONE, "inbox", 9000)); len(asks) != 0 {
		t.Fatal("nothing new, nothing to ask")
	}
}

func TestAnUndescribedChatWaitsForFacebook(t *testing.T) {
	b := testBridge(t)
	if all := eventsOf(heard(t, func() {
		b.hold(secret("1", "psst"))
		b.letThrough()
		b.describe(ann)
	})); len(all) != 0 {
		t.Fatal("an undescribed chat was shown", all)
	}
	rooms, err := b.saved.undescribed(b.ctx)
	if err != nil || len(rooms) != 1 || rooms[0] != ann {
		t.Fatal(rooms, err)
	}
	b.feed(t, thread(ann, table.ENCRYPTED_OVER_WA_ONE_TO_ONE, "inbox", 0))
	if all := eventsOf(heard(t, b.letThrough)); len(all) != 1 || all[0]["event_id"] != "$fb/e/7/7/1" {
		t.Fatal("a described inbox chat did not show what waited", all)
	}
}

func TestANewChatKeepsTheWayItStarted(t *testing.T) {
	b := testBridge(t)
	yes := true
	if _, err := b.ensure(b.ctx, ann, nil); err == nil {
		t.Fatal("an unknown chat was sent with no choice")
	}
	if _, err := b.ensure(b.ctx, ann, &yes); err == nil {
		t.Fatal("an offline start was treated as sent")
	}
	if known, _, _, _, err := b.saved.room(b.ctx, ann); err != nil || known {
		t.Fatal("a failed start was remembered", known, err)
	}
	if err := b.saved.setChat(b.ctx, chat{key: ann, room: ann, kind: table.ENCRYPTED_OVER_WA_ONE_TO_ONE}); err != nil {
		t.Fatal(err)
	}
	no := false
	secret, err := b.ensure(b.ctx, ann, &no)
	if err != nil || !secret {
		t.Fatal("an encrypted chat was sent as plain", secret, err)
	}
	plain := int64(8)
	if err = b.saved.setChat(b.ctx, chat{key: plain, room: plain, kind: table.ONE_TO_ONE}); err != nil {
		t.Fatal(err)
	}
	if _, err = b.ensure(b.ctx, plain, &yes); err == nil {
		t.Fatal("a plain chat was encrypted on a later send")
	}
	if _, secret, _, _, err = b.saved.room(b.ctx, plain); err != nil || secret {
		t.Fatal("the plain chat changed", secret, err)
	}
}

func TestAVoiceNoteStaysSpeech(t *testing.T) {
	file := &pipe.File{Name: "voice.ogg", Mime: "audio/ogg; codecs=opus", Voice: true, Seconds: 4, Data: []byte("OggS")}
	parts := echoOf(pipe.Request{File: file})
	raw, err := json.Marshal(parts[0].content)
	if err != nil || !strings.Contains(string(raw), "msc3245.voice") || strings.Contains(string(raw), "filename") {
		t.Fatal(string(raw), err)
	}
	up := &whatsmeow.UploadResponse{DirectPath: "/v/x", MediaKey: []byte("k"), FileSHA256: []byte("a"), FileEncSHA256: []byte("b"), ObjectID: "o"}
	msg, _, err := compose(pipe.Request{File: file}, nil, "", up)
	if err != nil {
		t.Fatal(err)
	}
	audio := msg.GetPayload().GetContent().GetAudioMessage()
	if audio == nil || !audio.GetPTT() {
		t.Fatal("a voice note was sent as a file")
	}
	heard, err := audio.Decode()
	if err != nil || heard.GetAncillary().GetSeconds() != 4 {
		t.Fatal(err)
	}
}

func TestAnEditIsTheSameEncryptedMessage(t *testing.T) {
	key := &waCommon.MessageKey{ID: proto.String("1"), FromMe: proto.Bool(true)}
	msg, _, err := compose(pipe.Request{Text: "later", Edit: &pipe.Target{ID: "$fb/e/7/42/1", Mine: true}}, key, "$fb/e/7/42/1", nil)
	if err != nil {
		t.Fatal(err)
	}
	changed := msg.GetPayload().GetContent().GetEditMessage()
	if changed.GetMessage().GetText() != "later" || changed.GetKey().GetID() != "1" || !changed.GetKey().GetFromMe() {
		t.Fatal(changed)
	}
}

func TestRequestsStayOnThePhone(t *testing.T) {
	b := testBridge(t)
	b.feed(t, thread(ann, table.ENCRYPTED_OVER_WA_ONE_TO_ONE, "pending", 0))
	if all := eventsOf(heard(t, func() { b.hold(secret("1", "psst")); b.letThrough() })); len(all) != 0 {
		t.Fatal("a request was shown", all)
	}
	// An update that does not name the folder does not accept it.
	b.feed(t, thread(ann, table.ENCRYPTED_OVER_WA_ONE_TO_ONE, "", 0))
	if all := eventsOf(heard(t, b.letThrough)); len(all) != 0 {
		t.Fatal("a request was shown", all)
	}
	if err := b.transmit(pipe.Request{Text: "x"}, ann); err == nil {
		t.Fatal("still answered a request")
	}
	b.feed(t, thread(ann, table.ENCRYPTED_OVER_WA_ONE_TO_ONE, "inbox", 0))
	if all := eventsOf(heard(t, b.letThrough)); len(all) != 1 || all[0]["event_id"] != "$fb/e/7/7/1" {
		t.Fatal("an accepted chat shows what waited", all)
	}
	if all := eventsOf(heard(t, b.letThrough)); len(all) != 0 {
		t.Fatal("shown twice", all)
	}
	// The same for a plain request: its history is asked for once it is accepted.
	b.feed(t, thread(8, table.ONE_TO_ONE, "pending", 0))
	if batches, asks := b.feed(t, says(8, "mid.2", "spam", 2000)); len(eventsOf(batches)) != 0 || len(asks) != 0 {
		t.Fatal("a request was shown", batches)
	}
	if _, asks := b.feed(t, thread(8, table.ONE_TO_ONE, "inbox", 2000)); len(asks) != 1 {
		t.Fatal("an accepted chat has no history")
	}
}

func TestOnePersonIsOneChatAndStaysEncrypted(t *testing.T) {
	b := testBridge(t)
	b.feed(t, thread(900, table.ONE_TO_ONE, "inbox", 0))
	var batches []object
	// The second time stands for a first one that still never saved.
	for range 2 {
		batches, _ = b.feed(t, &table.LSTable{LSVerifyHybridThreadExists: []*table.LSVerifyHybridThreadExists{{ThreadKey: 900, ThreadJID: ann}}})
		if len(batches) != 1 || batches[0]["moved"].(map[string]any)["!fb/900"] != "!fb/7" {
			t.Fatal(batches)
		}
	}
	batches, _ = b.feed(t, says(900, "mid.1", "old thread", 1000))
	if all := eventsOf(batches); len(all) != 1 || all[0]["room_id"] != "!fb/7" {
		t.Fatal(all)
	}
	known, secret, group, request, err := b.saved.room(b.ctx, ann)
	if !known || !secret || group || request || err != nil {
		t.Fatal("a moved chat has to be answered encrypted", known, secret, group, request, err)
	}
	// Offline, an encrypted chat refuses. It does not try the plain way.
	if err = b.transmit(pipe.Request{Text: "x"}, ann); !errors.Is(err, errOffline) {
		t.Fatal(err)
	}
	b.feed(t, thread(ann, table.ENCRYPTED_OVER_WA_ONE_TO_ONE, "inbox", 0))
	b.feed(t, thread(ann, table.ONE_TO_ONE, "inbox", 0))
	if c, _ := b.saved.chat(b.ctx, ann); !c.kind.IsWhatsApp() {
		t.Fatal("an encrypted chat became a plain one")
	}
}

func TestOnlyTheWriterChangesAnEncryptedMessage(t *testing.T) {
	b := testBridge(t)
	key := func(mine bool) *waCommon.MessageKey {
		return &waCommon.MessageKey{ID: proto.String("5"), FromMe: &mine}
	}
	revoke := func(mine bool) *events.FBMessage {
		evt := secret("6", "")
		evt.Message, _, _ = compose(pipe.Request{Delete: &pipe.Target{}}, key(mine), "", nil)
		return evt
	}
	if got, err := b.secretMessage(b.ctx, revoke(false)); len(got) != 0 || err != nil {
		t.Fatal("Ann deleted my message", got)
	}
	if got, _ := b.secretMessage(b.ctx, revoke(true)); len(got) != 1 || got[0]["redacts"] != "$fb/e/7/7/5" {
		t.Fatal("Ann could not delete their own message", got)
	}
	if got, _ := b.secretMessage(b.ctx, secret("5/../6", "x")); len(got) != 0 {
		t.Fatal("an id with a slash could pass for another message")
	}
	gone := secret("8", "soon")
	gone.FBApplication = &waMsgApplication.MessageApplication{Metadata: &waMsgApplication.MessageApplication_Metadata{
		Ephemeral: &waMsgApplication.MessageApplication_Metadata_ChatEphemeralSetting{ChatEphemeralSetting: &waMsgApplication.MessageApplication_EphemeralSetting{EphemeralExpiration: proto.Uint32(60)}},
	}}
	if got, _ := b.secretMessage(b.ctx, gone); len(got) != 1 || got[0]["still.expires_ts"].(int64)-got[0]["origin_server_ts"].(int64) != 60000 {
		t.Fatal("a disappearing message has no end", got)
	}
}

func TestAReactionNamesTheMessageWhenTheRowIsMissing(t *testing.T) {
	b := testBridge(t)
	got, err := b.about(b.ctx, pipe.Request{React: &pipe.Target{ID: "$fb/e/7/9/mid.1+2"}}, ann)
	if err != nil || got != "$fb/e/7/9/mid.1" {
		t.Fatal(got, err)
	}
	if _, err = b.about(b.ctx, pipe.Request{React: &pipe.Target{ID: "$fb/e/8/9/mid.1"}}, ann); err == nil {
		t.Fatal("a message from another chat was accepted")
	}
	got, err = b.about(b.ctx, pipe.Request{React: &pipe.Target{ID: "$fb/m/mid.9"}}, ann)
	if err != nil || got != "$fb/m/mid.9" {
		t.Fatal(got, err)
	}
}

func TestSendSaysOnlyWhatWasAsked(t *testing.T) {
	for _, line := range []string{`{"n":1,"chat":"!wa/7","text":"x"}`, `{"n":1,"chat":"!fb/x","text":"x"}`, `{"n":1,"chat":"!fb/-7","text":"x"}`, `{"n":1,"chat":"!fb/7"}`, `no`} {
		if _, _, err := parse(line); err == nil {
			t.Fatal("accepted", line)
		}
	}
	task := plainTask(pipe.Request{Text: "hi"}, ann, "mid.1")
	if task.ThreadId != ann || task.Text != "hi" || task.ReplyMetaData.ReplyMessageId != "mid.1" || task.SendType != table.TEXT {
		t.Fatal(task)
	}
	b := testBridge(t)
	chat := types.NewJID("7", types.MessengerServer)
	if b.keyOf("$fb/e/8/8/5", chat) != nil || b.keyOf("$fb/m/mid.1", chat) != nil {
		t.Fatal("a message from another chat was accepted")
	}
	key := b.keyOf("$fb/e/7/7/5", chat)
	msg, about, err := compose(pipe.Request{Text: "hi", Reply: &pipe.Target{}, Timer: 60}, key, "$fb/e/7/7/5", nil)
	if err != nil || msg.GetPayload().GetContent().GetMessageText().GetText() != "hi" || about.GetQuotedMessage().GetParticipant() != "7@msgr" ||
		about.GetQuotedMessage().GetStanzaID() != "5" || about.GetChatEphemeralSetting().GetEphemeralExpiration() != 60 {
		t.Fatal(msg, about, err)
	}
	photo := pipe.Request{Text: "look", File: &pipe.File{Image: true, Mime: "image/jpeg", W: 800, H: 600, Data: []byte("x")}}
	msg, _, err = compose(photo, nil, "", &whatsmeow.UploadResponse{DirectPath: "/v/x", MediaKey: []byte("k"), FileEncSHA256: []byte("e"), ObjectID: "o"})
	if err != nil {
		t.Fatal(err)
	}
	image, err := msg.GetPayload().GetContent().GetImageMessage().Decode()
	thumb := image.GetIntegral().GetTransport().GetAncillary().GetThumbnail()
	if err != nil || thumb.GetThumbnailWidth() != 400 || thumb.GetThumbnailHeight() != 300 {
		t.Fatal(image, err)
	}
}

func TestDeviceIsRegisteredOnlyWhileLinking(t *testing.T) {
	b := testBridge(t)
	// A nil client panics or fails if anything tries to register with it.
	if _, err := b.device(&messagix.Client{}, me); !errors.Is(explain(err), errUnlinked) {
		t.Fatal("a missing key has to be linked again", err)
	}
	device := b.container.NewDevice()
	device.ID = &types.JID{User: strconv.Itoa(me), Device: 3, Server: types.MessengerServer}
	device.Account = &waAdv.ADVSignedDeviceIdentity{Details: []byte{}, AccountSignature: make([]byte, 64), AccountSignatureKey: make([]byte, 32), DeviceSignature: make([]byte, 64)}
	if err := device.Save(b.ctx); err != nil {
		t.Fatal(err)
	}
	b.linking = true
	if ready, err := b.device(&messagix.Client{}, me); err != nil || !ready {
		t.Fatal("a key that exists was registered again", err)
	}
	if !errors.Is(explain(httpclient.ErrTokenInvalidatedRedirect), errUnlinked) || explain(context.DeadlineExceeded) != nil || explain(nil) != nil {
		t.Fatal("only a refusal stops the bridge")
	}
}

func TestStickersCanBeFetched(t *testing.T) {
	parts := plainParts(&table.WrappedMessage{LSInsertMessage: &table.LSInsertMessage{}, Stickers: []*table.LSInsertStickerAttachment{
		{ImageUrl: "still", PlayableUrl: "moving", PlayableUrlMimeType: "image/webp"},
		{ImageUrl: "still", PlayableUrl: "film", PlayableUrlMimeType: "video/mp4"},
		{PreviewUrl: "small"},
	}})
	for n, want := range []string{"moving", "still", "small"} {
		if !parts[n].sticker || parts[n].file.url != want {
			t.Fatalf("sticker %d is %+v, not %s", n, parts[n], want)
		}
	}
	sticker := &waConsumerApplication.ConsumerApplication_StickerMessage{}
	if err := sticker.Set(&waMediaTransport.StickerTransport{Integral: &waMediaTransport.StickerTransport_Integral{
		Transport: &waMediaTransport.WAMediaTransport{Integral: &waMediaTransport.WAMediaTransport_Integral{
			MediaKey: []byte("key"), FileEncSHA256: []byte("sum"), DirectPath: proto.String("/path"),
		}},
	}}); err != nil {
		t.Fatal(err)
	}
	content := &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_StickerMessage{StickerMessage: sticker}}
	locked := (&bridge{}).consumer(content)
	if len(locked) != 1 || !locked[0].sticker || len(locked[0].file.media) == 0 || locked[0].content["msgtype"] != nil {
		t.Fatalf("an encrypted sticker is %+v", locked)
	}
}

func TestReceiptsComeOnlyFromOtherPeople(t *testing.T) {
	b := testBridge(t)
	b.feed(t, thread(ann, table.ONE_TO_ONE, "inbox", 0))
	b.feed(t, thread(8, table.ONE_TO_ONE, "pending", 0))
	pipe.Heard()
	b.feed(t, &table.LSTable{
		LSUpdateReadReceipt:     []*table.LSUpdateReadReceipt{{ThreadKey: ann, ContactId: ann, ReadWatermarkTimestampMs: 5, ReadActionTimestampMs: 6}, {ThreadKey: ann, ContactId: b.own(), ReadWatermarkTimestampMs: 5}, {ThreadKey: 8, ContactId: 8, ReadWatermarkTimestampMs: 5}},
		LSUpdateDeliveryReceipt: []*table.LSUpdateDeliveryReceipt{{ThreadKey: ann, ContactId: ann, DeliveredWatermarkTimestampMs: 4}},
	})
	got := pipe.Heard()
	if len(got) != 2 || got[0].Seen || got[0].Upto != 4 || !got[1].Seen || got[1].Upto != 5 || got[1].At != 6 || !got[1].Direct || got[1].Room != roomID(ann) {
		t.Fatal(got)
	}
	evt := &events.Receipt{MessageIDs: []string{"1", "no/slash"}, Type: types.ReceiptTypeRead,
		MessageSource: types.MessageSource{Chat: types.NewJID("7", types.MessengerServer), Sender: types.NewJID("7", types.MessengerServer)}}
	b.handleSecret(b.round, evt)
	if got = pipe.Heard(); len(got) != 1 || len(got[0].IDs) != 1 || got[0].IDs[0] != secretID(7, b.own(), "1") {
		t.Fatal(got)
	}
	evt.IsFromMe = true
	b.handleSecret(b.round, evt)
	if len(pipe.Heard()) != 0 {
		t.Fatal("your own phone read something")
	}
}

func TestSharedThingsAreShown(t *testing.T) {
	post := func(x *table.LSInsertXmaAttachment, cta *table.LSInsertAttachmentCta) []part {
		return plainParts(&table.WrappedMessage{LSInsertMessage: &table.LSInsertMessage{Text: "look"}, XMAAttachments: []*table.WrappedXMA{{LSInsertXmaAttachment: x, CTA: cta}}})
	}
	const picture = "https://x.fbcdn.net/p"
	for name, c := range map[string]struct {
		parts     []part
		kind, url string
	}{
		"post":      {post(&table.LSInsertXmaAttachment{TitleText: "cats", PreviewUrl: picture}, nil), "m.image", picture},
		"video":     {post(&table.LSInsertXmaAttachment{TitleText: "cats", PreviewUrl: picture, PlayableUrl: picture + "v", PlayableUrlMimeType: "video/mp4"}, nil), "m.video", picture + "v"},
		"elsewhere": {post(&table.LSInsertXmaAttachment{TitleText: "cats", PreviewUrl: "https://a.example/p"}, nil), "m.text", ""},
		"website":   {post(&table.LSInsertXmaAttachment{TitleText: "cats", PreviewUrl: picture}, &table.LSInsertAttachmentCta{Type_: "xma_web_url", ActionUrl: "https://l.facebook.com/l.php?u=https%3A%2F%2Fa.example"}), "m.text", ""},
		"story":     {post(&table.LSInsertXmaAttachment{TitleText: "cats", PreviewUrl: picture, ActionUrl: "https://www.facebook.com/stories/1"}, nil), "m.text", ""},
		"place":     {post(&table.LSInsertXmaAttachment{TitleText: "cats"}, &table.LSInsertAttachmentCta{Type_: "xma_live_location_sharing", NativeUrl: "51.5,-0.07"}), "m.location", ""},
	} {
		if len(c.parts) != 1 || c.parts[0].content["msgtype"] != c.kind || c.parts[0].file.url != c.url || !strings.HasPrefix(c.parts[0].content["body"].(string), "look\ncats") {
			t.Errorf("%s is %+v", name, c.parts)
		}
	}
	file := plainParts(&table.WrappedMessage{LSInsertMessage: &table.LSInsertMessage{}, BlobAttachments: []*table.LSInsertBlobAttachment{
		{AttachmentType: table.AttachmentTypeFile, Filename: "a.jpg", AttachmentMimeType: "image/jpeg", PlayableUrl: "u"},
	}})
	if len(file) != 1 || file[0].content["msgtype"] != "m.image" || file[0].content["filename"] != "a.jpg" {
		t.Errorf("a photo sent as a file is %+v", file)
	}

	sealed := func(x *waArmadilloXMA.ExtendedContentMessage) part {
		raw, err := armadilloutil.Marshal(&waMediaTransport.ImageTransport{Integral: &waMediaTransport.ImageTransport_Integral{Transport: &waMediaTransport.WAMediaTransport{
			Integral: &waMediaTransport.WAMediaTransport_Integral{MediaKey: []byte("key"), FileEncSHA256: []byte("sum"), DirectPath: proto.String("/path")},
		}}}, 2)
		if err != nil {
			t.Fatal(err)
		}
		x.TitleText, x.Previews = proto.String("cats"), []*waCommon.SubProtocol{raw}
		return (&bridge{}).armadillo(&waArmadilloApplication.Armadillo_Content{Content: &waArmadilloApplication.Armadillo_Content_ExtendedContentMessage{ExtendedContentMessage: x}})[0]
	}
	if p := sealed(&waArmadilloXMA.ExtendedContentMessage{TargetType: waArmadilloXMA.ExtendedContentMessage_FB_FEED_SHARE.Enum()}); p.content["msgtype"] != "m.image" || len(p.file.media) == 0 || p.content["body"] != "cats" {
		t.Errorf("an encrypted post is %+v", p)
	}
	for _, kind := range []waArmadilloXMA.ExtendedContentMessage_ExtendedContentType{
		waArmadilloXMA.ExtendedContentMessage_FB_STORY_SHARE, waArmadilloXMA.ExtendedContentMessage_FB_QUICKSNAP_REPLY,
		waArmadilloXMA.ExtendedContentMessage_MSG_NOTE_REPLY, waArmadilloXMA.ExtendedContentMessage_MSG_NOTE_MENTION, waArmadilloXMA.ExtendedContentMessage_MSG_STATUS_REPLY,
	} {
		if p := sealed(&waArmadilloXMA.ExtendedContentMessage{TargetType: kind.Enum()}); p.content["msgtype"] != "m.text" || len(p.file.media) > 0 {
			t.Errorf("a picture that goes away was kept: %+v", p)
		}
	}
	if p := sealed(&waArmadilloXMA.ExtendedContentMessage{Ctas: []*waArmadilloXMA.ExtendedContentMessage_CTA{{NativeURL: proto.String("messenger://location_share?lat=51.5&long=-0.07")}}}); p.content["geo_uri"] != "geo:51.500000,-0.070000" {
		t.Errorf("an encrypted place is %+v", p)
	}
}

func TestARefusedRegistrationSaysWhy(t *testing.T) {
	if got := secretRefusal(fmt.Errorf("failed to fetch ICDC metadata: %w", messagix.ErrICDCUnauthorized)); !strings.Contains(got, "link it again") {
		t.Error(got)
	}
	if got := secretRefusal(errors.New("failed to register: unexpected status code 429")); !strings.Contains(got, "status code 429") {
		t.Error(got)
	}
}

func TestPlainChatsStayLiveWhenEncryptedChatsAreOff(t *testing.T) {
	b := testBridge(t)
	var told []object
	emit = func(o object) { told = append(told, o) }
	t.Cleanup(func() { emit = pipe.Emit })
	b.up(&b.plainUp, true)
	if b.online || len(told) != 0 {
		t.Fatal("still is live before the encrypted side is", told)
	}
	refused := fmt.Errorf("%w: %w", errNoSecret, errors.New("failed to register: unexpected status code 404"))
	b.secretDown(refused)
	b.secretDown(refused)
	if !b.online {
		t.Fatal("plain chats are up, so still is live")
	}
	notices := 0
	for _, o := range told {
		if o["type"] == "notice" {
			notices++
			if text := o["text"].(string); !strings.Contains(text, "status code 404") || !strings.Contains(text, "Plain Messenger chats still work") {
				t.Error(text)
			}
		}
	}
	if notices != 1 {
		t.Fatal("the same reason is said once", told)
	}
	if err := b.secretOffline(); err == nil || !strings.Contains(err.Error(), "encrypted chats are off") {
		t.Fatal(err)
	}
	b.secretUpAgain()
	if last := told[len(told)-1]; last["type"] != "notice" || !strings.Contains(last["text"].(string), "work again") {
		t.Fatal(last)
	}
	if b.secretOffline() != errOffline {
		t.Fatal("with encrypted chats on, a missing connection is just offline")
	}
}

func TestOnlyARefusedLinkingMayRegisterLater(t *testing.T) {
	b := testBridge(t)
	if on, err := b.saved.unregistered(b.ctx); on || err != nil {
		t.Fatal(on, err)
	}
	if err := b.saved.setUnregistered(b.ctx, true); err != nil {
		t.Fatal(err)
	}
	if on, _ := b.saved.unregistered(b.ctx); !on {
		t.Fatal("the refusal was not kept")
	}
	if err := b.saved.forgetAll(b.ctx); err != nil {
		t.Fatal(err)
	}
	if on, _ := b.saved.unregistered(b.ctx); on {
		t.Fatal("unlinking keeps a refusal")
	}
	// After a 401 nothing registers again until the person links again. The empty client
	// panics if anything tries.
	if err := b.saved.setUnauthorized(b.ctx, true); err != nil {
		t.Fatal(err)
	}
	if ready, err := b.device(&messagix.Client{}, me); ready || !errors.Is(err, messagix.ErrICDCUnauthorized) {
		t.Fatal("a sign-in Facebook did not trust was registered again", ready, err)
	}
	if err := b.saved.forgetAll(b.ctx); err != nil {
		t.Fatal(err)
	}
	if on, _ := b.saved.unauthorized(b.ctx); on {
		t.Fatal("unlinking keeps the 401")
	}
	// With no refusal kept, a missing key still means linking again.
	if _, err := b.device(&messagix.Client{}, me); !errors.Is(explain(err), errUnlinked) {
		t.Fatal(err)
	}
}
