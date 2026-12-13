// Package convert turns Signal ids and text into the events still already stores.
// It does not import signalmeow, so its tests run without libsignal.
package convert

import (
	"strings"

	"still/pipe"
)

// DirectRoom is a chat with one person, addressed by their account id.
func DirectRoom(aci string) (string, bool) {
	if !uuid(aci) {
		return "", false
	}
	return "!sg/" + aci, true
}

// GroupRoom is a group. The id is the base64 Signal already uses, which can contain a slash.
func GroupRoom(id string) (string, bool) {
	if id == "" {
		return "", false
	}
	for _, r := range id {
		if !(r == '+' || r == '/' || r == '=' || (r >= 'A' && r <= 'Z') || (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9')) {
			return "", false
		}
	}
	return "!sg/g/" + id, true
}

// DirectACI is the account id in a direct chat, or nothing for a group or a bad id.
func DirectACI(chat string) (string, bool) {
	rest, ok := strings.CutPrefix(chat, "!sg/")
	if !ok || strings.Contains(rest, "/") || !uuid(rest) {
		return "", false
	}
	return rest, true
}

// Sender is how still tells one person from another.
func Sender(aci string) (string, bool) {
	if !uuid(aci) {
		return "", false
	}
	return "@sg/" + aci, true
}

// DisplayName prefers the name from the phone's address book, then the profile, then the number.
func DisplayName(contact, nickname, profile, e164 string) string {
	for _, name := range []string{contact, nickname, profile, e164} {
		name = strings.TrimSpace(name)
		if name != "" {
			return name
		}
	}
	return ""
}

// Text is one message still can show. ts is milliseconds.
func Text(room, sender, name, body string, ts int64) pipe.Object {
	return pipe.Object{
		"event_id":         "$" + strings.TrimPrefix(room, "!") + "/" + itoa(ts),
		"room_id":          room,
		"sender":           sender,
		"origin_server_ts": ts,
		"type":             "m.room.message",
		"still.name":       name,
		"content":          pipe.Object{"msgtype": "m.text", "body": body},
	}
}

func uuid(s string) bool {
	// 8-4-4-4-12 hex, which is all an account id is.
	parts := strings.Split(s, "-")
	if len(parts) != 5 {
		return false
	}
	want := []int{8, 4, 4, 4, 12}
	for i, part := range parts {
		if len(part) != want[i] {
			return false
		}
		for _, r := range part {
			if !((r >= '0' && r <= '9') || (r >= 'a' && r <= 'f') || (r >= 'A' && r <= 'F')) {
				return false
			}
		}
	}
	return true
}

func itoa(n int64) string {
	if n == 0 {
		return "0"
	}
	neg := n < 0
	if neg {
		n = -n
	}
	var buf [20]byte
	i := len(buf)
	for n > 0 {
		i--
		buf[i] = byte('0' + n%10)
		n /= 10
	}
	if neg {
		i--
		buf[i] = '-'
	}
	return string(buf[i:])
}
