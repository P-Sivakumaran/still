package main

import (
	"context"
	"slices"
	"time"

	"github.com/gotd/td/tg"
)

// entities turns what an update carries into lists for learn.
func entities(e tg.Entities) ([]tg.UserClass, []tg.ChatClass) {
	var users []tg.UserClass
	var chats []tg.ChatClass
	for _, u := range e.Users {
		users = append(users, u)
	}
	for _, c := range e.Chats {
		chats = append(chats, c)
	}
	for _, c := range e.Channels {
		chats = append(chats, c)
	}
	return users, chats
}

// shown is whether still shows a message: not posts in broadcast channels, and not service messages.
func shown(m tg.MessageClass) (*tg.Message, bool) {
	message, ok := m.(*tg.Message)
	return message, ok && !message.Post
}

// handlers listens for new, changed, and deleted messages. Each returns only after still has
// saved what it delivered, so Telegram's position moves on only then.
func (b *bridge) handlers(d tg.UpdateDispatcher) {
	incoming := func(ctx context.Context, e tg.Entities, m tg.MessageClass) error {
		message, ok := shown(m)
		if !ok {
			return nil
		}
		users, chats := entities(e)
		return b.messages(ctx, users, chats, []*tg.Message{message})
	}
	d.OnNewMessage(func(ctx context.Context, e tg.Entities, u *tg.UpdateNewMessage) error {
		return incoming(ctx, e, u.Message)
	})
	d.OnNewChannelMessage(func(ctx context.Context, e tg.Entities, u *tg.UpdateNewChannelMessage) error {
		return incoming(ctx, e, u.Message)
	})
	changed := func(ctx context.Context, m tg.MessageClass) error {
		message, ok := shown(m)
		if !ok {
			return nil
		}
		// Telegram also sends this when only the reactions changed. Words that are the same make no edit.
		event, err := b.edit(ctx, message)
		if err != nil {
			return err
		}
		events := []object{}
		if message.EditDate != 0 {
			events = append(events, event)
		}
		if r, ok := message.GetReactions(); ok {
			room, _ := roomOf(message.PeerID)
			more, err := b.reacted(ctx, room, message.ID, &r, time.Now().UnixMilli())
			if err != nil {
				return err
			}
			events = append(events, more...)
		}
		b.deliver(events, nil, nil)
		return nil
	}
	d.OnMessageReactions(func(ctx context.Context, _ tg.Entities, u *tg.UpdateMessageReactions) error {
		room, ok := roomOf(u.Peer)
		if !ok {
			return nil
		}
		events, err := b.reacted(ctx, room, u.MsgID, &u.Reactions, time.Now().UnixMilli())
		if err == nil {
			b.deliver(events, nil, nil)
		}
		return err
	})
	d.OnEditMessage(func(ctx context.Context, _ tg.Entities, u *tg.UpdateEditMessage) error {
		return changed(ctx, u.Message)
	})
	d.OnEditChannelMessage(func(ctx context.Context, _ tg.Entities, u *tg.UpdateEditChannelMessage) error {
		return changed(ctx, u.Message)
	})
	d.OnDeleteMessages(func(ctx context.Context, _ tg.Entities, u *tg.UpdateDeleteMessages) error {
		rooms, err := b.saved.rooms(ctx, u.Messages)
		if err != nil {
			return err
		}
		return b.deleted(ctx, rooms)
	})
	d.OnDeleteChannelMessages(func(ctx context.Context, _ tg.Entities, u *tg.UpdateDeleteChannelMessages) error {
		// Only messages still saved, so a channel still does not show makes no empty chat.
		rooms := map[int]string{}
		room := roomID('s', u.ChannelID)
		for _, id := range u.Messages {
			known, err := b.saved.known(ctx, room, id)
			if err != nil {
				return err
			}
			if known {
				rooms[id] = room
			}
		}
		return b.deleted(ctx, rooms)
	})
}

func (b *bridge) deleted(ctx context.Context, rooms map[int]string) error {
	var events []object
	for id, room := range rooms {
		if err := b.saved.forget(ctx, room, id); err != nil {
			return err
		}
		events = append(events, deletion(room, id, b.own()))
	}
	b.deliver(events, nil, nil)
	return nil
}

// messages learns the people and chats, converts, and delivers the messages oldest first.
func (b *bridge) messages(ctx context.Context, users []tg.UserClass, chats []tg.ChatClass, all []*tg.Message) error {
	rooms, people, err := b.learn(ctx, users, chats)
	if err != nil {
		return err
	}
	slices.SortFunc(all, func(x, y *tg.Message) int { return x.ID - y.ID })
	var events []object
	newest := map[string]int{}
	for _, m := range all {
		event, err := b.convert(ctx, m)
		if err != nil {
			return err
		}
		events = append(events, event)
		if r, ok := m.GetReactions(); ok {
			room, _ := roomOf(m.PeerID)
			more, err := b.reacted(ctx, room, m.ID, &r, int64(m.Date)*1000)
			if err != nil {
				return err
			}
			events = append(events, more...)
		}
		if room, ok := roomOf(m.PeerID); ok {
			newest[room] = max(newest[room], m.ID)
		}
	}
	// Only rooms of these messages are named, so a list of everyone does not fill the chat list.
	named := object{}
	for room := range newest {
		if name, ok := rooms[room]; ok {
			named[room] = name
		}
	}
	var direct []object
	for _, card := range people {
		if _, ok := newest[card["id"].(string)]; ok {
			direct = append(direct, card)
		}
	}
	b.deliver(events, named, direct)
	for room, id := range newest {
		if err = b.saved.advance(ctx, room, id); err != nil {
			return err
		}
	}
	return nil
}

// inputPeer is how still names a chat to Telegram.
func (b *bridge) inputPeer(ctx context.Context, room string) (tg.InputPeerClass, error) {
	kind, id, ok := parseRoom(room)
	if !ok {
		return nil, errNoChat
	}
	p, err := b.saved.peer(ctx, kind, id)
	if err != nil {
		return nil, err
	}
	if p == nil {
		return nil, errNoChat
	}
	switch kind {
	case 'u':
		return &tg.InputPeerUser{UserID: id, AccessHash: p.hash}, nil
	case 'c':
		return &tg.InputPeerChat{ChatID: id}, nil
	}
	return &tg.InputPeerChannel{ChannelID: id, AccessHash: p.hash}, nil
}

// catchUp reads the chats that changed since still last saw them, newest chats first. The first
// sync reads one page of each of the newest chats.
func (b *bridge) catchUp(ctx context.Context, api *tg.Client, first bool) error {
	most := mostChats
	if first {
		most = firstChats
	}
	var dialogs tg.MessagesDialogsClass
	var err error
	for {
		dialogs, err = api.MessagesGetDialogs(ctx, &tg.MessagesGetDialogsRequest{OffsetPeer: &tg.InputPeerEmpty{}, Limit: most})
		if err == nil || !waited(ctx, err) {
			break
		}
	}
	if err != nil {
		return err
	}
	list, ok := dialogs.AsModified()
	if !ok {
		return nil
	}
	if _, _, err = b.learn(ctx, list.GetUsers(), list.GetChats()); err != nil {
		return err
	}
	read := 0
	for _, dialog := range list.GetDialogs() {
		d, ok := dialog.(*tg.Dialog)
		if !ok {
			continue
		}
		room, ok := roomOf(d.Peer)
		if !ok {
			continue
		}
		kind, id, _ := parseRoom(room)
		if known, err := b.saved.peer(ctx, kind, id); err != nil || known == nil {
			// A broadcast channel, which still does not show.
			continue
		}
		// Record the current position before live handlers can update it.
		// The gap is kept until every page of the hole is saved, so a sync that stops early tries again.
		currentNewest, err := b.saved.newest(ctx, room)
		if err != nil {
			return err
		}
		if err = b.saved.openGap(ctx, room, currentNewest); err != nil {
			return err
		}
		// The top message may be a notice, such as someone joining, so it comes from the dialog.
		have, _, err := b.saved.from(ctx, room)
		if err != nil {
			return err
		}
		if have >= d.TopMessage {
			if err = b.saved.closeGap(ctx, room); err != nil {
				return err
			}
			continue
		}
		morePages, err := b.history(ctx, api, room, have, first)
		if err != nil {
			return err
		}
		// A notice on top is not saved as a message, so the newest moves past it here.
		if err = b.saved.advance(ctx, room, d.TopMessage); err != nil {
			return err
		}
		if !morePages {
			if err = b.saved.closeGap(ctx, room); err != nil {
				return err
			}
		}
		read++
		if first {
			emit(object{"type": "history", "progress": min(99, read*100/firstChats)})
		}
	}
	return nil
}

// history saves a chat's newest messages, back to the newest one still has.
// It returns true if more pages remain after hitting the page limit.
func (b *bridge) history(ctx context.Context, api *tg.Client, room string, have int, first bool) (morePages bool, err error) {
	peer, err := b.inputPeer(ctx, room)
	if err != nil {
		return false, err
	}
	offset := 0
	pages := mostPages
	if first || have == 0 {
		pages = 1
	}
	for page := 0; page < pages; page++ {
		time.Sleep(pause)
		got, err := api.MessagesGetHistory(ctx, &tg.MessagesGetHistoryRequest{Peer: peer, OffsetID: offset, Limit: firstPage, MinID: have})
		if err != nil {
			if waited(ctx, err) {
				page--
				continue
			}
			return false, err
		}
		list, ok := got.AsModified()
		if !ok {
			return false, nil
		}
		// Notices are not shown, but they count, so a page of them does not end the reading.
		var all []*tg.Message
		raw := list.GetMessages()
		for _, m := range raw {
			if offset == 0 || m.GetID() < offset {
				offset = m.GetID()
			}
			if message, ok := shown(m); ok {
				all = append(all, message)
			}
		}
		if len(all) > 0 {
			if err = b.messages(ctx, list.GetUsers(), list.GetChats(), all); err != nil {
				return false, err
			}
		}
		if len(raw) < firstPage || offset <= have+1 {
			return false, nil
		}
	}
	return true, nil
}
