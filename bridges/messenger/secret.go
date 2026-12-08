package main

import (
	"context"
	"encoding/base64"
	"fmt"
	"regexp"
	"strconv"
	"strings"
	"time"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/armadilloutil"
	"go.mau.fi/whatsmeow/proto/waArmadilloApplication"
	"go.mau.fi/whatsmeow/proto/waArmadilloXMA"
	"go.mau.fi/whatsmeow/proto/waCommon"
	"go.mau.fi/whatsmeow/proto/waConsumerApplication"
	"go.mau.fi/whatsmeow/proto/waMediaTransport"
	"go.mau.fi/whatsmeow/proto/waMsgApplication"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"
	"still/meta"
	"still/pipe"
)

const (
	// The largest photo fetched only to make its preview.
	maxPreview = 4 * 1024 * 1024
)

// The sender picks a message's id, so only plain ones are let in.
var cleanID = regexp.MustCompile(`^[A-Za-z0-9._=-]{1,128}$`)

// secretID includes the sender, so nobody can reuse the id of someone else's message.
func secretID(room, sender int64, id string) string {
	return fmt.Sprintf("$fb/e/%d/%d/%s", room, sender, id)
}

// hold saves an encrypted message. One from a message request waits in the
// bridge until the person accepts the chat on their phone.
func (b *bridge) hold(evt *events.FBMessage) bool {
	found, err := b.secretMessage(b.ctx, evt)
	if err != nil {
		fail(errFile)
	}
	if len(found) == 0 {
		return true
	}
	room := int64(evt.Info.Chat.UserInt())
	var ask bool
	b.release.Lock()
	known, _, _, request, err := b.saved.room(b.ctx, room)
	if err == nil && !evt.Info.IsFromMe && (!known || request) {
		err = b.saved.hold(b.ctx, room, found)
		found = nil
		ask = !known
	}
	b.release.Unlock()
	if err != nil {
		fail(errFile)
	}
	if ask {
		b.noteUnknown(room)
	}
	b.deliver(found, nil, nil)
	return true
}

// secretReceipt is what someone else's device says about encrypted messages of yours.
func (b *bridge) secretReceipt(evt *events.Receipt) {
	room, person := int64(evt.Chat.UserInt()), int64(evt.Sender.UserInt())
	seen := evt.Type == types.ReceiptTypeRead || evt.Type == types.ReceiptTypePlayed
	if evt.IsFromMe || room == 0 || person == 0 || person == b.own() || (!seen && evt.Type != types.ReceiptTypeDelivered) {
		return
	}
	r := pipe.Receipt{
		Room: roomID(room), Person: userID(person), Seen: seen, At: evt.Timestamp.UnixMilli(),
		Direct: evt.Chat.Server == types.MessengerServer,
	}
	for _, id := range evt.MessageIDs {
		if cleanID.MatchString(id) {
			r.IDs = append(r.IDs, secretID(room, b.own(), id))
		}
	}
	if len(r.IDs) > 0 {
		pipe.Hear(r)
	}
}

// letThrough delivers what no longer has to wait.
func (b *bridge) letThrough() {
	b.release.Lock()
	defer b.release.Unlock()
	for {
		_, found, err := b.saved.ready(b.ctx)
		if err != nil {
			fail(errFile)
		}
		if len(found) == 0 {
			return
		}
		var held []int64
		for _, event := range found {
			held = append(held, event["held"].(int64))
			delete(event, "held")
		}
		b.deliver(found, nil, nil)
		for _, n := range held {
			if b.saved.do(b.ctx, "DELETE FROM held WHERE n = ?", n) != nil {
				fail(errFile)
			}
		}
	}
}

// targetOf is the message a reaction, edit, or delete is about, and who wrote it.
func (b *bridge) targetOf(info types.MessageInfo, key *waCommon.MessageKey) (string, int64) {
	room, writer := int64(info.Chat.UserInt()), int64(info.Sender.UserInt())
	if !key.GetFromMe() {
		if key.GetParticipant() != "" {
			who, err := types.ParseJID(key.GetParticipant())
			if err != nil {
				return "", 0
			}
			writer = int64(who.UserInt())
		} else if info.Chat.Server != types.MessengerServer {
			return "", 0
		} else if writer == b.own() {
			writer = room
		} else {
			writer = b.own()
		}
	}
	if !cleanID.MatchString(key.GetID()) {
		return "", 0
	}
	return secretID(room, writer, key.GetID()), writer
}

func (b *bridge) secretMessage(ctx context.Context, evt *events.FBMessage) ([]object, error) {
	info := evt.Info
	if (info.Chat.Server != types.MessengerServer && info.Chat.Server != types.GroupServer) || !cleanID.MatchString(info.ID) {
		return nil, nil
	}
	room, sender, sent := int64(info.Chat.UserInt()), int64(info.Sender.UserInt()), info.Timestamp.UnixMilli()
	if room == 0 || sender == 0 {
		return nil, nil
	}
	var parts []part
	about := evt.FBApplication.GetMetadata()
	switch m := evt.Message.(type) {
	case *waConsumerApplication.ConsumerApplication:
		content := m.GetPayload().GetContent()
		if r := content.GetReactionMessage(); r != nil {
			target, _ := b.targetOf(info, r.GetKey())
			if target == "" {
				return nil, nil
			}
			event, err := b.reaction(ctx, room, target, sender, sent, r.GetText())
			return []object{event}, err
		}
		if e := content.GetEditMessage(); e != nil {
			// Only the writer can edit.
			target, writer := b.targetOf(info, e.GetKey())
			if target == "" || writer != sender {
				return nil, nil
			}
			return []object{edit(room, target, sender, sent, e.GetTimestampMS(), e.GetMessage().GetText())}, nil
		}
		if r := m.GetPayload().GetApplicationData().GetRevoke(); r != nil {
			target, writer := b.targetOf(info, r.GetKey())
			if target == "" || writer != sender {
				return nil, nil
			}
			return []object{deletion(room, target, sender)}, b.saved.forget(ctx, target)
		}
		if content == nil {
			return nil, nil
		}
		parts = b.consumer(content)
	case *waArmadilloApplication.Armadillo:
		if m.GetPayload().GetContent() == nil {
			return nil, nil
		}
		parts = b.armadillo(m.GetPayload().GetContent())
	default:
		return nil, nil
	}
	h := header{id: secretID(room, sender, info.ID), room: room, sender: sender, sent: sent}
	if quoted := about.GetQuotedMessage(); cleanID.MatchString(quoted.GetStanzaID()) {
		if who, err := types.ParseJID(quoted.GetParticipant()); err == nil && who.UserInt() != 0 {
			h.reply = secretID(room, int64(who.UserInt()), quoted.GetStanzaID())
		}
	}
	if timer := about.GetChatEphemeralSetting(); timer != nil {
		seconds := int64(timer.GetEphemeralExpiration())
		if timer.GetEphemeralityType() == waMsgApplication.MessageApplication_EphemeralSetting_SEEN_ONCE {
			seconds = 5 * 60
		}
		if seconds > 0 {
			// Some timers start when a message is read. Starting at once is never too late.
			h.expires = sent + seconds*1000
		}
	}
	return b.message(ctx, h, parts)
}

// locked is an encrypted attachment. Its key stays in the bridge's own file.
func (b *bridge) locked(msgtype, name string, kind whatsmeow.MediaType, t *waMediaTransport.WAMediaTransport) part {
	// Only what a download needs.
	in := t.GetIntegral()
	key, err := proto.Marshal(&waMediaTransport.WAMediaTransport_Integral{
		FileSHA256: in.GetFileSHA256(), MediaKey: in.GetMediaKey(), FileEncSHA256: in.GetFileEncSHA256(), DirectPath: in.DirectPath,
	})
	f := file{kind: kind, media: key}
	if err != nil || len(in.GetMediaKey()) == 0 || len(in.GetFileEncSHA256()) == 0 {
		f = file{}
	}
	p := media(msgtype, name, f)
	if mime := t.GetAncillary().GetMimetype(); mime != "" {
		p.content["info"].(object)["mimetype"] = mime
	}
	thumb := t.GetAncillary().GetThumbnail()
	p.preview = func(ctx context.Context) []byte {
		if small := thumb.GetJPEGThumbnail(); len(small) > 0 {
			return meta.Shrink(small)
		}
		from := in
		if d := thumb.GetDownloadableThumbnail(); d.GetDirectPath() != "" {
			from = &waMediaTransport.WAMediaTransport_Integral{
				FileSHA256: d.GetFileSHA256(), MediaKey: d.GetMediaKey(), FileEncSHA256: d.GetFileEncSHA256(), DirectPath: d.DirectPath,
			}
		} else if msgtype != "m.image" || f.media == nil || t.GetAncillary().GetFileLength() > maxPreview {
			return nil
		}
		_, client := b.clients()
		if client == nil {
			return nil
		}
		ctx, cancel := context.WithTimeout(context.WithValue(ctx, pipe.Limited{}, true), 15*time.Second)
		defer cancel()
		data, err := client.DownloadFB(ctx, from, whatsmeow.MediaImage)
		if err != nil {
			return nil
		}
		return meta.Shrink(data)
	}
	return p
}

func caption(p part, words string) []part {
	if words != "" {
		p.content["body"] = words
	}
	return []part{p}
}

var (
	broken = notice("something still cannot open, open it on your phone")
	other  = notice("something still cannot show, open it on your phone")
)

func (b *bridge) consumer(c *waConsumerApplication.ConsumerApplication_Content) []part {
	switch {
	case c.GetMessageText() != nil:
		return []part{{content: text(c.GetMessageText().GetText())}}
	case c.GetExtendedTextMessage() != nil:
		return []part{{content: text(c.GetExtendedTextMessage().GetText().GetText())}}
	case c.GetViewOnceMessage() != nil:
		return viewOnce(c.GetViewOnceMessage().GetVideoMessage() != nil)
	case c.GetImageMessage() != nil:
		if t, err := c.GetImageMessage().Decode(); err == nil {
			return caption(b.locked("m.image", "photo", whatsmeow.MediaImage, t.GetIntegral().GetTransport()), c.GetImageMessage().GetCaption().GetText())
		}
		return broken
	case c.GetVideoMessage() != nil:
		t, err := c.GetVideoMessage().Decode()
		if err != nil {
			return broken
		}
		video := b.locked("m.video", "video", whatsmeow.MediaVideo, t.GetIntegral().GetTransport())
		if t.GetAncillary().GetGifPlayback() {
			video.content["fi.mau.gif"] = true
		}
		video.content["info"].(object)["duration"] = uint64(t.GetAncillary().GetSeconds()) * 1000
		return caption(video, c.GetVideoMessage().GetCaption().GetText())
	case c.GetAudioMessage() != nil:
		t, err := c.GetAudioMessage().Decode()
		if err != nil {
			return broken
		}
		voice := b.locked("m.audio", "audio", whatsmeow.MediaAudio, t.GetIntegral().GetTransport())
		voice.preview = nil
		voice.content["org.matrix.msc3245.voice"] = object{}
		voice.content["info"].(object)["duration"] = uint64(t.GetAncillary().GetSeconds()) * 1000
		delete(voice.content, "filename")
		return []part{voice}
	case c.GetDocumentMessage() != nil:
		t, err := c.GetDocumentMessage().Decode()
		if err != nil {
			return broken
		}
		name := c.GetDocumentMessage().GetFileName()
		if name == "" {
			name = "document"
		}
		sent := t.GetIntegral().GetTransport()
		document := b.locked(pipe.FileKind(sent.GetAncillary().GetMimetype()), name, whatsmeow.MediaDocument, sent)
		document.preview = nil
		return []part{document}
	case c.GetStickerMessage() != nil:
		t, err := c.GetStickerMessage().Decode()
		if err != nil {
			return broken
		}
		// Stickers are locked the way photos are.
		sticker := b.locked("m.image", "sticker", whatsmeow.MediaImage, t.GetIntegral().GetTransport())
		sticker.sticker, sticker.preview = true, nil
		delete(sticker.content, "msgtype")
		delete(sticker.content, "filename")
		return []part{sticker}
	case c.GetLocationMessage() != nil:
		place := c.GetLocationMessage().GetLocation()
		name := join([]string{place.GetName(), c.GetLocationMessage().GetAddress()})
		if name == "" {
			name = "location"
		}
		return spot(place, name)
	case c.GetLiveLocationMessage() != nil:
		live := c.GetLiveLocationMessage()
		return spot(live.GetLocation(), join([]string{"live location, where it started", live.GetCaption().GetText()}))
	case c.GetContactMessage() != nil:
		return []part{{content: text(contact(c.GetContactMessage()))}}
	case c.GetContactsArrayMessage() != nil:
		var cards []string
		for _, card := range c.GetContactsArrayMessage().GetContacts() {
			cards = append(cards, contact(card))
		}
		if len(cards) > 0 {
			return []part{{content: text(strings.Join(cards, "\n"))}}
		}
	case c.GetPollCreationMessage() != nil:
		poll := c.GetPollCreationMessage()
		lines := []string{"poll: " + poll.GetName()}
		for _, option := range poll.GetOptions() {
			lines = append(lines, "- "+option.GetOptionName())
		}
		return []part{{content: text(strings.Join(append(lines, "vote on your phone"), "\n"))}}
	case c.GetGroupInviteMessage() != nil:
		return notice("invite to a group, join on your phone")
	}
	return other
}

func spot(at *waConsumerApplication.ConsumerApplication_Location, words string) []part {
	content := object{"msgtype": "m.location", "body": words}
	if geo := pipe.Geo(at.GetDegreesLatitude(), at.GetDegreesLongitude()); geo != "" {
		content["geo_uri"] = geo
	}
	return []part{{content: content}}
}

func contact(m *waConsumerApplication.ConsumerApplication_ContactMessage) string {
	card, err := m.Decode()
	if err != nil {
		return "contact, open it on your phone"
	}
	return pipe.Contact(card.GetAncillary().GetDisplayName(), card.GetIntegral().GetVcard())
}

// What goes away after a day or sooner.
var fleeting = regexp.MustCompile("STORY|QUICKSNAP|NOTE_|STATUS")

// cover is the picture of a shared post, or nil. Links to websites stay words,
// and so does anything that goes away, such as a story.
func (b *bridge) cover(x *waArmadilloXMA.ExtendedContentMessage) *part {
	if x.GetTargetExpiringAtSec() != 0 || fleeting.MatchString(x.GetTargetType().String()) || x.GetTargetType() == waArmadilloXMA.ExtendedContentMessage_MSG_EXTERNAL_LINK_SHARE {
		return nil
	}
	for _, cta := range x.GetCtas() {
		if meta.Story(cta.GetNativeURL()) || meta.Story(meta.Link(cta.GetActionURL())) {
			return nil
		}
	}
	for _, raw := range x.GetPreviews() {
		image, err := armadilloutil.Unmarshal(&waMediaTransport.ImageTransport{}, raw, 2)
		if err != nil || image.GetIntegral().GetTransport().GetIntegral().GetDirectPath() == "" {
			continue
		}
		p := b.locked("m.image", "post", whatsmeow.MediaImage, image.GetIntegral().GetTransport())
		return &p
	}
	return nil
}

func (b *bridge) armadillo(c *waArmadilloApplication.Armadillo_Content) []part {
	raven := c.GetRavenMessage()
	if raven == nil {
		raven = c.GetRavenMessageMsgr()
	}
	switch {
	case raven != nil:
		video := raven.GetVideoMessage() != nil
		if raven.GetEphemeralType() != waArmadilloApplication.Armadillo_Content_RavenMessage_KEEP_IN_CHAT {
			return viewOnce(video)
		}
		if video {
			if t, err := raven.DecodeVideoMessage(); err == nil {
				return []part{b.locked("m.video", "video", whatsmeow.MediaVideo, t.GetIntegral().GetTransport())}
			}
		} else if t, err := raven.DecodeImageMessage(); err == nil {
			return []part{b.locked("m.image", "photo", whatsmeow.MediaImage, t.GetIntegral().GetTransport())}
		}
		return broken
	case c.GetImageGalleryMessage() != nil:
		images, err := c.GetImageGalleryMessage().Decode()
		if err != nil || len(images) == 0 {
			return broken
		}
		var parts []part
		for _, t := range images {
			parts = append(parts, b.locked("m.image", "photo", whatsmeow.MediaImage, t.GetIntegral().GetTransport()))
		}
		return parts
	case c.GetBumpExistingMessage() != nil:
		return notice("bumped a message")
	case c.GetExtendedContentMessage() != nil:
		// A shared link, post, or place.
		x := c.GetExtendedContentMessage()
		lines := []string{x.GetMessageText(), x.GetTitleText(), x.GetSubtitleText()}
		for _, cta := range x.GetCtas() {
			lines = append(lines, meta.Link(cta.GetNativeURL()), meta.Link(cta.GetActionURL()))
		}
		words := join(lines)
		for _, cta := range x.GetCtas() {
			for _, link := range []string{cta.GetNativeURL(), cta.GetActionURL()} {
				if at := meta.Spot(link); at != "" {
					return []part{{content: object{"msgtype": "m.location", "body": words, "geo_uri": at}}}
				}
			}
		}
		if cover := b.cover(x); cover != nil {
			return caption(*cover, words)
		}
		if words != "" {
			return []part{{content: text(words)}}
		}
	}
	return other
}

// fetch answers one request from still. kind is photo or file, and only labels the answer.
func (b *bridge) fetch(kind, id string) {
	reply := object{"type": kind, "id": id}
	var link, secret string
	var key, data []byte
	_, err := b.saved.one(b.ctx, []any{&link, &secret, &key}, "SELECT url, kind, media FROM messages WHERE event_id = ? AND (expires = 0 OR expires > ?)",
		id, time.Now().UnixMilli())
	switch {
	case err != nil:
	case len(key) > 0:
		data, err = b.unlock(whatsmeow.MediaType(secret), key)
	case link != "":
		data, err = meta.Get(b.ctx, link)
	default:
		reply["error"] = "still has no copy of this. Open it on your phone"
		emit(reply)
		return
	}
	if err != nil {
		reply["error"] = meta.WhyNot(err)
	} else {
		reply["data"] = base64.StdEncoding.EncodeToString(data)
	}
	emit(reply)
}

func (b *bridge) unlock(kind whatsmeow.MediaType, key []byte) ([]byte, error) {
	from := &waMediaTransport.WAMediaTransport_Integral{}
	if err := proto.Unmarshal(key, from); err != nil {
		return nil, err
	}
	_, client := b.clients()
	if client == nil {
		return nil, whatsmeow.ErrNotConnected
	}
	ctx, cancel := context.WithTimeout(context.WithValue(b.ctx, pipe.Limited{}, true), time.Minute)
	defer cancel()
	return client.DownloadFB(ctx, from, kind)
}

// keyOf names a message in an encrypted chat, from the id the bridge gave it.
func (b *bridge) keyOf(id string, chat types.JID) *waCommon.MessageKey {
	bits := strings.Split(strings.TrimPrefix(id, "$fb/e/"), "/")
	if !strings.HasPrefix(id, "$fb/e/") || len(bits) != 3 || bits[0] != chat.User {
		return nil
	}
	sender := types.NewJID(bits[1], types.MessengerServer)
	key := &waCommon.MessageKey{RemoteJID: proto.String(chat.String()), ID: proto.String(bits[2])}
	if bits[1] == strconv.FormatInt(b.own(), 10) {
		key.FromMe = proto.Bool(true)
	}
	if chat.Server == types.GroupServer {
		key.Participant = proto.String(sender.String())
	}
	return key
}
