package main

import (
	"context"
	"strconv"
	"strings"

	"github.com/gotd/td/tg"
)

// Room ids name the kind of chat, because Telegram's ids for people, small groups, and
// supergroups can be the same number: !tg/u1 is a person, !tg/c1 a small group, !tg/s1 a supergroup.
func roomID(kind byte, id int64) string { return "!tg/" + string(kind) + strconv.FormatInt(id, 10) }

func eventID(room string, message int) string {
	return "$tg/" + strings.TrimPrefix(room, "!tg/") + "/" + strconv.Itoa(message)
}

func userID(id int64) string { return "@tg/" + strconv.FormatInt(id, 10) }

// parseRoom reads a room id back. ok is false for anything that is not one.
func parseRoom(room string) (kind byte, id int64, ok bool) {
	rest, found := strings.CutPrefix(room, "!tg/")
	if !found || len(rest) < 2 || !strings.ContainsRune("ucs", rune(rest[0])) {
		return 0, 0, false
	}
	id, err := strconv.ParseInt(rest[1:], 10, 64)
	return rest[0], id, err == nil && id > 0
}

// roomOf is the chat a message is in.
func roomOf(p tg.PeerClass) (string, bool) {
	switch p := p.(type) {
	case *tg.PeerUser:
		return roomID('u', p.UserID), true
	case *tg.PeerChat:
		return roomID('c', p.ChatID), true
	case *tg.PeerChannel:
		return roomID('s', p.ChannelID), true
	}
	return "", false
}

// senderOf is who wrote a message. In a direct chat that is the other person unless it is yours.
func senderOf(m *tg.Message, me int64) int64 {
	if m.Out {
		return me
	}
	switch from := m.FromID.(type) {
	case *tg.PeerUser:
		return from.UserID
	case *tg.PeerChannel:
		// Posted as a channel, or by an anonymous admin as the group. A negative id keeps it
		// apart from people.
		return -from.ChannelID
	}
	if user, ok := m.PeerID.(*tg.PeerUser); ok {
		return user.UserID
	}
	return 0
}

func nameOfUser(u *tg.User) string {
	name := strings.TrimSpace(u.FirstName + " " + u.LastName)
	if name == "" {
		name = u.Username
	}
	return name
}

// mediaWord is what a message shows for what still cannot open yet, with its caption.
func mediaWord(m tg.MessageMediaClass) string {
	switch m := m.(type) {
	case nil, *tg.MessageMediaEmpty, *tg.MessageMediaWebPage:
		return ""
	case *tg.MessageMediaPhoto:
		return "photo"
	case *tg.MessageMediaDocument:
		if doc, ok := m.Document.(*tg.Document); ok {
			for _, attribute := range doc.Attributes {
				switch a := attribute.(type) {
				case *tg.DocumentAttributeSticker:
					return "sticker " + a.Alt
				case *tg.DocumentAttributeAudio:
					if a.Voice {
						return "voice note"
					}
					return "audio"
				case *tg.DocumentAttributeVideo:
					if a.RoundMessage {
						return "video note"
					}
					return "video"
				case *tg.DocumentAttributeFilename:
					return "file " + a.FileName
				}
			}
		}
		return "file"
	case *tg.MessageMediaGeo, *tg.MessageMediaGeoLive, *tg.MessageMediaVenue:
		return "location"
	case *tg.MessageMediaContact:
		return "contact " + strings.TrimSpace(m.FirstName+" "+m.LastName)
	case *tg.MessageMediaPoll:
		return "poll"
	case *tg.MessageMediaDice:
		return m.Emoticon
	}
	return "something still cannot show yet"
}

// body is the text a message shows. Media still cannot open is named in brackets.
func body(m *tg.Message) string {
	word := mediaWord(m.Media)
	switch {
	case word == "":
		return m.Message
	case m.Message == "":
		return "[" + word + "]"
	}
	return "[" + word + "] " + m.Message
}

// convert returns the Matrix-shaped event still's parser already reads, or nil for a message
// with nothing to show.
func (b *bridge) convert(ctx context.Context, m *tg.Message) (object, error) {
	room, ok := roomOf(m.PeerID)
	if !ok {
		return nil, nil
	}
	kind, content, keep := shape(m)
	if content == nil {
		text := body(m)
		if strings.TrimSpace(text) == "" {
			return nil, nil
		}
		kind, content = "m.room.message", object{"msgtype": "m.text", "body": text}
	}
	me := b.own()
	sender := senderOf(m, me)
	name, err := b.saved.name(ctx, sender)
	if err != nil {
		return nil, err
	}
	if sender == me {
		name = "me"
	}
	if err = b.saved.note(ctx, room, m.ID, sender); err != nil {
		return nil, err
	}
	if keep != nil {
		if err = b.saved.setFile(ctx, room, m.ID, *keep); err != nil {
			return nil, err
		}
	}
	if reply, ok := m.ReplyTo.(*tg.MessageReplyHeader); ok && reply.ReplyToMsgID != 0 && reply.ReplyToPeerID == nil {
		content["m.relates_to"] = object{"m.in_reply_to": object{"event_id": eventID(room, reply.ReplyToMsgID)}}
	}
	event := object{
		"event_id": eventID(room, m.ID), "room_id": room, "sender": userID(sender), "still.name": name,
		"origin_server_ts": int64(m.Date) * 1000, "type": kind, "content": content,
	}
	if m.TTLPeriod > 0 {
		content["com.beeper.disappearing_timer"] = object{"type": "after_send"}
		event["still.expires_ts"] = (int64(m.Date) + int64(m.TTLPeriod)) * 1000
	}
	return event, nil
}

// edit is new words for a message still has.
func (b *bridge) edit(ctx context.Context, m *tg.Message) (object, error) {
	room, ok := roomOf(m.PeerID)
	if !ok {
		return nil, nil
	}
	// Telegram also sends this for a link preview filled in later, or new bot buttons. Those are not edits.
	if m.EditHide || m.EditDate == 0 {
		return nil, nil
	}
	if known, err := b.saved.known(ctx, room, m.ID); err != nil || !known {
		return nil, err
	}
	sender, err := b.saved.sender(ctx, room, m.ID)
	if err != nil {
		return nil, err
	}
	when := int64(m.EditDate) * 1000
	target := eventID(room, m.ID)
	// A changed caption keeps the photo. A message whose media is new shows the new one.
	_, changed, keep := shape(m)
	if changed == nil {
		changed = object{"msgtype": "m.text", "body": body(m)}
	}
	if keep != nil {
		if err = b.saved.setFile(ctx, room, m.ID, *keep); err != nil {
			return nil, err
		}
	}
	return object{
		"event_id": target + "/edit/" + strconv.FormatInt(when, 10), "room_id": room, "sender": userID(sender),
		"origin_server_ts": when, "type": "m.room.message",
		"content": object{
			"msgtype": "m.text", "body": "edit", "m.new_content": changed,
			"m.relates_to": object{"rel_type": "m.replace", "event_id": target},
		},
	}, nil
}

// deletion removes a message. Telegram has already checked who may do that.
func deletion(room string, message int, me int64) object {
	target := eventID(room, message)
	return object{
		"event_id": target + "/deleted", "room_id": room, "sender": userID(me),
		"type": "m.room.redaction", "redacts": target, "still.admin": true, "still.parts": true,
	}
}

// learn keeps what Telegram said about people and chats, so names and replies work later.
// Broadcast channels are left out: still does not show them.
func (b *bridge) learn(ctx context.Context, users []tg.UserClass, chats []tg.ChatClass) (object, []object, error) {
	rooms, people := object{}, []object{}
	for _, one := range users {
		u, ok := one.(*tg.User)
		if !ok || u.Min {
			continue
		}
		p := peer{kind: 'u', id: u.ID, hash: u.AccessHash, name: nameOfUser(u), username: u.Username, contact: u.Contact, bot: u.Bot}
		if u.Phone != "" {
			p.phone = "+" + strings.TrimPrefix(u.Phone, "+")
		}
		if u.Deleted {
			p.name = "deleted account"
		}
		if err := b.saved.setPeer(ctx, p); err != nil {
			return nil, nil, err
		}
		if u.Self {
			b.setMe(u.ID)
			continue
		}
		room := roomID('u', u.ID)
		rooms[room] = p.name
		if !u.Bot && !u.Deleted && p.name != "" {
			card := object{"id": room, "name": p.name, "saved": u.Contact}
			if p.phone != "" {
				card["phone"] = p.phone
			}
			if u.Username != "" {
				card["handle"] = "@" + u.Username
			}
			people = append(people, card)
		}
	}
	for _, one := range chats {
		switch c := one.(type) {
		case *tg.Chat:
			if err := b.saved.setPeer(ctx, peer{kind: 'c', id: c.ID, name: c.Title}); err != nil {
				return nil, nil, err
			}
			rooms[roomID('c', c.ID)] = c.Title
		case *tg.Channel:
			if c.Broadcast {
				// Kept only to name its posts in groups. still does not show the channel itself.
				// Save even min channels - their title is still valid for display.
				hash := c.AccessHash
				if c.Min {
					hash = 0
				}
				if err := b.saved.setPeer(ctx, peer{kind: 'b', id: c.ID, hash: hash, name: c.Title}); err != nil {
					return nil, nil, err
				}
				continue
			}
			if c.Min {
				continue
			}
			if err := b.saved.setPeer(ctx, peer{kind: 's', id: c.ID, hash: c.AccessHash, name: c.Title, username: c.Username}); err != nil {
				return nil, nil, err
			}
			rooms[roomID('s', c.ID)] = c.Title
		}
	}
	return rooms, people, nil
}
