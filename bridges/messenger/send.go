package main

import (
	"context"
	"errors"
	"fmt"
	"strconv"
	"strings"
	"time"

	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/methods"
	"go.mau.fi/mautrix-meta/pkg/messagix/socket"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waCommon"
	"go.mau.fi/whatsmeow/proto/waConsumerApplication"
	"go.mau.fi/whatsmeow/proto/waMediaTransport"
	"go.mau.fi/whatsmeow/proto/waMsgApplication"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"
	"still/pipe"
)

var (
	errUnsure  = errors.New("Not confirmed. Check your phone before you send it again")
	errHalf    = errors.New("The file went, but its words may not have. Check your phone")
	errOffline = errors.New("Not sent: offline")
	errOld     = errors.New("Not sent: still cannot answer this message. Use your phone")
)

// parse refuses anything that is not one clear message to one Messenger chat.
func parse(line string) (pipe.Request, int64, error) {
	r, err := pipe.Parse(line)
	if err != nil {
		return r, 0, err
	}
	id, ok := strings.CutPrefix(r.Chat, "!fb/")
	room, err := strconv.ParseInt(id, 10, 64)
	if !ok || err != nil || room <= 0 {
		return r, 0, errors.New("still cannot write to this chat")
	}
	return r, room, nil
}

// send answers one request. It never tries twice, because a message that looks
// lost may have arrived.
func (b *bridge) send(line string) {
	r, room, err := parse(line)
	if err == nil {
		err = b.transmit(r, room)
	}
	reply := object{"type": "sent", "n": r.N}
	if err != nil {
		reply["error"] = err.Error()
	}
	emit(reply)
}

func (b *bridge) transmit(r pipe.Request, room int64) error {
	ctx, cancel := context.WithTimeout(b.ctx, 3*time.Minute)
	defer cancel()
	var want *bool
	if r.New {
		want = r.Secret
	}
	secret, err := b.ensure(ctx, room, want)
	if err != nil {
		return err
	}
	_, _, group, _, err := b.saved.room(ctx, room)
	if err != nil {
		return err
	}
	target, err := b.about(ctx, r, room)
	if err != nil {
		return err
	}
	// An encrypted chat never sends a new message as plain. A reaction to a
	// message from before it was encrypted stays on the plain path.
	say := b.sendPlain
	if secret && !(r.React != nil && strings.HasPrefix(target, "$fb/m/")) {
		say = func(ctx context.Context, r pipe.Request, room int64, target string) error {
			return b.sendSecret(ctx, r, room, group, target)
		}
	}
	// Only an encrypted photo can carry words, so otherwise they follow on their own.
	if r.File != nil && r.Text != "" && !(secret && picture(r.File)) {
		words := r
		words.File, words.Reply = nil, nil
		r.Text = ""
		if err = say(ctx, r, room, target); err != nil {
			return err
		}
		if say(ctx, words, room, "") != nil {
			return errHalf
		}
		return nil
	}
	return say(ctx, r, room, target)
}

// ensure starts a chat that still has not seen, or returns the way an existing one sends.
// The choice is stored only after Facebook accepts it. An encrypted chat never becomes plain.
func (b *bridge) ensure(ctx context.Context, room int64, want *bool) (bool, error) {
	known, secret, _, request, err := b.saved.room(ctx, room)
	if err != nil {
		return false, err
	}
	if !known {
		if want == nil {
			return false, errors.New("Not sent: still has not loaded this chat yet")
		}
		if err = b.create(ctx, room, *want); err != nil {
			return false, err
		}
		known, secret, _, request, err = b.saved.room(ctx, room)
		if err != nil {
			return false, err
		}
		if !known {
			kind := table.ONE_TO_ONE
			if *want {
				kind = table.ENCRYPTED_OVER_WA_ONE_TO_ONE
			}
			if err = b.saved.setChat(ctx, chat{key: room, room: room, kind: kind}); err != nil {
				return false, errFile
			}
			secret = *want
		}
	}
	if request {
		return false, errors.New("Not sent: this chat is a message request. Accept it on your phone")
	}
	if want != nil && *want && !secret {
		return false, errors.New("Not sent: this chat is not encrypted")
	}
	return secret, nil
}

// create asks Facebook to open a direct chat. It does not send the message.
func (b *bridge) create(ctx context.Context, room int64, secret bool) error {
	client, e2ee := b.clients()
	if client == nil || client.WaitUntilCanSendMessages(ctx, 10*time.Second) != nil {
		return errOffline
	}
	var task socket.Task
	if secret {
		if e2ee == nil || !e2ee.IsLoggedIn() {
			return b.secretOffline()
		}
		task = &socket.CreateWhatsAppThreadTask{
			WAJID: room, OfflineThreadKey: methods.GenerateEpochID(), ThreadType: table.ENCRYPTED_OVER_WA_ONE_TO_ONE,
			FolderType: table.INBOX, BumpTimestampMS: time.Now().UnixMilli(),
		}
	} else {
		task = &socket.CreateThreadTask{ThreadFBID: room, SyncGroup: 1}
	}
	answer, err := client.ExecuteTasks(ctx, task)
	if err != nil || answer == nil {
		return errUnsure
	}
	if len(answer.LSIssueNewTask) > 0 {
		tasks := make([]socket.Task, len(answer.LSIssueNewTask))
		for i, next := range answer.LSIssueNewTask {
			tasks[i] = next
		}
		if more, err := client.ExecuteTasks(ctx, tasks...); err != nil {
			return errUnsure
		} else if more != nil {
			answer = more
		}
	}
	if len(answer.LSVerifyThreadExists)+len(answer.LSDeleteThenInsertThread)+len(answer.LSUpdateOrInsertThread) > 0 {
		done := make(chan struct{})
		b.later(func() {
			b.table(client, answer)
			close(done)
		})
		select {
		case <-done:
		case <-ctx.Done():
			return errors.New("Not sent: still is busy loading chats. Try again")
		}
	}
	return nil
}

// about is the message that a reply, reaction, or delete refers to.
func (b *bridge) about(ctx context.Context, r pipe.Request, room int64) (string, error) {
	for _, t := range []*pipe.Target{r.Reply, r.React, r.Delete, r.Edit} {
		if t == nil {
			continue
		}
		id := messageID(t.ID)
		m, err := b.saved.message(ctx, t.ID)
		if err != nil {
			return "", err
		}
		if m == nil {
			if m, err = b.saved.message(ctx, id); err != nil {
				return "", err
			}
		}
		if m != nil && m.room == room {
			if (r.Delete != nil || r.Edit != nil) && m.sender != b.own() {
				return "", errOld
			}
			return m.base, nil
		}
		// A reaction can name the message itself when the row was not kept.
		if r.React != nil && (strings.HasPrefix(id, fmt.Sprintf("$fb/e/%d/", room)) || strings.HasPrefix(id, "$fb/m/")) {
			return id, nil
		}
		return "", errOld
	}
	return "", nil
}

// messageID drops the photo number still adds after the network's own id.
func messageID(id string) string {
	at := strings.LastIndex(id, "+")
	if at <= strings.LastIndex(id, "/") {
		return id
	}
	if n := id[at+1:]; n != "" && strings.Trim(n, "0123456789") == "" {
		return id[:at]
	}
	return id
}

// picture leaves out gifs, which Messenger shows only as a kind of video.
func picture(f *pipe.File) bool { return f.Image && f.Mime != "image/gif" }

func (b *bridge) sendPlain(ctx context.Context, r pipe.Request, room int64, target string) error {
	client, _ := b.clients()
	if client == nil || client.WaitUntilCanSendMessages(ctx, 10*time.Second) != nil {
		return errOffline
	}
	id, plain := strings.CutPrefix(target, plainID(""))
	if target != "" && !plain {
		return errOld
	}
	now := time.Now().UnixMilli()
	switch {
	case r.React != nil:
		_, err := client.ExecuteTasks(ctx, &socket.SendReactionTask{
			ThreadKey: room, TimestampMs: now, MessageID: id, Reaction: bare(r.Emoji), ActorID: b.own(), SyncGroup: 1, SendAttribution: table.MESSENGER_INBOX_IN_THREAD,
		})
		if err != nil {
			return errUnsure
		}
		if event, err := b.reaction(ctx, room, target, b.own(), now, r.Emoji); err == nil {
			b.deliver([]object{event}, nil, nil)
		}
		return nil
	case r.Edit != nil:
		id, plain := strings.CutPrefix(target, plainID(""))
		if !plain || id == "" {
			return errOld
		}
		answer, err := client.ExecuteTasks(ctx, &socket.EditMessageTask{MessageID: id, Text: r.Text})
		if err != nil || answer == nil {
			return errUnsure
		}
		when, version, body := time.Now().UnixMilli(), time.Now().UnixMilli(), r.Text
		for _, done := range answer.LSEditMessage {
			if done.MessageID == id && done.Text != "" {
				body = done.Text
				if done.EditCount > 0 {
					version = done.EditCount
				}
			}
		}
		b.deliver([]object{edit(room, target, b.own(), when, version, body)}, nil, nil)
		return nil
	case r.Delete != nil:
		if _, err := client.ExecuteTasks(ctx, &socket.DeleteMessageTask{MessageId: id}); err != nil {
			return errUnsure
		}
		_ = b.saved.forget(ctx, target)
		b.deliver([]object{deletion(room, target, b.own())}, nil, nil)
		return nil
	}
	task := plainTask(r, room, id)
	if r.File != nil {
		up, err := client.GetHTTP().SendMercuryUploadRequest(ctx, room, &httpclient.MercuryUploadMedia{Filename: r.File.Name, MimeType: r.File.Mime, MediaData: r.File.Data})
		if err != nil || up.Payload.RealMetadata == nil || up.Payload.RealMetadata.GetFbId() == 0 {
			return errors.New("Not sent: the file did not upload")
		}
		task.SendType, task.AttachmentFBIds = table.MEDIA, []int64{up.Payload.RealMetadata.GetFbId()}
	}
	sent, err := b.confirm(ctx, client, task)
	if err != nil {
		return err
	}
	h := header{id: plainID(sent), reply: target, room: room, sender: b.own(), sent: now}
	if r.Timer > 0 {
		h.expires = now + int64(r.Timer)*1000
	}
	if echo, err := b.message(ctx, h, echoOf(r)); err == nil {
		b.deliver(echo, nil, nil)
	}
	return nil
}

// plainTask sends a message and nothing else. The library's own version also marks the chat as read.
func plainTask(r pipe.Request, room int64, reply string) *socket.SendMessageTask {
	task := &socket.SendMessageTask{
		ThreadId: room, Otid: methods.GenerateEpochID(), Source: table.MESSENGER_INBOX_IN_THREAD, InitiatingSource: table.FACEBOOK_INBOX,
		SendType: table.TEXT, SyncGroup: 1, Text: r.Text,
	}
	if reply != "" {
		task.ReplyMetaData = &socket.ReplyMetaData{ReplyMessageId: reply, ReplySourceType: 1}
	}
	return task
}

// confirm returns the id Facebook gave the message.
func (b *bridge) confirm(ctx context.Context, client *messagix.Client, task *socket.SendMessageTask) (string, error) {
	answer, err := client.ExecuteTasks(ctx, task)
	if err != nil || answer == nil {
		return "", errUnsure
	}
	for _, done := range answer.LSReplaceOptimsiticMessage {
		if done.OfflineThreadingId == strconv.FormatInt(task.Otid, 10) && done.MessageId != "" {
			return done.MessageId, nil
		}
	}
	if len(answer.LSMarkOptimisticMessageFailed) > 0 {
		return "", errors.New("Not sent: Facebook refused it. Open facebook.com to see why")
	}
	return "", errUnsure
}

// echoOf shows what was just sent, because it may not come back.
func echoOf(r pipe.Request) []part {
	if r.File == nil {
		return []part{{content: text(r.Text)}}
	}
	if r.File.Voice {
		voice := media("m.audio", "voice message", file{})
		delete(voice.content, "filename")
		voice.content["org.matrix.msc3245.voice"] = object{}
		voice.content["info"] = object{"duration": r.File.Seconds * 1000, "mimetype": r.File.Mime}
		return []part{voice}
	}
	if !r.File.Image {
		return []part{media("m.file", r.File.Name, file{})}
	}
	photo := media("m.image", "photo", file{})
	photo.preview = func(context.Context) []byte { return r.File.Thumb }
	return []part{photo}
}

func bare(emoji string) string { return strings.ReplaceAll(emoji, "️", "") }

func (b *bridge) sendSecret(ctx context.Context, r pipe.Request, room int64, group bool, target string) error {
	_, client := b.clients()
	if client == nil || !client.IsLoggedIn() {
		return b.secretOffline()
	}
	chat := types.NewJID(strconv.FormatInt(room, 10), types.MessengerServer)
	if group {
		chat.Server = types.GroupServer
	}
	var key *waCommon.MessageKey
	if target != "" {
		if key = b.keyOf(target, chat); key == nil {
			return errOld
		}
	}
	var up *whatsmeow.UploadResponse
	if r.File != nil {
		kind := whatsmeow.MediaDocument
		if r.File.Voice {
			kind = whatsmeow.MediaAudio
		} else if picture(r.File) {
			kind = whatsmeow.MediaImage
		}
		done, err := client.Upload(ctx, r.File.Data, kind)
		if err != nil {
			return errors.New("Not sent: the file did not upload")
		}
		up = &done
	}
	msg, about, err := compose(r, key, target, up)
	if err != nil {
		return errors.New("still cannot send this")
	}
	sent, err := client.SendFBMessage(ctx, chat, msg, about, whatsmeow.SendRequestExtra{ID: strconv.FormatInt(methods.GenerateEpochID(), 10)})
	if err != nil {
		return errUnsure
	}
	// Messenger does not send a device its own messages, so still is told here.
	echo := &events.FBMessage{
		Message: msg, FBApplication: &waMsgApplication.MessageApplication{Metadata: about},
		Info: types.MessageInfo{ID: sent.ID, Timestamp: sent.Timestamp, MessageSource: types.MessageSource{
			Chat: chat, Sender: types.NewJID(strconv.FormatInt(b.own(), 10), types.MessengerServer), IsFromMe: true, IsGroup: group,
		}},
	}
	if found, err := b.secretMessage(ctx, echo); err == nil {
		b.deliver(found, nil, nil)
	}
	return nil
}

func wrap(content *waConsumerApplication.ConsumerApplication_Content) *waConsumerApplication.ConsumerApplication {
	return &waConsumerApplication.ConsumerApplication{Payload: &waConsumerApplication.ConsumerApplication_Payload{
		Payload: &waConsumerApplication.ConsumerApplication_Payload_Content{Content: content},
	}}
}

// compose builds an encrypted message. key and target are the message it refers to.
func compose(r pipe.Request, key *waCommon.MessageKey, target string, up *whatsmeow.UploadResponse) (*waConsumerApplication.ConsumerApplication, *waMsgApplication.MessageApplication_Metadata, error) {
	about := &waMsgApplication.MessageApplication_Metadata{}
	content := &waConsumerApplication.ConsumerApplication_Content{}
	switch {
	case r.React != nil:
		content.Content = &waConsumerApplication.ConsumerApplication_Content_ReactionMessage{ReactionMessage: &waConsumerApplication.ConsumerApplication_ReactionMessage{
			Key: key, Text: proto.String(bare(r.Emoji)), SenderTimestampMS: proto.Int64(time.Now().UnixMilli()),
		}}
		return wrap(content), about, nil
	case r.Edit != nil:
		content.Content = &waConsumerApplication.ConsumerApplication_Content_EditMessage{EditMessage: &waConsumerApplication.ConsumerApplication_EditMessage{
			Key: key, Message: &waCommon.MessageText{Text: proto.String(r.Text)}, TimestampMS: proto.Int64(time.Now().UnixMilli()),
		}}
		return wrap(content), about, nil
	case r.Delete != nil:
		return &waConsumerApplication.ConsumerApplication{Payload: &waConsumerApplication.ConsumerApplication_Payload{
			Payload: &waConsumerApplication.ConsumerApplication_Payload_ApplicationData{ApplicationData: &waConsumerApplication.ConsumerApplication_ApplicationData{
				ApplicationContent: &waConsumerApplication.ConsumerApplication_ApplicationData_Revoke{Revoke: &waConsumerApplication.ConsumerApplication_RevokeMessage{Key: key}},
			}},
		}}, about, nil
	}
	if r.Reply != nil {
		writer := strings.Split(target, "/")[3]
		about.QuotedMessage = &waMsgApplication.MessageApplication_Metadata_QuotedMessage{
			StanzaID: key.ID, Participant: proto.String(types.NewJID(writer, types.MessengerServer).String()),
		}
	}
	if r.Timer > 0 {
		about.Ephemeral = &waMsgApplication.MessageApplication_Metadata_ChatEphemeralSetting{ChatEphemeralSetting: &waMsgApplication.MessageApplication_EphemeralSetting{
			EphemeralExpiration: proto.Uint32(r.Timer), EphemeralityType: waMsgApplication.MessageApplication_EphemeralSetting_UNKNOWN.Enum(),
		}}
	}
	words := &waCommon.MessageText{Text: proto.String(r.Text)}
	if r.File == nil {
		content.Content = &waConsumerApplication.ConsumerApplication_Content_MessageText{MessageText: words}
		return wrap(content), about, nil
	}
	w, h := max(r.File.W, 1), max(r.File.H, 1)
	if longest := max(w, h); longest > 400 {
		w, h = max(w*400/longest, 1), max(h*400/longest, 1)
	}
	transport := &waMediaTransport.WAMediaTransport{
		Integral: &waMediaTransport.WAMediaTransport_Integral{
			FileSHA256: up.FileSHA256, MediaKey: up.MediaKey, FileEncSHA256: up.FileEncSHA256, DirectPath: &up.DirectPath, MediaKeyTimestamp: proto.Int64(time.Now().Unix()),
		},
		Ancillary: &waMediaTransport.WAMediaTransport_Ancillary{
			FileLength: proto.Uint64(uint64(len(r.File.Data))), Mimetype: &r.File.Mime, ObjectID: &up.ObjectID,
			// Phones do not show the file without this.
			Thumbnail: &waMediaTransport.WAMediaTransport_Ancillary_Thumbnail{ThumbnailWidth: proto.Uint32(w), ThumbnailHeight: proto.Uint32(h)},
		},
	}
	if r.File.Voice {
		audio := &waConsumerApplication.ConsumerApplication_AudioMessage{PTT: proto.Bool(true)}
		err := audio.Set(&waMediaTransport.AudioTransport{
			Integral: &waMediaTransport.AudioTransport_Integral{
				Transport: transport, AudioFormat: waMediaTransport.AudioTransport_Integral_OPUS.Enum(),
			},
			Ancillary: &waMediaTransport.AudioTransport_Ancillary{Seconds: proto.Uint32(r.File.Seconds)},
		})
		content.Content = &waConsumerApplication.ConsumerApplication_Content_AudioMessage{AudioMessage: audio}
		return wrap(content), about, err
	}
	if picture(r.File) {
		image := &waConsumerApplication.ConsumerApplication_ImageMessage{Caption: words}
		err := image.Set(&waMediaTransport.ImageTransport{
			Integral:  &waMediaTransport.ImageTransport_Integral{Transport: transport},
			Ancillary: &waMediaTransport.ImageTransport_Ancillary{Width: proto.Uint32(r.File.W), Height: proto.Uint32(r.File.H)},
		})
		content.Content = &waConsumerApplication.ConsumerApplication_Content_ImageMessage{ImageMessage: image}
		return wrap(content), about, err
	}
	document := &waConsumerApplication.ConsumerApplication_DocumentMessage{FileName: &r.File.Name}
	err := document.Set(&waMediaTransport.DocumentTransport{
		Integral: &waMediaTransport.DocumentTransport_Integral{Transport: transport}, Ancillary: &waMediaTransport.DocumentTransport_Ancillary{},
	})
	content.Content = &waConsumerApplication.ConsumerApplication_Content_DocumentMessage{DocumentMessage: document}
	return wrap(content), about, err
}

// secretOffline says why an encrypted message cannot go, when encrypted chats are off.
func (b *bridge) secretOffline() error {
	b.mu.Lock()
	off := b.secretOff != ""
	b.mu.Unlock()
	if off {
		return errors.New("Not sent: encrypted chats are off on this computer for now. Plain chats still work")
	}
	return errOffline
}
