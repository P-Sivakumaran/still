package main

import (
	"context"
	"database/sql"
	"errors"
	"strconv"
	"time"

	"go.mau.fi/mautrix-meta/pkg/instameow/slidetypes"
)

// saved is the encrypted session file: the login, where each chat was left,
// people's names, who wrote each message, and where its attachment is.
type saved struct{ db *sql.DB }

type chat struct {
	// long is the id Instagram wants for unsending, and key the one for uploads.
	long string
	key  int64
	// seen is the time of the newest message still has.
	seen int64
}

func openSaved(ctx context.Context, db *sql.DB) (saved, error) {
	_, err := db.ExecContext(ctx, `
		CREATE TABLE IF NOT EXISTS login (one INTEGER PRIMARY KEY CHECK (one = 1), cookies TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS chats (id TEXT PRIMARY KEY, long TEXT NOT NULL, key INTEGER NOT NULL, seen INTEGER NOT NULL);
		CREATE TABLE IF NOT EXISTS names (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS messages (event_id TEXT PRIMARY KEY, sender INTEGER NOT NULL, expires INTEGER NOT NULL, url TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS reactions (id TEXT PRIMARY KEY, event_id TEXT NOT NULL, sender INTEGER NOT NULL);`)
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

func (s saved) login(ctx context.Context) (login string, err error) {
	_, err = s.one(ctx, []any{&login}, "SELECT cookies FROM login")
	return
}

func (s saved) setLogin(ctx context.Context, login string) error {
	_, err := s.db.ExecContext(ctx, `INSERT INTO login VALUES (1, ?1) ON CONFLICT(one) DO UPDATE SET cookies = ?1 WHERE cookies <> ?1`, login)
	return err
}

func (s saved) chat(ctx context.Context, id string) (*chat, error) {
	var c chat
	found, err := s.one(ctx, []any{&c.long, &c.key, &c.seen}, "SELECT long, key, seen FROM chats WHERE id = ?", id)
	if !found {
		return nil, err
	}
	return &c, nil
}

func (s saved) setChat(ctx context.Context, id string, c chat) error {
	_, err := s.db.ExecContext(ctx, "INSERT OR REPLACE INTO chats VALUES (?, ?, ?, ?)", id, c.long, c.key, c.seen)
	return err
}

func (s saved) advance(ctx context.Context, id string, seen int64) error {
	_, err := s.db.ExecContext(ctx, "UPDATE chats SET seen = ?1 WHERE id = ?2 AND seen < ?1", seen, id)
	return err
}

func (s saved) setNames(ctx context.Context, users []*slidetypes.User) error {
	for _, user := range users {
		if user == nil || user.InteropMessagingUserFBID == 0 || nameOf(user) == "" {
			continue
		}
		if _, err := s.db.ExecContext(ctx, "INSERT OR REPLACE INTO names VALUES (?, ?)", user.InteropMessagingUserFBID, nameOf(user)); err != nil {
			return err
		}
	}
	return nil
}

func (s saved) name(ctx context.Context, id int64) (string, error) {
	name := "instagram " + strconv.FormatInt(id, 10)
	_, err := s.one(ctx, []any{&name}, "SELECT name FROM names WHERE id = ?", id)
	return name, err
}

// note remembers who wrote a message. A newer link to its attachment replaces an old one, which stops working.
func (s saved) note(ctx context.Context, event string, sender, expires int64, url string) error {
	_, err := s.db.ExecContext(ctx, `INSERT INTO messages VALUES (?1, ?2, ?3, ?4)
		ON CONFLICT(event_id) DO UPDATE SET url = ?4 WHERE ?4 <> ''`, event, sender, expires, url)
	return err
}

func (s saved) sender(ctx context.Context, event string) (sender int64, err error) {
	_, err = s.one(ctx, []any{&sender}, "SELECT sender FROM messages WHERE event_id = ?", event)
	return
}

func (s saved) url(ctx context.Context, event string) (url string, err error) {
	_, err = s.one(ctx, []any{&url}, "SELECT url FROM messages WHERE event_id = ? AND (expires = 0 OR expires > ?)", event, time.Now().UnixMilli())
	return
}

// forget drops a message, the other photos sent with it, and its reactions.
func (s saved) forget(ctx context.Context, event string) error {
	_, err := s.db.ExecContext(ctx, `DELETE FROM messages WHERE event_id = ?1 OR substr(event_id, 1, length(?1) + 1) = ?1 || '+'`, event)
	if err == nil {
		_, err = s.db.ExecContext(ctx, "DELETE FROM reactions WHERE event_id = ?", event)
	}
	return err
}

func (s saved) forgetExpired(ctx context.Context) error {
	_, err := s.db.ExecContext(ctx, "DELETE FROM messages WHERE expires > 0 AND expires < ?", time.Now().UnixMilli())
	return err
}

func (s saved) forgetAll(ctx context.Context) error {
	_, err := s.db.ExecContext(ctx, "DELETE FROM login; DELETE FROM chats; DELETE FROM names; DELETE FROM messages; DELETE FROM reactions;")
	return err
}
