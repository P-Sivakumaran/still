package main

import (
	"context"
	"errors"
	"strconv"
	"time"
	"unsafe"

	"go.mau.fi/mautrix-meta/pkg/messagix/securehistory"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waMsgApplication"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"
)

// liveBackup is the real backup. Tests do not construct it.
type liveBackup struct{ b *bridge }

// enroll adds this Mac to the backup. The PIN and the recovery code are wiped
// before it returns. The enrolled device stays in the encrypted session file,
// so reading later does not enroll again.
func (l liveBackup) enroll(ctx context.Context, pin []byte) (*int, error) {
	b := l.b
	plain, secret := b.clients()
	if plain == nil || !plain.IsAuthenticatedAndLoaded() || secret == nil || secret.Store == nil || secret.Store.IdentityKey == nil {
		return nil, errors.New("Messenger is not ready for encrypted history")
	}
	history := plain.GetSecureHistoryClient()
	backup, err := history.GetBackup(ctx)
	if err != nil {
		return nil, err
	}
	if len(pin) == 0 {
		return nil, errors.New("empty recovery PIN")
	}
	// The library takes a string. This one shares the PIN's bytes instead of copying them, so
	// wiping the bytes wipes it too. The library does not keep the string past this call.
	recovery, err := history.RecoverPIN(ctx, backup, unsafe.String(&pin[0], len(pin)))
	if err != nil {
		var denied *securehistory.RecoveryError
		if errors.As(err, &denied) {
			return denied.AttemptsRemaining, err
		}
		return nil, err
	}
	code := recovery.Code
	recovery.Code = nil
	defer func() {
		for i := range code {
			code[i] = 0
		}
	}()
	virtual, err := history.GetVirtualDevice(ctx, backup, b.own(), code)
	for i := range code {
		code[i] = 0
	}
	if err != nil {
		return nil, err
	}
	epochs, err := virtual.DeriveEpochs()
	if err != nil {
		return nil, err
	}
	enrollment, err := virtual.PrepareDevice(backup.ID, history.RegistrationID, secret.Store.IdentityKey, epochs)
	if err != nil {
		return nil, err
	}
	device, err := history.AddDevice(ctx, enrollment)
	if err != nil {
		return nil, err
	}
	return nil, b.saved.setHistoryDevice(ctx, device)
}

func (l liveBackup) read(ctx context.Context, thread chat) ([]*events.FBMessage, error) {
	b := l.b
	plain, _ := b.clients()
	if plain == nil || !plain.IsAuthenticatedAndLoaded() {
		return nil, errors.New("Messenger is not ready for encrypted history")
	}
	device, err := b.saved.historyDevice(ctx)
	if err != nil {
		return nil, err
	} else if device == nil {
		return nil, errors.New("this Mac is not in the backup")
	}
	history := plain.GetSecureHistoryClient()
	id := strconv.FormatInt(thread.room, 10)
	group := thread.kind == 16
	stamp := time.Now().Add(time.Minute).UnixMilli()
	var found []*events.FBMessage
	for range 20 {
		span, err := history.FetchMessages(ctx, device, id, true, stamp, 50)
		if err != nil {
			return nil, err
		}
		if span.Epochs != nil {
			device, err = device.WithEpochs(span.Epochs)
			if err != nil {
				return nil, err
			}
			if err = b.saved.setHistoryDevice(ctx, device); err != nil {
				return nil, err
			}
		}
		for _, message := range span.Decrypt(ctx, device, id, b.own(), group) {
			if evt := archiveEvent(message, thread.room, b.own(), group); evt != nil {
				found = append(found, evt)
			}
		}
		if span.Range == nil || span.Range.HasMoreBefore == nil || !*span.Range.HasMoreBefore || span.Range.Before >= stamp {
			break
		}
		stamp = span.Range.Before
	}
	return found, nil
}

// archiveEvent turns one stored message into the shape a live message already uses.
func archiveEvent(message *securehistory.DecryptedMessage, room, self int64, group bool) *events.FBMessage {
	if message == nil || message.Message == nil || message.Message.Message == nil {
		return nil
	}
	raw := message.Message.Message.GetEncryptedTransportMessage()
	if len(raw) == 0 {
		return nil
	}
	var application waMsgApplication.MessageApplication
	if proto.Unmarshal(raw, &application) != nil {
		return nil
	}
	decoded, err := whatsmeow.DecodeFBApplication(&application)
	if err != nil {
		return nil
	}
	meta := message.Message.Message.GetMetadata()
	if meta == nil || !cleanID.MatchString(meta.GetMessageID()) {
		return nil
	}
	sender, err := types.ParseJID(meta.GetSenderID())
	if err != nil || sender.UserInt() == 0 {
		sender = types.NewJID(meta.GetSenderID(), types.MessengerServer)
	}
	if sender.UserInt() == 0 {
		return nil
	}
	server := types.MessengerServer
	if group {
		server = types.GroupServer
	}
	decoded.Info = types.MessageInfo{
		MessageSource: types.MessageSource{
			Chat:     types.NewJID(strconv.FormatInt(room, 10), server),
			Sender:   sender,
			IsFromMe: int64(sender.UserInt()) == self,
			IsGroup:  group,
		},
		ID:        meta.GetMessageID(),
		Timestamp: time.UnixMilli(message.Message.TimestampMS),
	}
	return &decoded
}
