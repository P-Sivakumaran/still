package main

import (
	"context"
	"crypto/rand"
	"encoding/binary"
	"errors"
	"fmt"
	"strconv"
	"strings"
	"time"

	"github.com/gotd/td/telegram"
	"github.com/gotd/td/telegram/uploader"
	"github.com/gotd/td/tg"
	"github.com/gotd/td/tgerr"
	"still/pipe"
)

var (
	errNoChat = errors.New("Not sent: still has not loaded this chat yet")
	errUnsure = errors.New("Not confirmed. Check Telegram before you send it again")
)

// parse refuses anything that is not one clear message to one Telegram chat that still can send now.
func parse(line string) (pipe.Request, error) {
	r, err := pipe.Parse(line)
	if err != nil {
		return r, err
	}
	if _, _, ok := parseRoom(r.Chat); !ok {
		return r, errors.New("still cannot write to this chat")
	}
	prefix := "$tg/" + strings.TrimPrefix(r.Chat, "!tg/") + "/"
	for _, about := range []*pipe.Target{r.Reply, r.React, r.Delete, r.Edit} {
		if about == nil {
			continue
		}
		if !strings.HasPrefix(about.ID, prefix) {
			return r, errors.New("that message is in another chat")
		}
		if _, err := strconv.Atoi(about.Message()); err != nil {
			return r, errors.New("still cannot find that message")
		}
	}
	if r.New {
		return r, errors.New("Not sent: start new Telegram chats on your phone for now")
	}
	return r, nil
}

func messageOf(t *pipe.Target) int {
	id, _ := strconv.Atoi(t.Message())
	return id
}

// send answers one request. It never tries twice, because a message that looks lost may have arrived.
func (b *bridge) send(line string) {
	r, err := parse(line)
	if err == nil {
		err = b.transmit(r)
	}
	reply := object{"type": "sent", "n": r.N}
	if err != nil {
		reply["error"] = err.Error()
	}
	emit(reply)
}

func randomID() int64 {
	var raw [8]byte
	_, _ = rand.Read(raw[:])
	return int64(binary.LittleEndian.Uint64(raw[:]))
}

// failed says what became of a request Telegram answered with an error. A named error is a refusal,
// so the message was not sent. Anything else may have arrived.
func failed(err error) error {
	if rpc, ok := tgerr.As(err); ok {
		return fmt.Errorf("Not sent (%s)", rpc.Type)
	}
	return errUnsure
}

func (b *bridge) transmit(r pipe.Request) error {
	client, feed, up := b.live()
	if !up {
		return errors.New("Not sent: offline")
	}
	ctx, cancel := context.WithTimeout(b.ctx, 2*time.Minute)
	defer cancel()
	peer, err := b.inputPeer(ctx, r.Chat)
	if err != nil {
		return err
	}
	kind, channel, _ := parseRoom(r.Chat)
	api := client.API()
	switch {
	case r.Edit != nil:
		sender, err := b.saved.sender(ctx, r.Chat, messageOf(r.Edit))
		if err != nil || sender != b.own() {
			return errors.New("Not sent: still cannot change this message")
		}
		answer, err := api.MessagesEditMessage(ctx, &tg.MessagesEditMessageRequest{Peer: peer, ID: messageOf(r.Edit), Message: r.Text})
		if err != nil {
			return failed(err)
		}
		// The change comes back as an update, which shows it.
		_ = feed.Handle(ctx, answer)
		return nil
	case r.Delete != nil:
		id := messageOf(r.Delete)
		if sender, err := b.saved.sender(ctx, r.Chat, id); err != nil || sender != b.own() {
			return errors.New("Not sent: still can unsend only your own messages")
		}
		if kind == 's' {
			affected, err := api.ChannelsDeleteMessages(ctx, &tg.ChannelsDeleteMessagesRequest{
				Channel: &tg.InputChannel{ChannelID: channel, AccessHash: peer.(*tg.InputPeerChannel).AccessHash}, ID: []int{id},
			})
			if err != nil {
				return failed(err)
			}
			_ = feed.HandleAffected(ctx, channel, affected.Pts, affected.PtsCount)
		} else {
			affected, err := api.MessagesDeleteMessages(ctx, &tg.MessagesDeleteMessagesRequest{Revoke: true, ID: []int{id}})
			if err != nil {
				return failed(err)
			}
			_ = feed.HandleAffected(ctx, 0, affected.Pts, affected.PtsCount)
		}
		return b.deleted(ctx, map[int]string{id: r.Chat})
	case r.React != nil:
		id := messageOf(r.React)
		emoji := telegramEmoji(r.Emoji)
		var reaction []tg.ReactionClass
		if emoji != "" {
			reaction = []tg.ReactionClass{&tg.ReactionEmoji{Emoticon: emoji}}
		}
		answer, err := api.MessagesSendReaction(ctx, &tg.MessagesSendReactionRequest{Peer: peer, MsgID: id, Reaction: reaction})
		if err != nil {
			return failed(err)
		}
		if event, err := b.myReaction(ctx, r.Chat, id, emoji); err == nil && event != nil {
			b.deliver([]object{event}, nil, nil)
		}
		_ = feed.Handle(ctx, answer)
		return nil
	case r.File != nil:
		media, err := b.upload(ctx, client, r.File)
		if err != nil {
			return err
		}
		request := &tg.MessagesSendMediaRequest{Peer: peer, Media: media, Message: r.Text, RandomID: randomID()}
		if r.Reply != nil {
			request.ReplyTo = &tg.InputReplyToMessage{ReplyToMsgID: messageOf(r.Reply)}
		}
		answer, err := api.MessagesSendMedia(ctx, request)
		if err != nil {
			return failed(err)
		}
		// The update that comes back shows it, with Telegram's copy of the file.
		_ = feed.Handle(ctx, answer)
		return nil
	}
	request := &tg.MessagesSendMessageRequest{Peer: peer, Message: r.Text, RandomID: randomID()}
	if r.Reply != nil {
		request.ReplyTo = &tg.InputReplyToMessage{ReplyToMsgID: messageOf(r.Reply)}
	}
	answer, err := api.MessagesSendMessage(ctx, request)
	if err != nil {
		return failed(err)
	}
	// Telegram answers with the new id. The message is shown at once, then the update confirms it.
	sent := echo(answer, request.RandomID, request.Message, request.ReplyTo, r.Chat, b.own())
	if sent != nil {
		if event, err := b.convert(ctx, sent); err == nil {
			b.deliver([]object{event}, nil, nil)
		}
	}
	_ = feed.Handle(ctx, answer)
	return nil
}

// echo is the message just sent, as Telegram numbered it, or nil if the answer has no number.
func echo(answer tg.UpdatesClass, random int64, text string, replyTo tg.InputReplyToClass, room string, me int64) *tg.Message {
	kind, id, _ := parseRoom(room)
	var peerID tg.PeerClass
	switch kind {
	case 'u':
		peerID = &tg.PeerUser{UserID: id}
	case 'c':
		peerID = &tg.PeerChat{ChatID: id}
	default:
		peerID = &tg.PeerChannel{ChannelID: id}
	}
	m := &tg.Message{Out: true, PeerID: peerID, FromID: &tg.PeerUser{UserID: me}, Message: text, Date: int(time.Now().Unix())}
	if reply, ok := replyTo.(*tg.InputReplyToMessage); ok {
		m.ReplyTo = &tg.MessageReplyHeader{ReplyToMsgID: reply.ReplyToMsgID}
	}
	switch a := answer.(type) {
	case *tg.UpdateShortSentMessage:
		m.ID, m.Date = a.ID, a.Date
		return m
	case *tg.Updates:
		for _, u := range a.Updates {
			if numbered, ok := u.(*tg.UpdateMessageID); ok && numbered.RandomID == random {
				m.ID = numbered.ID
				return m
			}
		}
	}
	return nil
}

// myReaction shows your reaction at once. The update that follows finds nothing new.
func (b *bridge) myReaction(ctx context.Context, room string, id int, emoji string) (object, error) {
	me := b.own()
	if err := b.saved.react(ctx, room, id, me, emoji); err != nil {
		return nil, err
	}
	target := eventID(room, id)
	return object{
		"event_id": target + "/reaction/" + strconv.FormatInt(me, 10), "room_id": room, "sender": userID(me), "still.name": "me",
		"origin_server_ts": time.Now().UnixMilli(), "type": "m.reaction",
		"content": object{"m.relates_to": object{"rel_type": "m.annotation", "event_id": target, "key": emoji}},
	}, nil
}

// upload sends a file to Telegram, and says how to show it: a photo, a voice note, or a document.
func (b *bridge) upload(ctx context.Context, client *telegram.Client, f *pipe.File) (tg.InputMediaClass, error) {
	name := f.Name
	if name == "" {
		name = "file"
	}
	// Through the main connection, which reaches Telegram on port 443 like everything else.
	uploaded, err := uploader.NewUploader(client.API()).FromBytes(ctx, name, f.Data)
	if err != nil {
		// Nothing was sent yet, so nothing can have arrived.
		return nil, errors.New("Not sent: the upload failed. Try again")
	}
	mime, _, _ := strings.Cut(strings.ToLower(f.Mime), ";")
	if f.Image && (mime == "image/jpeg" || mime == "image/png") {
		return &tg.InputMediaUploadedPhoto{File: uploaded}, nil
	}
	if mime == "" {
		mime = "application/octet-stream"
	}
	attributes := []tg.DocumentAttributeClass{&tg.DocumentAttributeFilename{FileName: name}}
	if f.Voice {
		attributes = []tg.DocumentAttributeClass{&tg.DocumentAttributeAudio{Voice: true, Duration: int(f.Seconds)}}
	}
	return &tg.InputMediaUploadedDocument{File: uploaded, MimeType: mime, Attributes: attributes}, nil
}

// telegramEmoji is the reaction Telegram accepts for one from still's picker. Telegram names its heart
// without the emoji variation mark, and has no 😂 or 😮, so their nearest ones go instead.
func telegramEmoji(emoji string) string {
	emoji = strings.ReplaceAll(emoji, "\uFE0F", "")
	switch emoji {
	case "😂":
		return "🤣"
	case "😮":
		return "😱"
	}
	return emoji
}
