package main

import (
	"encoding/json"
	"strings"
	"time"

	"go.mau.fi/whatsmeow/types"
	"still/pipe"
)

// resending names the message after one whose media has no key.
type resending struct {
	Chat   string `json:"chat"`
	ID     string `json:"id"`
	TS     int64  `json:"ts"`
	FromMe bool   `json:"from_me"`
}

// historyCount is what whatsmeow recommends for one request.
const historyCount = 50

// parseResending accepts only a direct or group chat, a plain message id, and a time.
func parseResending(line string) (*types.MessageInfo, bool) {
	var r resending
	if json.Unmarshal([]byte(line), &r) != nil || r.TS <= 0 || r.ID == "" || strings.ContainsAny(r.ID, "/ ") {
		return nil, false
	}
	chat, err := types.ParseJID(strings.TrimPrefix(r.Chat, "!wa/"))
	if !strings.HasPrefix(r.Chat, "!wa/") || err != nil || skipChat(chat) || chat.IsBot() {
		return nil, false
	}
	return &types.MessageInfo{
		MessageSource: types.MessageSource{Chat: chat, IsFromMe: r.FromMe, IsGroup: chat.Server == types.GroupServer},
		ID:            types.MessageID(r.ID),
		Timestamp:     time.UnixMilli(r.TS),
	}, true
}

// resendHistory asks the phone for the messages before the one still names. They come
// back as history, and their media keys are saved like any others.
func (b *bridge) resendHistory() {
	asked := map[types.JID]time.Time{}
	for line := range pipe.Resends {
		info, ok := parseResending(line)
		if !ok || !b.client.IsLoggedIn() || time.Since(asked[info.Chat]) < 10*time.Minute {
			continue
		}
		asked[info.Chat] = time.Now()
		_, _ = b.client.SendPeerMessage(b.ctx, b.client.BuildHistorySyncRequest(info, historyCount))
	}
}
