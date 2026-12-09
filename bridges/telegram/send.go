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
	switch {
	case r.File != nil:
		return r, errors.New("Not sent: still sends only words to Telegram for now")
	case r.React != nil:
		return r, errors.New("Not sent: still cannot react on Telegram yet")
	case r.New:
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
	sent := echo(answer, request, r.Chat, b.own())
	if sent != nil {
		if event, err := b.convert(ctx, sent); err == nil {
			b.deliver([]object{event}, nil, nil)
		}
	}
	_ = feed.Handle(ctx, answer)
	return nil
}

// echo is the message just sent, as Telegram numbered it, or nil if the answer has no number.
func echo(answer tg.UpdatesClass, request *tg.MessagesSendMessageRequest, room string, me int64) *tg.Message {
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
	m := &tg.Message{Out: true, PeerID: peerID, FromID: &tg.PeerUser{UserID: me}, Message: request.Message, Date: int(time.Now().Unix())}
	if reply, ok := request.ReplyTo.(*tg.InputReplyToMessage); ok {
		m.ReplyTo = &tg.MessageReplyHeader{ReplyToMsgID: reply.ReplyToMsgID}
	}
	switch a := answer.(type) {
	case *tg.UpdateShortSentMessage:
		m.ID, m.Date = a.ID, a.Date
		return m
	case *tg.Updates:
		for _, u := range a.Updates {
			if numbered, ok := u.(*tg.UpdateMessageID); ok && numbered.RandomID == request.RandomID {
				m.ID = numbered.ID
				return m
			}
		}
	}
	return nil
}
