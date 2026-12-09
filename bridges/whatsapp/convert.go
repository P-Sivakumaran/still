package main

import (
	"encoding/base64"
	"fmt"
	"strings"
	"time"

	"go.mau.fi/whatsmeow/proto/waE2E"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"still/pipe"
)

// A WhatsApp inline thumbnail is a few kilobytes. Anything larger is not one.
const maxThumbnail = 64 * 1024

// resolver turns a WhatsApp address into one stable form, and into a name.
type resolver interface {
	canonical(types.JID) types.JID
	name(types.JID) string
}

func roomID(chat types.JID) string { return "!wa/" + chat.String() }

func eventID(chat types.JID, id string) string { return "$wa/" + chat.String() + "/" + id }

// convert returns the Matrix-shaped event still's parser already reads, or nil
// for traffic that is not a message. It never carries a media key or a media
// url, and view-once content is reduced to a label.
func convert(evt *events.Message, r resolver) object {
	if skipChat(evt.Info.Chat) {
		return nil
	}
	id, newness := stream(evt.Info)
	if edit := evt.Message.GetProtocolMessage(); newness > 0 && edit.GetType() == waE2E.ProtocolMessage_MESSAGE_EDIT && edit.GetEditedMessage() != nil {
		// A later piece of a bot's answer can come as an edit. It has the first
		// piece's id, so as an edit still's store would drop it.
		evt.Message = edit.GetEditedMessage()
	}
	if inner := evt.Message.GetBotForwardedMessage().GetMessage(); inner != nil {
		// An AI answer someone passed on. The photo keys are read from evt too.
		evt.Message = inner
	}
	evt.Message = unfold(evt.Message)
	info, msg := evt.Info, evt.Message
	chat, sender := r.canonical(info.Chat), r.canonical(info.Sender)
	name := r.name(sender)
	if info.IsFromMe {
		name = "me"
	} else if name == "" {
		name = info.PushName
	}
	if name == "" {
		name = botName(sender)
	}
	if name == "" {
		name = "+" + sender.User
	}
	out := object{
		"event_id":         eventID(chat, id),
		"room_id":          roomID(chat),
		"sender":           "@wa/" + sender.String(),
		"origin_server_ts": info.Timestamp.UnixMilli(),
		"type":             "m.room.message",
		"still.name":       name,
	}
	if reaction := msg.GetReactionMessage(); reaction != nil {
		target := eventID(chat, reaction.GetKey().GetID())
		out["type"] = "m.reaction"
		// One reaction per person per message, so a new one replaces the old one.
		out["event_id"] = fmt.Sprintf("%s/reaction/wa/%s", target, sender)
		out["content"] = object{"m.relates_to": object{
			"rel_type": "m.annotation", "event_id": target, "key": reaction.GetText(),
		}}
		return out
	}
	if protocol := msg.GetProtocolMessage(); protocol != nil {
		target := eventID(chat, protocol.GetKey().GetID())
		switch protocol.GetType() {
		case waE2E.ProtocolMessage_REVOKE:
			out["type"] = "m.room.redaction"
			out["redacts"] = target
			// Without this, still deletes the target only when the same person sent it.
			out["still.admin"] = info.IsGroup && info.Edit == types.EditAttributeAdminRevoke
			return out
		case waE2E.ProtocolMessage_MESSAGE_EDIT:
			content, _ := contentOf(unfold(protocol.GetEditedMessage()), evt.IsViewOnce)
			if content == nil {
				return nil
			}
			out["content"] = object{
				"msgtype": "m.text", "body": "edit", "m.new_content": content,
				"m.relates_to": object{"rel_type": "m.replace", "event_id": target},
			}
			return out
		}
		return nil
	}
	content, context := contentOf(msg, evt.IsViewOnce)
	if info.Sender.IsBot() && (content == nil || content["body"] == "" || content["body"] == unreadable) {
		// Any real piece of the answer takes this one's place.
		content, newness = object{"msgtype": "m.notice", "body": unreadable}, -1
	}
	if content == nil {
		return nil
	}
	if newness != 0 {
		out["still.newness"] = newness
	}
	if reply := context.GetStanzaID(); reply != "" {
		content["m.relates_to"] = object{"m.in_reply_to": object{"event_id": eventID(chat, reply)}}
	}
	if seconds := context.GetExpiration(); seconds > 0 {
		content["com.beeper.disappearing_timer"] = object{"type": "after_send"}
		out["still.expires_ts"] = info.Timestamp.Add(time.Duration(seconds) * time.Second).UnixMilli()
	}
	if msg.GetStickerMessage() != nil {
		out["type"] = "m.sticker"
	}
	out["content"] = content
	return out
}

// Status posts, broadcast lists, and channels are not conversations.
func skipChat(chat types.JID) bool {
	return chat.IsEmpty() || chat.IsBroadcastList() || chat.Server == types.BroadcastServer || chat.Server == types.NewsletterServer
}

// missed stands in for a message WhatsApp refuses to give to linked devices.
func missed(evt *events.UndecryptableMessage, r resolver) object {
	if evt.Info.Sender.IsBot() {
		return missedAnswer(evt, r)
	}
	if skipChat(evt.Info.Chat) || evt.DecryptFailMode == events.DecryptFailHide {
		return nil
	}
	if evt.UnavailableType == events.UnavailableTypeViewOnce {
		image := &waE2E.ImageMessage{}
		return convert(&events.Message{Info: evt.Info, IsViewOnce: true, Message: &waE2E.Message{ImageMessage: image}}, r)
	}
	// Some messages, such as login codes, go to the phone only. A note says one came.
	// The real message takes the note's place if it arrives later.
	text := phoneOnly
	out := convert(&events.Message{Info: evt.Info, Message: &waE2E.Message{Conversation: &text}}, r)
	if out != nil {
		out["content"] = object{"msgtype": "m.notice", "body": phoneOnly}
		out["still.newness"] = int64(-1)
	}
	return out
}

const phoneOnly = "a message only your phone can show"

func contentOf(msg *waE2E.Message, viewOnce bool) (object, *waE2E.ContextInfo) {
	media := func(msgtype, fallback, caption, mime string, size uint64, seconds uint32, thumb []byte, once bool) object {
		info := object{}
		if mime != "" {
			info["mimetype"] = mime
		}
		if size > 0 {
			info["size"] = size
		}
		if seconds > 0 {
			info["duration"] = uint64(seconds) * 1000
		}
		content := object{"msgtype": msgtype, "body": fallback, "filename": fallback, "info": info}
		if viewOnce || once {
			content["body"] = "view once, open it on your phone"
			content["com.beeper.view_limited"] = object{"type": "once"}
			return content
		}
		if caption != "" {
			content["body"] = caption
		}
		if len(thumb) > 0 && len(thumb) <= maxThumbnail {
			content["still.thumbnail"] = base64.StdEncoding.EncodeToString(thumb)
		}
		return content
	}
	// The map the sender's phone drew. Showing it asks nobody for anything.
	pictured := func(content object, thumb []byte) object {
		if viewOnce {
			return object{"msgtype": "m.text", "body": "view once, open it on your phone"}
		}
		if len(thumb) > 0 && len(thumb) <= maxThumbnail {
			content["still.thumbnail"] = base64.StdEncoding.EncodeToString(thumb)
		}
		return content
	}
	text := func(body string) object { return object{"msgtype": "m.text", "body": body} }

	switch {
	case msg.GetConversation() != "":
		return text(msg.GetConversation()), nil
	case msg.GetExtendedTextMessage() != nil:
		m := msg.GetExtendedTextMessage()
		return text(m.GetText()), m.GetContextInfo()
	case msg.GetImageMessage() != nil:
		m := msg.GetImageMessage()
		return media("m.image", "photo", m.GetCaption(), m.GetMimetype(), m.GetFileLength(), 0, m.GetJPEGThumbnail(), m.GetViewOnce()), m.GetContextInfo()
	case msg.GetVideoMessage() != nil:
		m := msg.GetVideoMessage()
		content := media("m.video", "video", m.GetCaption(), m.GetMimetype(), m.GetFileLength(), m.GetSeconds(), m.GetJPEGThumbnail(), m.GetViewOnce())
		if m.GetGifPlayback() {
			content["fi.mau.gif"] = true
		}
		return content, m.GetContextInfo()
	case msg.GetPtvMessage() != nil:
		m := msg.GetPtvMessage()
		return media("m.video", "video note", "", m.GetMimetype(), m.GetFileLength(), m.GetSeconds(), m.GetJPEGThumbnail(), m.GetViewOnce()), m.GetContextInfo()
	case msg.GetAudioMessage() != nil:
		m := msg.GetAudioMessage()
		content := media("m.audio", "audio", "", m.GetMimetype(), m.GetFileLength(), m.GetSeconds(), nil, m.GetViewOnce())
		if m.GetPTT() {
			content["org.matrix.msc3245.voice"] = object{}
			delete(content, "filename")
		}
		return content, m.GetContextInfo()
	case msg.GetDocumentMessage() != nil:
		m := msg.GetDocumentMessage()
		name := m.GetFileName()
		if name == "" {
			name = "document"
		}
		return media(pipe.FileKind(m.GetMimetype()), name, m.GetCaption(), m.GetMimetype(), m.GetFileLength(), 0, m.GetJPEGThumbnail(), false), m.GetContextInfo()
	case msg.GetStickerMessage() != nil:
		m := msg.GetStickerMessage()
		content := object{"body": "sticker", "info": object{"mimetype": m.GetMimetype(), "size": m.GetFileLength()}}
		if viewOnce {
			return text("view once, open it on your phone"), m.GetContextInfo()
		}
		if moving(m) {
			// A drawing program, not a picture. still shows the picture that came with it.
			content["body"] = strings.TrimSpace("animated sticker " + m.GetEmojis())
			if thumb := m.GetPngThumbnail(); len(thumb) > 0 && len(thumb) <= maxThumbnail {
				content["still.thumbnail"] = base64.StdEncoding.EncodeToString(thumb)
			}
		}
		return content, m.GetContextInfo()
	case msg.GetLocationMessage() != nil:
		m := msg.GetLocationMessage()
		return pictured(place(m.GetDegreesLatitude(), m.GetDegreesLongitude(), placeWords(m)), m.GetJPEGThumbnail()), m.GetContextInfo()
	case msg.GetLiveLocationMessage() != nil:
		m := msg.GetLiveLocationMessage()
		words := join("live location, where it started", m.GetCaption())
		return pictured(place(m.GetDegreesLatitude(), m.GetDegreesLongitude(), words), m.GetJPEGThumbnail()), m.GetContextInfo()
	case msg.GetEventMessage() != nil:
		m := msg.GetEventMessage()
		title := "event: "
		if m.GetIsCanceled() {
			title = "event canceled: "
		}
		at := m.GetLocation()
		words := join(title+m.GetName(), when(m.GetStartTime()), at.GetName(), at.GetAddress(), m.GetDescription(), m.GetJoinLink())
		if pipe.Geo(at.GetDegreesLatitude(), at.GetDegreesLongitude()) == "" {
			return text(words), m.GetContextInfo()
		}
		return pictured(place(at.GetDegreesLatitude(), at.GetDegreesLongitude(), words), at.GetJPEGThumbnail()), m.GetContextInfo()
	}
	if body, context := otherText(msg); body != "" {
		if viewOnce {
			body = "view once, open it on your phone"
		}
		return text(body), context
	}
	if m := msg.GetRichResponseMessage(); m != nil {
		body := richText(m)
		if body == "" {
			return object{"msgtype": "m.notice", "body": unreadable}, m.GetContextInfo()
		}
		content := text(body)
		if spots := richSpots(m); len(spots) > 0 {
			content["still.places"] = spots
		}
		return content, m.GetContextInfo()
	}
	if body, context := businessText(msg); body != "" {
		if viewOnce {
			body = "view once, open it on your phone"
		}
		return text(body), context
	}
	return nil, nil
}

// moving is whether a sticker is a Lottie file, which still cannot draw.
func moving(m *waE2E.StickerMessage) bool {
	return m.GetIsLottie() || m.GetMimetype() == "application/was"
}
