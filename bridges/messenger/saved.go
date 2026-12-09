package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strconv"
	"time"

	"go.mau.fi/mautrix-meta/pkg/messagix/securehistory"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
)

// saved is still's part of the encrypted session file. The keys for encrypted
// chats are in whatsmeow's tables, in the same file.
type saved struct{ db *sql.DB }

// chat is one Messenger thread. A person can have two, from before and after
// their chat was encrypted. Both share a room, which is the encrypted one's id.
type chat struct {
	key, room int64
	kind      table.ThreadType
	// request is a message request, which stays on the phone.
	request bool
	// seen is the time of the newest message still has.
	seen int64
}

func openSaved(ctx context.Context, db *sql.DB) (saved, error) {
	_, err := db.ExecContext(ctx, `
		CREATE TABLE IF NOT EXISTS login (one INTEGER PRIMARY KEY CHECK (one = 1), cookies TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS chats (key INTEGER PRIMARY KEY, room INTEGER NOT NULL, kind INTEGER NOT NULL, request INTEGER NOT NULL, seen INTEGER NOT NULL);
		CREATE TABLE IF NOT EXISTS moved (key INTEGER PRIMARY KEY, room INTEGER NOT NULL);
		CREATE TABLE IF NOT EXISTS names (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS messages (event_id TEXT PRIMARY KEY, base TEXT NOT NULL, room INTEGER NOT NULL, sender INTEGER NOT NULL, expires INTEGER NOT NULL, url TEXT NOT NULL, kind TEXT NOT NULL, media BLOB);
		CREATE INDEX IF NOT EXISTS messages_base ON messages (base);
		CREATE TABLE IF NOT EXISTS held (n INTEGER PRIMARY KEY, room INTEGER NOT NULL, since INTEGER NOT NULL, event TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS history (one INTEGER PRIMARY KEY CHECK (one = 1), device TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS history_read (room INTEGER PRIMARY KEY);
		CREATE TABLE IF NOT EXISTS unregistered (one INTEGER PRIMARY KEY CHECK (one = 1));
		CREATE TABLE IF NOT EXISTS unauthorized (one INTEGER PRIMARY KEY CHECK (one = 1));`)
	s := saved{db}
	if err == nil {
		err = s.forgetExpired(ctx)
	}
	return s, err
}

// one reads a single row, and leaves the values alone when there is none.
func (s saved) one(ctx context.Context, into []any, query string, args ...any) (bool, error) {
	err := s.db.QueryRowContext(ctx, query, args...).Scan(into...)
	if errors.Is(err, sql.ErrNoRows) {
		return false, nil
	}
	return err == nil, err
}

func (s saved) do(ctx context.Context, query string, args ...any) error {
	_, err := s.db.ExecContext(ctx, query, args...)
	return err
}

func (s saved) login(ctx context.Context) (login string, err error) {
	_, err = s.one(ctx, []any{&login}, "SELECT cookies FROM login")
	return
}

// setLogin writes only when the login changed.
func (s saved) setLogin(ctx context.Context, login string) error {
	return s.do(ctx, `INSERT INTO login VALUES (1, ?1) ON CONFLICT(one) DO UPDATE SET cookies = ?1 WHERE cookies <> ?1`, login)
}

func (s saved) chat(ctx context.Context, key int64) (*chat, error) {
	var c chat
	found, err := s.one(ctx, []any{&c.key, &c.room, &c.kind, &c.request, &c.seen}, "SELECT key, room, kind, request, seen FROM chats WHERE key = ?", key)
	if !found {
		return nil, err
	}
	return &c, nil
}

// setChat never turns an encrypted chat back into a plain one.
func (s saved) setChat(ctx context.Context, c chat) error {
	return s.do(ctx, `INSERT INTO chats VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(key) DO UPDATE SET
		room = ?2, kind = CASE WHEN kind IN (15, 16) THEN kind ELSE ?3 END, request = ?4`, c.key, c.room, int64(c.kind), c.request, c.seen)
}

func (s saved) advance(ctx context.Context, key, seen int64) error {
	return s.do(ctx, "UPDATE chats SET seen = ?1 WHERE key = ?2 AND seen < ?1", seen, key)
}

// room describes where a message to a room goes. An encrypted thread, or an
// older one that moved to it, makes the whole room encrypted.
func (s saved) room(ctx context.Context, room int64) (known, secret, group, request bool, err error) {
	var kinds, secrets, groups, requests int
	_, err = s.one(ctx, []any{&kinds, &secrets, &groups, &requests}, `SELECT COUNT(*), CAST(TOTAL(kind IN (15, 16) OR key <> room) AS INTEGER),
		CAST(TOTAL(kind IN (2, 16)) AS INTEGER), CAST(TOTAL(request) AS INTEGER) FROM chats WHERE room = ?`, room)
	return kinds > 0, secrets > 0, groups > 0, requests > 0, err
}

// move joins an older thread to the room of its encrypted one. It is safe to
// repeat, so one that was interrupted is finished the next time.
func (s saved) move(ctx context.Context, key, room int64) error {
	err := s.do(ctx, "INSERT OR REPLACE INTO moved VALUES (?, ?)", key, room)
	for _, name := range []string{"chats", "messages", "held"} {
		if err == nil {
			err = s.do(ctx, "UPDATE "+name+" SET room = ? WHERE room = ?", room, key)
		}
	}
	return err
}

func (s saved) roomOf(ctx context.Context, key int64) (int64, error) {
	room := key
	_, err := s.one(ctx, []any{&room}, "SELECT room FROM moved WHERE key = ?", key)
	return room, err
}

func (s saved) setName(ctx context.Context, id int64, name string) error {
	return s.do(ctx, "INSERT OR REPLACE INTO names VALUES (?, ?)", id, name)
}

func (s saved) name(ctx context.Context, id int64) (string, error) {
	name := "facebook " + strconv.FormatInt(id, 10)
	_, err := s.one(ctx, []any{&name}, "SELECT name FROM names WHERE id = ?", id)
	return name, err
}

// note remembers who wrote a message and how to open its attachment. A newer
// link replaces an old one, which stops working. It returns whether the message is new.
func (s saved) note(ctx context.Context, id, base string, room, sender, expires int64, f file) (bool, error) {
	var old int64
	if _, err := s.one(ctx, []any{&old}, "SELECT sender FROM messages WHERE event_id = ?", id); err != nil {
		return false, err
	}
	return old == 0, s.do(ctx, `INSERT INTO messages VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
		ON CONFLICT(event_id) DO UPDATE SET url = ?6 WHERE ?6 <> ''`, id, base, room, sender, expires, f.url, string(f.kind), f.media)
}

type message struct {
	base         string
	room, sender int64
}

func (s saved) message(ctx context.Context, id string) (*message, error) {
	var m message
	found, err := s.one(ctx, []any{&m.base, &m.room, &m.sender}, "SELECT base, room, sender FROM messages WHERE event_id = ?", id)
	if !found {
		return nil, err
	}
	return &m, nil
}

// forget drops a message and the other photos sent with it.
func (s saved) forget(ctx context.Context, base string) error {
	return s.do(ctx, "DELETE FROM messages WHERE base = ?", base)
}

func (s saved) hold(ctx context.Context, room int64, events []object) error {
	for _, event := range events {
		line, err := json.Marshal(event)
		if err != nil {
			return err
		}
		if err = s.do(ctx, "INSERT INTO held (room, since, event) VALUES (?, ?, ?)", room, time.Now().UnixMilli(), string(line)); err != nil {
			return err
		}
	}
	return nil
}

// ready is what no longer has to wait: Facebook has described the chat, and it is not a request.
func (s saved) ready(ctx context.Context) (last int64, events []object, err error) {
	rows, err := s.db.QueryContext(ctx, `SELECT n, event FROM held WHERE
		EXISTS (SELECT 1 FROM chats WHERE chats.room = held.room AND NOT request)
		ORDER BY n LIMIT 100`)
	if err != nil {
		return 0, nil, err
	}
	defer rows.Close()
	for rows.Next() {
		var line string
		var event object
		if err = rows.Scan(&last, &line); err != nil {
			return 0, nil, err
		}
		if err = json.Unmarshal([]byte(line), &event); err != nil {
			return 0, nil, err
		}
		event["held"] = last
		events = append(events, event)
	}
	return last, events, rows.Err()
}

// undescribed is a chat that sent an encrypted message before Facebook said what it is.
func (s saved) undescribed(ctx context.Context) ([]int64, error) {
	rows, err := s.db.QueryContext(ctx, `SELECT DISTINCT room FROM held WHERE
		NOT EXISTS (SELECT 1 FROM chats WHERE chats.room = held.room) ORDER BY room`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var rooms []int64
	for rows.Next() {
		var room int64
		if err = rows.Scan(&room); err != nil {
			return nil, err
		}
		rooms = append(rooms, room)
	}
	return rooms, rows.Err()
}

func (s saved) forgetExpired(ctx context.Context) error {
	now := time.Now()
	err := s.do(ctx, "DELETE FROM messages WHERE expires > 0 AND expires < ?", now.UnixMilli())
	if err == nil {
		err = s.do(ctx, `DELETE FROM held WHERE since < ? OR json_extract(event, '$."still.expires_ts"') < ?`, now.AddDate(0, -1, 0).UnixMilli(), now.UnixMilli())
	}
	return err
}

func (s saved) forgetAll(ctx context.Context) error {
	return s.do(ctx, "DELETE FROM login; DELETE FROM chats; DELETE FROM moved; DELETE FROM names; DELETE FROM messages; DELETE FROM held; DELETE FROM history; DELETE FROM history_read; DELETE FROM unregistered; DELETE FROM unauthorized;")
}

// unregistered is true when linking finished but Messenger refused this Mac for encrypted chats,
// so a later sync may still register it.
func (s saved) unregistered(ctx context.Context) (bool, error) {
	var one int
	return s.one(ctx, []any{&one}, "SELECT one FROM unregistered")
}

func (s saved) setUnregistered(ctx context.Context, on bool) error {
	if on {
		return s.do(ctx, "INSERT OR IGNORE INTO unregistered VALUES (1)")
	}
	return s.do(ctx, "DELETE FROM unregistered")
}

// unauthorized is true when Facebook rejected registration with a 401,
// meaning this sign-in is not trusted for encrypted chats.
func (s saved) unauthorized(ctx context.Context) (bool, error) {
	var one int
	return s.one(ctx, []any{&one}, "SELECT one FROM unauthorized")
}

func (s saved) setUnauthorized(ctx context.Context, on bool) error {
	if on {
		return s.do(ctx, "INSERT OR IGNORE INTO unauthorized VALUES (1)")
	}
	return s.do(ctx, "DELETE FROM unauthorized")
}

// historyDevice is the backup member enrolled for this Mac. It is not a PIN.
func (s saved) historyDevice(ctx context.Context) (*securehistory.Device, error) {
	var line string
	found, err := s.one(ctx, []any{&line}, "SELECT device FROM history")
	if !found || err != nil {
		return nil, err
	}
	var device securehistory.Device
	if err = json.Unmarshal([]byte(line), &device); err != nil || device.ID == "" {
		return nil, err
	}
	return &device, nil
}

// setHistoryDevice writes the enrolled device. The PIN and the recovery code are not in it.
func (s saved) setHistoryDevice(ctx context.Context, device *securehistory.Device) error {
	if device == nil || device.ID == "" {
		return errors.New("history device is not enrolled")
	}
	line, err := json.Marshal(device)
	if err != nil {
		return err
	}
	return s.do(ctx, `INSERT INTO history VALUES (1, ?1) ON CONFLICT(one) DO UPDATE SET device = ?1`, string(line))
}

// secretThreads is every accepted encrypted chat whose backup is not read yet.
// The order is random, so one that keeps failing does not hold up the rest.
func (s saved) secretThreads(ctx context.Context) ([]chat, error) {
	rows, err := s.db.QueryContext(ctx, `SELECT key, room, kind, request, seen FROM chats WHERE kind IN (15, 16) AND request = 0
		AND room NOT IN (SELECT room FROM history_read) ORDER BY random()`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var threads []chat
	for rows.Next() {
		var c chat
		if err = rows.Scan(&c.key, &c.room, &c.kind, &c.request, &c.seen); err != nil {
			return nil, err
		}
		threads = append(threads, c)
	}
	return threads, rows.Err()
}
