package main

import (
	"context"
	"database/sql"
	"errors"

	"still/signal/convert"
)

// timers is the disappearing time of each direct chat, in the encrypted session file. Without it,
// a message sent from still would stay in a chat where everything else disappears.
type timers struct{ db *sql.DB }

func openTimers(ctx context.Context, db *sql.DB) (timers, error) {
	_, err := db.ExecContext(ctx, "CREATE TABLE IF NOT EXISTS still_timers (room TEXT PRIMARY KEY, seconds INTEGER NOT NULL, version INTEGER NOT NULL)")
	return timers{db}, err
}

func (t timers) of(ctx context.Context, room string) (convert.Timer, error) {
	var timer convert.Timer
	err := t.db.QueryRowContext(ctx, "SELECT seconds, version FROM still_timers WHERE room = ?", room).Scan(&timer.Seconds, &timer.Version)
	if errors.Is(err, sql.ErrNoRows) {
		return timer, nil
	}
	return timer, err
}

func (t timers) keep(ctx context.Context, room string, timer convert.Timer) error {
	_, err := t.db.ExecContext(ctx, "INSERT OR REPLACE INTO still_timers (room, seconds, version) VALUES (?, ?, ?)", room, timer.Seconds, timer.Version)
	return err
}
