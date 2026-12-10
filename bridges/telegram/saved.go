package main

import (
	"context"
	"database/sql"
	"errors"
	"strconv"

	"github.com/gotd/td/telegram/updates"
)

// saved is the encrypted session file: the API key, Telegram's own session, where updates were
// left, what each person and chat is called, and who wrote each message still has.
type saved struct{ db *sql.DB }

// peer is someone or something still can write to. kind is 'u' for a person, 'c' for a small
// group, and 's' for a supergroup. hash is what Telegram wants with a person's or supergroup's id.
type peer struct {
	kind     byte
	id, hash int64
	name     string
	username string
	phone    string
	contact  bool
	bot      bool
}

func openSaved(ctx context.Context, db *sql.DB) (saved, error) {
	_, err := db.ExecContext(ctx, `
		CREATE TABLE IF NOT EXISTS keys (one INTEGER PRIMARY KEY CHECK (one = 1), app_id INTEGER NOT NULL, app_hash TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS session (one INTEGER PRIMARY KEY CHECK (one = 1), data BLOB NOT NULL);
		CREATE TABLE IF NOT EXISTS state (user INTEGER PRIMARY KEY, pts INTEGER NOT NULL, qts INTEGER NOT NULL, date INTEGER NOT NULL, seq INTEGER NOT NULL);
		CREATE TABLE IF NOT EXISTS channels (user INTEGER NOT NULL, id INTEGER NOT NULL, pts INTEGER, hash INTEGER, PRIMARY KEY (user, id));
		CREATE TABLE IF NOT EXISTS peers (kind TEXT NOT NULL, id INTEGER NOT NULL, hash INTEGER NOT NULL, name TEXT NOT NULL,
			username TEXT NOT NULL, phone TEXT NOT NULL, contact INTEGER NOT NULL, bot INTEGER NOT NULL, PRIMARY KEY (kind, id));
		CREATE TABLE IF NOT EXISTS chats (room TEXT PRIMARY KEY, newest INTEGER NOT NULL);
		CREATE TABLE IF NOT EXISTS messages (room TEXT NOT NULL, id INTEGER NOT NULL, sender INTEGER NOT NULL, PRIMARY KEY (room, id));
		CREATE TABLE IF NOT EXISTS files (room TEXT NOT NULL, id INTEGER NOT NULL, kind TEXT NOT NULL, file INTEGER NOT NULL, hash INTEGER NOT NULL,
			ref BLOB NOT NULL, size TEXT NOT NULL, PRIMARY KEY (room, id));
		CREATE TABLE IF NOT EXISTS gaps (room TEXT PRIMARY KEY, low INTEGER NOT NULL);
		CREATE TABLE IF NOT EXISTS reactions (room TEXT NOT NULL, id INTEGER NOT NULL, user INTEGER NOT NULL, emoji TEXT NOT NULL, PRIMARY KEY (room, id, user));`)
	return saved{db}, err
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

func (s saved) keys(ctx context.Context) (id int, hash string, err error) {
	_, err = s.one(ctx, []any{&id, &hash}, "SELECT app_id, app_hash FROM keys")
	return
}

func (s saved) setKeys(ctx context.Context, id int, hash string) error {
	return s.do(ctx, "INSERT OR REPLACE INTO keys VALUES (1, ?, ?)", id, hash)
}

// linked is true once Telegram has accepted the login and still has a session for it.
func (s saved) linked(ctx context.Context) (bool, error) {
	var n int
	_, err := s.one(ctx, []any{&n}, "SELECT count(*) FROM state")
	return n > 0, err
}

// LoadSession and StoreSession keep gotd's own session, which holds the key Telegram gave this Mac.
func (s saved) LoadSession(ctx context.Context) ([]byte, error) {
	var data []byte
	_, err := s.one(ctx, []any{&data}, "SELECT data FROM session")
	return data, err
}

func (s saved) StoreSession(ctx context.Context, data []byte) error {
	return s.do(ctx, "INSERT OR REPLACE INTO session VALUES (1, ?)", data)
}

func (s saved) forgetAll(ctx context.Context) error {
	return s.do(ctx, "DELETE FROM keys; DELETE FROM session; DELETE FROM state; DELETE FROM channels; DELETE FROM peers; DELETE FROM chats; DELETE FROM messages; DELETE FROM files; DELETE FROM reactions; DELETE FROM gaps;")
}

func (s saved) setPeer(ctx context.Context, p peer) error {
	// A person seen without a hash keeps the one still already has.
	return s.do(ctx, `INSERT INTO peers VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT(kind, id) DO UPDATE SET
		hash = CASE WHEN ?3 <> 0 THEN ?3 ELSE hash END, name = CASE WHEN ?4 <> '' THEN ?4 ELSE name END,
		username = ?5, phone = CASE WHEN ?6 <> '' THEN ?6 ELSE phone END, contact = ?7, bot = ?8`,
		string(p.kind), p.id, p.hash, p.name, p.username, p.phone, p.contact, p.bot)
}

func (s saved) peer(ctx context.Context, kind byte, id int64) (*peer, error) {
	p := peer{kind: kind, id: id}
	found, err := s.one(ctx, []any{&p.hash, &p.name, &p.username, &p.phone, &p.contact, &p.bot},
		"SELECT hash, name, username, phone, contact, bot FROM peers WHERE kind = ? AND id = ?", string(kind), id)
	if !found {
		return nil, err
	}
	return &p, nil
}

// name is what still calls a person, even one Telegram has not described yet.
func (s saved) name(ctx context.Context, id int64) (string, error) {
	if id < 0 {
		for _, kind := range []byte{'s', 'b'} {
			p, err := s.peer(ctx, kind, -id)
			if err != nil {
				return "", err
			}
			if p != nil && p.name != "" {
				return p.name, nil
			}
		}
		return "telegram channel", nil
	}
	p, err := s.peer(ctx, 'u', id)
	if err != nil || p == nil || p.name == "" {
		return "telegram " + strconv.FormatInt(id, 10), err
	}
	return p.name, nil
}

// note remembers who wrote a message, so an edit or a delete can find it.
func (s saved) note(ctx context.Context, room string, id int, sender int64) error {
	return s.do(ctx, "INSERT OR IGNORE INTO messages VALUES (?, ?, ?)", room, id, sender)
}

func (s saved) sender(ctx context.Context, room string, id int) (sender int64, err error) {
	_, err = s.one(ctx, []any{&sender}, "SELECT sender FROM messages WHERE room = ? AND id = ?", room, id)
	return
}

// known is whether still saved this message.
func (s saved) known(ctx context.Context, room string, id int) (bool, error) {
	var one int
	return s.one(ctx, []any{&one}, "SELECT 1 FROM messages WHERE room = ? AND id = ?", room, id)
}

// rooms finds the chats of messages deleted outside supergroups, where Telegram names only the ids.
// Those ids are unique across all such chats of an account.
func (s saved) rooms(ctx context.Context, ids []int) (map[int]string, error) {
	found := map[int]string{}
	for _, id := range ids {
		var room string
		ok, err := s.one(ctx, []any{&room}, "SELECT room FROM messages WHERE id = ? AND room NOT LIKE '!tg/s%'", id)
		if err != nil {
			return nil, err
		}
		if ok {
			found[id] = room
		}
	}
	return found, nil
}

func (s saved) forget(ctx context.Context, room string, id int) error {
	for _, table := range []string{"messages", "files", "reactions"} {
		if err := s.do(ctx, "DELETE FROM "+table+" WHERE room = ? AND id = ?", room, id); err != nil {
			return err
		}
	}
	return nil
}

// file is where a message's photo or document is. kind is 'p' or 'd'; size names the photo size.
type file struct {
	kind     byte
	id, hash int64
	ref      []byte
	size     string
}

func (s saved) setFile(ctx context.Context, room string, id int, f file) error {
	return s.do(ctx, "INSERT OR REPLACE INTO files VALUES (?, ?, ?, ?, ?, ?, ?)", room, id, string(f.kind), f.id, f.hash, f.ref, f.size)
}

func (s saved) file(ctx context.Context, room string, id int) (*file, error) {
	var f file
	var kind string
	found, err := s.one(ctx, []any{&kind, &f.id, &f.hash, &f.ref, &f.size}, "SELECT kind, file, hash, ref, size FROM files WHERE room = ? AND id = ?", room, id)
	if !found || len(kind) != 1 {
		return nil, err
	}
	f.kind = kind[0]
	return &f, nil
}

// reactions is who reacted to a message with what, as still last showed it.
func (s saved) reactions(ctx context.Context, room string, id int) (map[int64]string, error) {
	rows, err := s.db.QueryContext(ctx, "SELECT user, emoji FROM reactions WHERE room = ? AND id = ?", room, id)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	all := map[int64]string{}
	for rows.Next() {
		var user int64
		var emoji string
		if err = rows.Scan(&user, &emoji); err != nil {
			return nil, err
		}
		all[user] = emoji
	}
	return all, rows.Err()
}

func (s saved) react(ctx context.Context, room string, id int, user int64, emoji string) error {
	if emoji == "" {
		return s.do(ctx, "DELETE FROM reactions WHERE room = ? AND id = ? AND user = ?", room, id, user)
	}
	return s.do(ctx, "INSERT OR REPLACE INTO reactions VALUES (?, ?, ?, ?)", room, id, user, emoji)
}

func (s saved) newest(ctx context.Context, room string) (newest int, err error) {
	_, err = s.one(ctx, []any{&newest}, "SELECT newest FROM chats WHERE room = ?", room)
	return
}

// from is where reading a chat starts: the bottom of a gap a sync left unfinished, or else the
// newest message still has.
func (s saved) from(ctx context.Context, room string) (low int, gap bool, err error) {
	if gap, err = s.one(ctx, []any{&low}, "SELECT low FROM gaps WHERE room = ?", room); gap || err != nil {
		return low, gap, err
	}
	low, err = s.newest(ctx, room)
	return low, false, err
}

func (s saved) openGap(ctx context.Context, room string, low int) error {
	return s.do(ctx, "INSERT OR IGNORE INTO gaps VALUES (?, ?)", room, low)
}

func (s saved) closeGap(ctx context.Context, room string) error {
	return s.do(ctx, "DELETE FROM gaps WHERE room = ?", room)
}

func (s saved) advance(ctx context.Context, room string, newest int) error {
	return s.do(ctx, "INSERT INTO chats VALUES (?1, ?2) ON CONFLICT(room) DO UPDATE SET newest = max(newest, ?2)", room, newest)
}

// The rest is gotd's updates.StateStorage, so missed messages come after a restart.

func (s saved) GetState(ctx context.Context, user int64) (updates.State, bool, error) {
	var st updates.State
	found, err := s.one(ctx, []any{&st.Pts, &st.Qts, &st.Date, &st.Seq}, "SELECT pts, qts, date, seq FROM state WHERE user = ?", user)
	return st, found, err
}

func (s saved) SetState(ctx context.Context, user int64, st updates.State) error {
	return s.do(ctx, "INSERT OR REPLACE INTO state VALUES (?, ?, ?, ?, ?)", user, st.Pts, st.Qts, st.Date, st.Seq)
}

func (s saved) set(ctx context.Context, user int64, column string, value int) error {
	return s.do(ctx, "UPDATE state SET "+column+" = ? WHERE user = ?", value, user)
}

func (s saved) SetPts(ctx context.Context, user int64, pts int) error {
	return s.set(ctx, user, "pts", pts)
}
func (s saved) SetQts(ctx context.Context, user int64, qts int) error {
	return s.set(ctx, user, "qts", qts)
}
func (s saved) SetDate(ctx context.Context, user int64, date int) error {
	return s.set(ctx, user, "date", date)
}
func (s saved) SetSeq(ctx context.Context, user int64, seq int) error {
	return s.set(ctx, user, "seq", seq)
}

func (s saved) SetDateSeq(ctx context.Context, user int64, date, seq int) error {
	return s.do(ctx, "UPDATE state SET date = ?, seq = ? WHERE user = ?", date, seq, user)
}

func (s saved) GetChannelPts(ctx context.Context, user, channel int64) (pts int, found bool, err error) {
	var p sql.NullInt64
	found, err = s.one(ctx, []any{&p}, "SELECT pts FROM channels WHERE user = ? AND id = ?", user, channel)
	return int(p.Int64), found && p.Valid, err
}

func (s saved) SetChannelPts(ctx context.Context, user, channel int64, pts int) error {
	return s.do(ctx, "INSERT INTO channels (user, id, pts) VALUES (?1, ?2, ?3) ON CONFLICT(user, id) DO UPDATE SET pts = ?3", user, channel, pts)
}

func (s saved) ForEachChannels(ctx context.Context, user int64, f func(ctx context.Context, channel int64, pts int) error) error {
	rows, err := s.db.QueryContext(ctx, "SELECT id, pts FROM channels WHERE user = ? AND pts IS NOT NULL", user)
	if err != nil {
		return err
	}
	type pair struct {
		id  int64
		pts int
	}
	var all []pair
	for rows.Next() {
		var p pair
		if err = rows.Scan(&p.id, &p.pts); err != nil {
			rows.Close()
			return err
		}
		all = append(all, p)
	}
	rows.Close()
	for _, p := range all {
		if err = f(ctx, p.id, p.pts); err != nil {
			return err
		}
	}
	return rows.Err()
}

func (s saved) SetChannelAccessHash(ctx context.Context, user, channel, hash int64) error {
	return s.do(ctx, "INSERT INTO channels (user, id, hash) VALUES (?1, ?2, ?3) ON CONFLICT(user, id) DO UPDATE SET hash = ?3", user, channel, hash)
}

func (s saved) GetChannelAccessHash(ctx context.Context, user, channel int64) (hash int64, found bool, err error) {
	var h sql.NullInt64
	found, err = s.one(ctx, []any{&h}, "SELECT hash FROM channels WHERE user = ? AND id = ?", user, channel)
	return h.Int64, found && h.Valid, err
}
