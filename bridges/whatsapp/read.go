package main

import (
	"context"
	"encoding/json"
	"strings"
	"time"

	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"still/pipe"
)

// readElsewhere is what your own phone, or another of your devices, says you read.
func readElsewhere(evt *events.Receipt, r resolver) (pipe.Receipt, bool) {
	read := evt.Type == types.ReceiptTypeRead || evt.Type == types.ReceiptTypeReadSelf || evt.Type == types.ReceiptTypePlayed
	if !evt.IsFromMe || !read || skipChat(evt.Chat) {
		return pipe.Receipt{}, false
	}
	chat := r.canonical(evt.Chat)
	out := pipe.Receipt{Room: roomID(chat), Mine: true}
	for _, id := range evt.MessageIDs {
		out.IDs = append(out.IDs, eventID(chat, id))
	}
	return out, true
}

// markedElsewhere is "Mark as read" in the phone's chat list.
func markedElsewhere(evt *events.MarkChatAsRead, r resolver) (pipe.Receipt, bool) {
	if !evt.Action.GetRead() || skipChat(evt.JID) {
		return pipe.Receipt{}, false
	}
	upto := evt.Timestamp.UnixMilli()
	if last := evt.Action.GetMessageRange().GetLastMessageTimestamp(); last > 0 {
		upto = last*1000 + 999
	}
	return pipe.Receipt{Room: roomID(r.canonical(evt.JID)), Mine: true, Upto: upto}, true
}

// reading is messages from other people that a person saw in one chat.
type reading struct {
	N        uint64         `json:"n"`
	Chat     string         `json:"chat"`
	Messages []*pipe.Target `json:"messages"`
}

// parseReading groups the message ids by who wrote them, as WhatsApp wants them.
func parseReading(r reading) (types.JID, map[types.JID][]types.MessageID, bool) {
	if !strings.HasPrefix(r.Chat, "!wa/") {
		return types.EmptyJID, nil, false
	}
	chat, err := types.ParseJID(strings.TrimPrefix(r.Chat, "!wa/"))
	if err != nil || chat.User == "" || !conversation(chat) {
		return types.EmptyJID, nil, false
	}
	by := map[types.JID][]types.MessageID{}
	for _, m := range r.Messages {
		if m == nil || m.Mine || m.Message() == "" {
			continue
		}
		sender, err := types.ParseJID(strings.TrimPrefix(m.Sender, "@wa/"))
		if err == nil && sender.User != "" {
			by[sender.ToNonAD()] = append(by[sender.ToNonAD()], m.Message())
		}
	}
	return chat, by, len(by) > 0
}

// tellRead tells WhatsApp what was read in still. still asks for this only when
// the person turned it on, and this is the only place that does it.
func (b *bridge) tellRead() {
	hidden := map[types.JID]bool{}
	for line := range pipe.Reads {
		var r reading
		if json.Unmarshal([]byte(line), &r) != nil {
			continue
		}
		// What can never be told counts as done. After a failure still asks again, because
		// WhatsApp takes the same receipt twice.
		done := true
		if chat, by, ok := parseReading(r); ok {
			done = b.client.IsLoggedIn() && b.markRead(chat, by, hidden)
		}
		emit(object{"type": "read", "n": r.N, "done": done})
	}
}

// markRead returns false when it is worth trying again. hidden remembers which
// groups name people by their hidden ids.
func (b *bridge) markRead(chat types.JID, by map[types.JID][]types.MessageID, hidden map[types.JID]bool) bool {
	ctx, cancel := context.WithTimeout(b.ctx, time.Minute)
	defer cancel()
	// The library sends blue ticks when it cannot learn whether they are off, so without an answer nothing goes.
	settings, err := b.client.TryFetchPrivacySettings(ctx, false)
	if err != nil {
		return false
	}
	if settings.ReadReceipts != types.PrivacySettingAll && settings.ReadReceipts != types.PrivacySettingNone {
		return true
	}
	dest := b.reactionDestination(ctx, botAddress(chat))
	if _, known := hidden[chat]; !known && chat.Server == types.GroupServer {
		group, err := b.client.GetGroupInfo(ctx, chat)
		if err != nil {
			return false
		}
		hidden[chat] = group.AddressingMode == types.AddressingModeLID
	}
	for sender, ids := range by {
		if hidden[chat] && sender.Server == types.DefaultUserServer {
			if lid, err := b.client.Store.LIDs.GetLIDForPN(ctx, sender); err == nil && !lid.IsEmpty() {
				sender = lid.ToNonAD()
			}
		}
		if b.client.MarkRead(ctx, ids, time.Now(), dest, sender) != nil {
			return false
		}
	}
	return true
}
