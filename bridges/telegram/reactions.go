package main

import (
	"context"
	"strconv"

	"github.com/gotd/td/tg"
)

// emojiOf is a reaction still can show. Custom emoji and paid stars are left out.
func emojiOf(r tg.ReactionClass) string {
	if e, ok := r.(*tg.ReactionEmoji); ok {
		return e.Emoticon
	}
	return ""
}

// whoReacted reads Telegram's summary of a message's reactions: one per person, and whether the
// summary names everyone, so a missing name means that person took theirs back.
func whoReacted(r *tg.MessageReactions, me int64) (now map[int64]string, complete, mineKnown bool) {
	now = map[int64]string{}
	total, mine := 0, ""
	for _, count := range r.Results {
		total += count.Count
		if _, chosen := count.GetChosenOrder(); chosen && mine == "" {
			mine = emojiOf(count.Reaction)
		}
	}
	listed := 0
	for _, recent := range r.RecentReactions {
		user, ok := recent.PeerID.(*tg.PeerUser)
		if !ok {
			continue
		}
		listed++
		if _, seen := now[user.UserID]; !seen {
			now[user.UserID] = emojiOf(recent.Reaction)
		}
	}
	// A min summary leaves out which reaction is yours.
	if !r.Min {
		now[me] = mine
		mineKnown = true
	}
	return now, listed >= total, mineKnown
}

// reacted turns a message's reactions into one event per person whose reaction changed. An empty
// key takes a reaction away.
func (b *bridge) reacted(ctx context.Context, room string, id int, r *tg.MessageReactions, when int64) ([]object, error) {
	if r == nil {
		return nil, nil
	}
	if known, err := b.saved.known(ctx, room, id); err != nil || !known {
		return nil, err
	}
	me := b.own()
	now, complete, mineKnown := whoReacted(r, me)
	before, err := b.saved.reactions(ctx, room, id)
	if err != nil {
		return nil, err
	}
	for user := range before {
		if _, still := now[user]; !still && (complete || user == me && mineKnown) {
			now[user] = ""
		}
	}
	target := eventID(room, id)
	var events []object
	for user, emoji := range now {
		if before[user] == emoji {
			continue
		}
		if err = b.saved.react(ctx, room, id, user, emoji); err != nil {
			return nil, err
		}
		name, err := b.saved.name(ctx, user)
		if err != nil {
			return nil, err
		}
		if user == me {
			name = "me"
		}
		events = append(events, object{
			"event_id": target + "/reaction/" + strconv.FormatInt(user, 10), "room_id": room, "sender": userID(user), "still.name": name,
			"origin_server_ts": when, "type": "m.reaction",
			"content": object{"m.relates_to": object{"rel_type": "m.annotation", "event_id": target, "key": emoji}},
		})
	}
	return events, nil
}
