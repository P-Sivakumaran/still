package main

import (
	"encoding/json"
	"fmt"
	"strconv"
	"strings"
	"time"

	"still/pipe"
)

const me = "@sx/me"

// shortcut: a reply is sent as plain text, and groups, files, and calls are skipped until a later box.

func receiptsOff(userID int64) (string, string) {
	return fmt.Sprintf("/_set receipts contacts %d off clear_overrides=on", userID),
		fmt.Sprintf("/_set receipts groups %d off clear_overrides=on", userID)
}

func sendCmd(contact int64, text string) (string, error) {
	msg := textMsg{}
	msg.Content.Type = "text"
	msg.Content.Text = text
	body, err := json.Marshal([]textMsg{msg})
	if err != nil {
		return "", err
	}
	return fmt.Sprintf("/_send @%d json %s", contact, body), nil
}

type textMsg struct {
	Content struct {
		Type string `json:"type"`
		Text string `json:"text"`
	} `json:"msgContent"`
}

func contactOf(chat string) (int64, bool) {
	rest, ok := strings.CutPrefix(chat, "!sx/")
	if !ok || rest == "" || strings.Contains(rest, "/") {
		return 0, false
	}
	id, err := strconv.ParseInt(rest, 10, 64)
	if err != nil || id <= 0 {
		return 0, false
	}
	return id, true
}

func canSend(req pipe.Request, err error) bool {
	if err != nil || req.File != nil || req.React != nil || req.Delete != nil || req.Edit != nil {
		return false
	}
	if strings.TrimSpace(req.Text) == "" {
		return false
	}
	_, ok := contactOf(req.Chat)
	return ok
}

type sxMsg struct {
	Type    string    `json:"type"`
	Items   []sxItem  `json:"chatItems"`
	Gone    []sxGone  `json:"chatItemDeletions"`
	Contact sxContact `json:"contact"`
}

type sxGone struct {
	Item sxItem `json:"deletedChatItem"`
}

type sxItem struct {
	Info struct {
		Type    string    `json:"type"`
		Contact sxContact `json:"contact"`
	} `json:"chatInfo"`
	Item struct {
		Dir struct {
			Type string `json:"type"`
		} `json:"chatDir"`
		Meta struct {
			ID   int64           `json:"itemId"`
			Ts   json.RawMessage `json:"itemTs"`
			Text string          `json:"itemText"`
			// Timed is set on a message that disappears. DeleteAt comes once its time runs.
			Timed *struct {
				Seconds  int64           `json:"ttl"`
				DeleteAt json.RawMessage `json:"deleteAt"`
			} `json:"itemTimed"`
		} `json:"meta"`
		Content struct {
			Type string `json:"type"`
			Msg  struct {
				Type string `json:"type"`
				Text string `json:"text"`
			} `json:"msgContent"`
		} `json:"content"`
	} `json:"chatItem"`
}

type sxContact struct {
	ID      int64  `json:"contactId"`
	Local   string `json:"localDisplayName"`
	Profile struct {
		Name string `json:"displayName"`
	} `json:"profile"`
}

// batchOf turns one socket reply into a still batch. The kind is "contact" or "text".
func batchOf(raw []byte) (pipe.Object, string) {
	var msg sxMsg
	if json.Unmarshal(raw, &msg) != nil {
		return nil, ""
	}
	switch msg.Type {
	case "contactConnected", "contactSndReady":
		if msg.Contact.ID <= 0 {
			return nil, ""
		}
		return contactBatch(msg.Contact), "contact"
	case "newChatItems":
		events := []pipe.Object{}
		rooms := pipe.Object{}
		for _, item := range msg.Items {
			ev, room, name := oneText(item)
			if ev == nil {
				continue
			}
			events = append(events, ev)
			if name != "" {
				rooms[room] = name
			}
		}
		if len(events) == 0 {
			return nil, ""
		}
		batch := pipe.Object{"me": me, "events": events}
		if len(rooms) > 0 {
			batch["rooms"] = rooms
		}
		return batch, "text"
	case "chatItemsDeleted":
		events := []pipe.Object{}
		for _, gone := range msg.Gone {
			if ev := deletion(gone.Item); ev != nil {
				events = append(events, ev)
			}
		}
		if len(events) == 0 {
			return nil, ""
		}
		return pipe.Object{"me": me, "events": events}, "text"
	default:
		return nil, ""
	}
}

// deletion takes a message out of still. SimpleX has checked who asked, or that its time was up.
func deletion(item sxItem) pipe.Object {
	id, message := item.Info.Contact.ID, item.Item.Meta.ID
	if item.Info.Type != "direct" || id <= 0 || message <= 0 {
		return nil
	}
	target := fmt.Sprintf("$sx/%d/%d", id, message)
	return pipe.Object{
		"type":        "m.room.redaction",
		"event_id":    target + "/deleted",
		"room_id":     fmt.Sprintf("!sx/%d", id),
		"sender":      fmt.Sprintf("@sx/%d", id),
		"redacts":     target,
		"still.admin": true,
	}
}

// ends is when a disappearing message goes, in milliseconds, or 0 for one that stays. SimpleX
// starts the clock of a message you got when you read it. still never says you did, so it
// counts from now, when the message is saved.
func ends(item sxItem, now time.Time) int64 {
	timed := item.Item.Meta.Timed
	if timed == nil {
		return 0
	}
	if at, ok := parseTime(timed.DeleteAt); ok {
		return at.UnixMilli()
	}
	if timed.Seconds <= 0 {
		return 0
	}
	return now.Add(time.Duration(timed.Seconds) * time.Second).UnixMilli()
}

func contactBatch(c sxContact) pipe.Object {
	room := fmt.Sprintf("!sx/%d", c.ID)
	return pipe.Object{
		"me":     me,
		"events": []pipe.Object{},
		"rooms":  pipe.Object{room: label(c)},
	}
}

func oneText(item sxItem) (pipe.Object, string, string) {
	if item.Info.Type != "direct" || item.Info.Contact.ID <= 0 {
		return nil, "", ""
	}
	dir := item.Item.Dir.Type
	if dir != "directSnd" && dir != "directRcv" {
		return nil, "", ""
	}
	kind := item.Item.Content.Type
	if kind != "sndMsgContent" && kind != "rcvMsgContent" || item.Item.Content.Msg.Type != "text" {
		return nil, "", ""
	}
	text := item.Item.Content.Msg.Text
	if strings.TrimSpace(text) == "" {
		text = item.Item.Meta.Text
	}
	if strings.TrimSpace(text) == "" || item.Item.Meta.ID <= 0 {
		return nil, "", ""
	}
	id := item.Info.Contact.ID
	room := fmt.Sprintf("!sx/%d", id)
	sender := fmt.Sprintf("@sx/%d", id)
	name := label(item.Info.Contact)
	shown := name
	if dir == "directSnd" {
		sender = me
		name = "me"
		shown = ""
	}
	content := pipe.Object{"msgtype": "m.text", "body": text}
	event := pipe.Object{
		"type":             "m.room.message",
		"event_id":         fmt.Sprintf("$sx/%d/%d", id, item.Item.Meta.ID),
		"room_id":          room,
		"sender":           sender,
		"origin_server_ts": when(item.Item.Meta.Ts),
		"still.name":       name,
		"content":          content,
	}
	if end := ends(item, time.Now()); end > 0 {
		event["still.expires_ts"] = end
		content["com.beeper.disappearing_timer"] = pipe.Object{"type": "after_send"}
	}
	return event, room, shown
}

func label(c sxContact) string {
	if s := strings.TrimSpace(c.Profile.Name); s != "" {
		return s
	}
	if s := strings.TrimSpace(c.Local); s != "" {
		return s
	}
	return "SimpleX"
}

func when(raw json.RawMessage) int64 {
	if t, ok := parseTime(raw); ok {
		return t.UnixMilli()
	}
	return time.Now().UnixMilli()
}

func parseTime(raw json.RawMessage) (time.Time, bool) {
	var s string
	if json.Unmarshal(raw, &s) == nil {
		for _, layout := range []string{time.RFC3339Nano, time.RFC3339} {
			if t, err := time.Parse(layout, s); err == nil {
				return t, true
			}
		}
	}
	return time.Time{}, false
}

func userID(raw []byte) (int64, bool) {
	var msg struct {
		User struct {
			ID int64 `json:"userId"`
		} `json:"user"`
	}
	if json.Unmarshal(raw, &msg) != nil || msg.User.ID <= 0 {
		return 0, false
	}
	return msg.User.ID, true
}

func fullLink(raw []byte) string {
	var msg struct {
		Link struct {
			Full string `json:"connFullLink"`
		} `json:"connLinkInvitation"`
	}
	if json.Unmarshal(raw, &msg) != nil {
		return ""
	}
	return strings.TrimSpace(msg.Link.Full)
}

func respType(raw []byte) string {
	var msg struct {
		Type string `json:"type"`
	}
	_ = json.Unmarshal(raw, &msg)
	return msg.Type
}
