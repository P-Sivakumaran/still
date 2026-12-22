package main

import (
	"database/sql"
	"errors"
)

// saved is what still keeps about its SimpleX profile, in the encrypted session file: the key of
// simplex-chat's own databases, and an invitation nobody has used yet.
type saved struct{ db *sql.DB }

func openSaved(db *sql.DB) (saved, error) {
	_, err := db.Exec("CREATE TABLE IF NOT EXISTS chat (one INTEGER PRIMARY KEY CHECK (one = 1), secret TEXT NOT NULL, invite TEXT NOT NULL)")
	return saved{db}, err
}

func (s saved) one(column string) (string, error) {
	var value string
	err := s.db.QueryRow("SELECT " + column + " FROM chat").Scan(&value)
	if errors.Is(err, sql.ErrNoRows) {
		return "", nil
	}
	return value, err
}

// key is empty before the first link.
func (s saved) key() (string, error) { return s.one("secret") }

func (s saved) setKey(key string) error {
	_, err := s.db.Exec("INSERT OR REPLACE INTO chat (one, secret, invite) VALUES (1, ?, '')", key)
	return err
}

func (s saved) invite() (string, error) { return s.one("invite") }

func (s saved) setInvite(link string) error {
	_, err := s.db.Exec("UPDATE chat SET invite = ?", link)
	return err
}
