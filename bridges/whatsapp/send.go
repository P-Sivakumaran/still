package main

import (
	"context"
	"errors"
	"strings"
	"time"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waCommon"
	"go.mau.fi/whatsmeow/proto/waE2E"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"
	"still/pipe"
)

type request = pipe.Request

func keyOf(t *pipe.Target, chat, sender types.JID) *waCommon.MessageKey {
	sender = sender.ToNonAD()
	key := &waCommon.MessageKey{FromMe: proto.Bool(t.Mine), ID: proto.String(t.Message()), RemoteJID: proto.String(chat.ToNonAD().String())}
	// A group names the other person. A direct chat uses FromMe instead.
	if !t.Mine && !sender.IsEmpty() && chat.Server != types.DefaultUserServer && chat.Server != types.HiddenUserServer && chat.Server != types.HostedServer && chat.Server != types.BotServer {
		key.Participant = proto.String(sender.String())
	}
	return key
}

// reactionChat is where WhatsApp keeps a direct chat. Sending still starts
// from the phone number; the reaction has to name the hidden id.
func reactionChat(chat, hidden types.JID) types.JID {
	if chat.Server == types.DefaultUserServer && !hidden.IsEmpty() {
		return hidden.ToNonAD()
	}
	return chat.ToNonAD()
}

// samePerson is true when sender is this account, by either of its ids.
func samePerson(sender, own, hidden types.JID, claimed bool) bool {
	sender, own, hidden = sender.ToNonAD(), own.ToNonAD(), hidden.ToNonAD()
	if sender.IsEmpty() || own.IsEmpty() {
		return claimed
	}
	return sender.User == own.User || (hidden.User != "" && sender.User == hidden.User)
}

// parse refuses anything that is not one clear message to one chat.
func parse(line string) (request, types.JID, error) {
	r, err := pipe.Parse(line)
	if err != nil {
		return r, types.EmptyJID, err
	}
	chat, err := types.ParseJID(strings.TrimPrefix(r.Chat, "!wa/"))
	if chat.Server == types.LegacyUserServer {
		chat.Server = types.DefaultUserServer
	}
	if err != nil || !strings.HasPrefix(r.Chat, "!wa/") || chat.User == "" || !conversation(chat) {
		return r, chat, errors.New("still cannot write to this chat")
	}
	return r, chat, nil
}

// conversation is a person or a group. Status posts, lists, and channels are not.
func conversation(chat types.JID) bool {
	switch chat.Server {
	case types.DefaultUserServer, types.HiddenUserServer, types.GroupServer,
		types.HostedServer, types.HostedLIDServer, types.InteropServer, types.BotServer:
		return true
	default:
		return false
	}
}

// compose builds the WhatsApp message. sender is who wrote the message it refers to.
func compose(r request, chat, sender types.JID, up whatsmeow.UploadResponse) *waE2E.Message {
	if r.React != nil {
		return &waE2E.Message{ReactionMessage: &waE2E.ReactionMessage{
			Key: keyOf(r.React, chat, sender), Text: proto.String(r.Emoji), SenderTimestampMS: proto.Int64(time.Now().UnixMilli()),
		}}
	}
	if r.Delete != nil {
		return &waE2E.Message{ProtocolMessage: &waE2E.ProtocolMessage{Type: waE2E.ProtocolMessage_REVOKE.Enum(), Key: keyOf(r.Delete, chat, sender)}}
	}
	if r.Edit != nil {
		return &waE2E.Message{ProtocolMessage: &waE2E.ProtocolMessage{
			Type: waE2E.ProtocolMessage_MESSAGE_EDIT.Enum(), Key: keyOf(r.Edit, chat, sender), TimestampMS: proto.Int64(time.Now().UnixMilli()),
			EditedMessage: &waE2E.Message{Conversation: proto.String(r.Text)},
		}}
	}
	var about *waE2E.ContextInfo
	if r.Reply != nil || r.Timer > 0 {
		about = &waE2E.ContextInfo{}
	}
	if r.Timer > 0 {
		about.Expiration = proto.Uint32(r.Timer)
	}
	if r.Reply != nil {
		about.StanzaID = proto.String(r.Reply.Message())
		about.Participant = proto.String(sender.String())
		about.QuotedMessage = &waE2E.Message{Conversation: proto.String(r.Reply.Text)}
	}
	var caption *string
	if r.Text != "" {
		caption = &r.Text
	}
	switch {
	case r.File != nil && r.File.Voice:
		return &waE2E.Message{AudioMessage: &waE2E.AudioMessage{
			Mimetype: &r.File.Mime, Seconds: proto.Uint32(r.File.Seconds), PTT: proto.Bool(true), ContextInfo: about,
			URL: &up.URL, DirectPath: &up.DirectPath, MediaKey: up.MediaKey, FileEncSHA256: up.FileEncSHA256, FileSHA256: up.FileSHA256, FileLength: &up.FileLength,
		}}
	case r.File != nil && r.File.Image:
		return &waE2E.Message{ImageMessage: &waE2E.ImageMessage{
			Caption: caption, Mimetype: &r.File.Mime, Width: &r.File.W, Height: &r.File.H, JPEGThumbnail: r.File.Thumb, ContextInfo: about,
			URL: &up.URL, DirectPath: &up.DirectPath, MediaKey: up.MediaKey, FileEncSHA256: up.FileEncSHA256, FileSHA256: up.FileSHA256, FileLength: &up.FileLength,
		}}
	case r.File != nil:
		return &waE2E.Message{DocumentMessage: &waE2E.DocumentMessage{
			Caption: caption, Mimetype: &r.File.Mime, FileName: &r.File.Name, Title: &r.File.Name, ContextInfo: about,
			URL: &up.URL, DirectPath: &up.DirectPath, MediaKey: up.MediaKey, FileEncSHA256: up.FileEncSHA256, FileSHA256: up.FileSHA256, FileLength: &up.FileLength,
		}}
	case about != nil:
		return &waE2E.Message{ExtendedTextMessage: &waE2E.ExtendedTextMessage{Text: &r.Text, ContextInfo: about}}
	}
	return &waE2E.Message{Conversation: &r.Text}
}

// send answers one request. It never tries twice, because a message that looks
// lost may have arrived.
func (b *bridge) send(line string) {
	r, chat, err := parse(line)
	var room string
	if err == nil {
		room, err = b.transmit(r, chat)
	}
	reply := object{"type": "sent", "n": r.N}
	if err != nil {
		reply["error"] = err.Error()
	} else if r.New {
		reply["room"] = room
	}
	emit(reply)
}

// canonicalPhone is the international form WhatsApp looks up.
func canonicalPhone(user string) (string, error) {
	digits := strings.TrimPrefix(user, "+")
	if len(digits) < 8 || strings.ContainsFunc(digits, func(r rune) bool { return r < '0' || r > '9' }) {
		return "", errors.New("Not sent: that is not a phone number")
	}
	return "+" + digits, nil
}

func (b *bridge) transmit(r request, chat types.JID) (string, error) {
	if !b.client.IsLoggedIn() {
		return "", errors.New("Not sent: offline")
	}
	ctx, cancel := context.WithTimeout(b.ctx, 3*time.Minute)
	defer cancel()
	chat = botAddress(chat)
	// Meta AI is not a phone number to look up.
	if r.New && !chat.IsBot() {
		phone, err := canonicalPhone(chat.User)
		if err != nil {
			return "", err
		}
		on, err := b.client.IsOnWhatsApp(ctx, []string{phone})
		if err != nil || len(on) == 0 || !on[0].IsIn || on[0].JID.User == "" {
			return "", errors.New("Not sent: that number is not on WhatsApp")
		}
		chat = on[0].JID.ToNonAD()
	}
	sender := b.writer(ctx, r, chat)
	dest := chat
	if r.React != nil {
		r.React.Mine = b.ours(sender, r.React.Mine)
		dest = b.reactionDestination(ctx, chat)
	}
	var up whatsmeow.UploadResponse
	if r.File != nil {
		kind := whatsmeow.MediaDocument
		if r.File.Voice {
			kind = whatsmeow.MediaAudio
		} else if r.File.Image {
			kind = whatsmeow.MediaImage
		}
		var err error
		if up, err = b.client.Upload(ctx, r.File.Data, kind); err != nil {
			return "", errors.New("Not sent: the file did not upload")
		}
	}
	msg := compose(r, dest, sender, up)
	sent, err := b.client.SendMessage(ctx, chat, msg)
	if err != nil {
		return "", errors.New("Not confirmed. Check your phone before you send it again")
	}
	// WhatsApp does not send a device its own messages, so still is told here.
	me := b.canonical(*b.client.Store.ID)
	echo := &events.Message{Message: msg, Info: types.MessageInfo{
		ID: sent.ID, Timestamp: sent.Timestamp,
		MessageSource: types.MessageSource{Chat: chat, Sender: me, IsFromMe: true, IsGroup: chat.Server == types.GroupServer},
	}}
	b.deliver([]object{b.event(echo)}, nil)
	return roomID(b.canonical(chat)), nil
}

// writer is who wrote the message being answered, in the form the group uses.
func (b *bridge) writer(ctx context.Context, r request, chat types.JID) types.JID {
	about := r.Reply
	if r.React != nil {
		about = r.React
	}
	if r.Edit != nil {
		about = r.Edit
	}
	if about == nil {
		return types.EmptyJID
	}
	sender, err := types.ParseJID(strings.TrimPrefix(about.Sender, "@wa/"))
	if err != nil {
		return types.EmptyJID
	}
	sender = botAddress(sender.ToNonAD())
	if sender.IsBot() {
		return sender
	}
	if chat.Server == types.GroupServer && sender.Server == types.DefaultUserServer {
		if group, err := b.client.GetGroupInfo(ctx, chat); err == nil && group.AddressingMode == types.AddressingModeLID {
			if hidden, err := b.client.Store.LIDs.GetLIDForPN(ctx, sender); err == nil && !hidden.IsEmpty() {
				return hidden.ToNonAD()
			}
			if info, err := b.client.GetUserInfo(ctx, []types.JID{sender}); err == nil && !info[sender].LID.IsEmpty() {
				return info[sender].LID.ToNonAD()
			}
		}
	}
	return sender
}

// ours corrects who wrote it. The phone number and the hidden id are one person.
func (b *bridge) ours(sender types.JID, claimed bool) bool {
	if b.client == nil || b.client.Store == nil || b.client.Store.ID == nil {
		return claimed
	}
	return samePerson(sender, *b.client.Store.ID, b.client.Store.LID, claimed)
}

// reactionDestination is the hidden id of a direct chat, when this Mac knows it.
func (b *bridge) reactionDestination(ctx context.Context, chat types.JID) types.JID {
	if b.client == nil || chat.Server != types.DefaultUserServer {
		return reactionChat(chat, types.EmptyJID)
	}
	hidden, err := b.client.Store.LIDs.GetLIDForPN(ctx, chat.ToNonAD())
	if err != nil {
		hidden = types.EmptyJID
	}
	return reactionChat(chat, hidden)
}
