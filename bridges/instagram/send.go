package main

import (
	"context"
	"errors"
	"strconv"
	"strings"
	"time"

	"go.mau.fi/mautrix-meta/pkg/instameow/slidetypes"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/methods"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
	"go.mau.fi/util/jsontime"
	"still/pipe"
)

var errUnsure = errors.New("Not confirmed. Check your phone before you send it again")

// parse refuses anything that is not one clear message to one Instagram chat.
func parse(line string) (pipe.Request, string, error) {
	r, err := pipe.Parse(line)
	if err != nil {
		return r, "", err
	}
	chat, ok := strings.CutPrefix(r.Chat, "!ig/")
	if _, err := strconv.ParseUint(chat, 10, 64); !ok || err != nil {
		return r, "", errors.New("still cannot write to this chat")
	}
	for _, about := range []*pipe.Target{r.Reply, r.React, r.Delete, r.Edit} {
		if about != nil && !strings.HasPrefix(about.ID, eventID(chat, "")) {
			return r, "", errors.New("that message is in another chat")
		}
	}
	if r.File != nil && !r.File.Image {
		return r, "", errors.New("Not sent: Instagram takes only photos from still")
	}
	return r, chat, nil
}

// usesShortID is a send that names the chat by the id already on the room.
// A reaction and an edit do. A reply, a photo, and a delete need the long id.
func usesShortID(r pipe.Request) bool {
	return r.React != nil || r.Edit != nil || (r.File == nil && r.Delete == nil && r.Reply == nil)
}

// target is Instagram's id for a message. The photos of one message share it.
func target(t *pipe.Target) string {
	id, _, _ := strings.Cut(t.Message(), "+")
	return id
}

// send answers one request. It never tries twice, because a message that looks
// lost may have arrived.
func (b *bridge) send(line string) {
	r, chat, err := parse(line)
	if err == nil {
		err = b.transmit(r, chat)
	}
	reply := object{"type": "sent", "n": r.N}
	if err != nil {
		reply["error"] = err.Error()
	}
	emit(reply)
}

func (b *bridge) transmit(r pipe.Request, id string) error {
	ctx, cancel := context.WithTimeout(b.ctx, 3*time.Minute)
	defer cancel()
	known, err := b.saved.chat(ctx, id)
	if err != nil || b.own() == 0 {
		return errors.New("Not sent: still has not loaded this chat yet")
	}
	if known == nil {
		if !r.New || r.File != nil || strings.TrimSpace(r.Text) == "" {
			return errors.New("Not sent: still has not loaded this chat yet")
		}
		if err = b.sendText(ctx, r.Text, id, nil, true); err != nil {
			return err
		}
		key, _ := strconv.ParseInt(id, 10, 64)
		return b.saved.setChat(ctx, id, chat{key: key})
	}
	if known.long == "" && !usesShortID(r) {
		// A reply, photo, or delete needs the long id. Ask once, then refuse if it is still missing.
		_ = b.syncChat(ctx, id, false)
		if again, err := b.saved.chat(ctx, id); err == nil && again != nil {
			known = again
		}
		if known.long == "" {
			return errors.New("Not sent: Instagram has not described this chat yet")
		}
	}
	switch {
	case r.React != nil:
		status := slidetypes.ReactionStatusCreated
		if r.Emoji == "" {
			status = slidetypes.ReactionStatusDeleted
		}
		_, err = b.client.SendReaction(ctx, &slidetypes.CreateReactionRequest{Input: slidetypes.ReactionInput{
			Emoji: strings.ReplaceAll(r.Emoji, "️", ""), MessageID: target(r.React), ReactionStatus: status, ThreadID: id,
		}})
		if err != nil {
			return errUnsure
		}
		event, err := b.reaction(ctx, id, target(r.React), &slidetypes.Reaction{Reaction: r.Emoji, SenderFBID: b.own()}, r.Emoji == "")
		if err == nil {
			event["origin_server_ts"] = time.Now().UnixMilli()
			b.deliver([]object{event}, nil)
		}
		return nil
	case r.Edit != nil:
		sender, err := b.saved.sender(ctx, eventID(id, target(r.Edit)))
		if err != nil || sender != b.own() {
			return errors.New("Not sent: still cannot change this message")
		}
		_, err = b.client.EditMessage(ctx, &slidetypes.EditMessageRequest{
			ThreadID: id, Body: slidetypes.SensitiveString{Value: r.Text},
			OfflineThreadingID: strconv.FormatInt(methods.GenerateEpochID(), 10), TargetMessageID: target(r.Edit),
		})
		if err != nil {
			return errUnsure
		}
		evt := &slidetypes.EditMessageEvent{MessageID: target(r.Edit), TextBody: r.Text}
		evt.SlideEditHistoryEntry.TimestampMS = jsontime.UnixMilliString{Time: time.Now()}
		if event, err := b.edit(ctx, id, evt); err == nil {
			b.deliver([]object{event}, nil)
		}
		return nil
	case r.Delete != nil:
		sent := &slidetypes.UnsendMessageRequest{MessageID: target(r.Delete), SendData: slidetypes.SendData{ThreadID: known.long}}
		if _, err = b.client.UnsendMessage(ctx, sent); err != nil {
			return errUnsure
		}
		_ = b.saved.forget(ctx, eventID(id, target(r.Delete)))
		b.deliver([]object{deletion(id, target(r.Delete), b.own())}, nil)
		return nil
	}
	var reply *string
	if r.Reply != nil {
		about := target(r.Reply)
		reply = &about
	}
	if r.File != nil {
		if err = b.sendPhoto(ctx, r.File, id, known.key, reply); err != nil {
			return err
		}
		if r.Text == "" {
			return nil
		}
		// Instagram has no captions, so the words follow on their own.
		reply = nil
	}
	if err = b.sendText(ctx, r.Text, id, reply, known.long == ""); err != nil && r.File != nil {
		return errors.New("The photo went, but its words may not have. Check your phone")
	}
	return err
}

func (b *bridge) sendText(ctx context.Context, words, id string, reply *string, person bool) error {
	attribution := "igd_web_chat_tab:in_thread"
	sentTo := &slidetypes.SendTextRequest{
		OfflineThreadingID: strconv.FormatInt(methods.GenerateEpochID(), 10), ReplyToMessageID: reply,
		Text: slidetypes.SensitiveString{Value: words}, SendAttribution: &attribution,
	}
	if person {
		sentTo.RecipientIGIDs = []string{id}
	} else {
		sentTo.IGThreadIGID = &id
	}
	sent, err := b.client.SendMessage(ctx, sentTo)
	if err != nil {
		return errUnsure
	}
	if sent.Message.ID == "" {
		return errUnsure
	}
	echo := &slidetypes.Message{ID: sent.Message.ID, SenderFBID: b.own(), TimestampMS: sent.Message.TimestampMS}
	echo.Content.Content = &slidetypes.MessageContentText{TextBody: words}
	if reply != nil {
		echo.RepliedToMessageID = *reply
	}
	// Not through messages: this must not hide an older one that has not come yet.
	if events, err := b.convert(ctx, id, echo); err == nil {
		b.deliver(events, nil)
	}
	return nil
}

func (b *bridge) sendPhoto(ctx context.Context, file *pipe.File, id string, key int64, reply *string) error {
	photo := &httpclient.MercuryUploadMedia{Filename: file.Name, MimeType: file.Mime, MediaData: file.Data}
	up, err := b.client.GetHTTP().SendMercuryUploadRequest(ctx, key, photo)
	if errors.Is(err, types.ErrPleaseReloadPage) {
		// Only the upload is repeated. Nothing has been sent to the chat yet.
		if again, _ := b.client.ReloadIndex(ctx); again {
			up, err = b.client.GetHTTP().SendMercuryUploadRequest(ctx, key, photo)
		}
	}
	if err != nil || up.Payload.RealMetadata == nil || up.Payload.RealMetadata.GetFbId() == 0 {
		return errors.New("Not sent: the photo did not upload")
	}
	_, err = b.client.SendMedia(ctx, &slidetypes.SendMediaRequest{
		AttachmentFBID: strconv.FormatInt(up.Payload.RealMetadata.GetFbId(), 10), ThreadID: id,
		OfflineThreadingID: strconv.FormatInt(methods.GenerateEpochID(), 10), ReplyToMessageID: reply,
	})
	if err != nil {
		return errUnsure
	}
	// The photo comes back with its preview, as any message does.
	return nil
}
