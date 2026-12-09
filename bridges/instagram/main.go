// still-instagram reads and writes Instagram messages for still, as the website does.
//
// bridges/pipe describes how it talks to still. See SECURITY.md.
//
// It uses mautrix-meta, so this program is under the GNU AGPL, version 3 or later.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/rs/zerolog"
	"go.mau.fi/mautrix-meta/pkg/instameow"
	"go.mau.fi/mautrix-meta/pkg/instameow/slidetypes"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
	"go.mau.fi/util/exhttp"
	"still/meta"
	"still/pipe"
)

const (
	// How far back the first sync goes. Every page is one request to Instagram.
	firstChats = 20
	// The most chats and pages a later sync reads to fill a gap.
	mostChats = 60
	mostPages = 10
	// A pause between history requests, so they do not come in a burst.
	pause = time.Second
)

type object = pipe.Object

var (
	emit        = pipe.Emit
	errUnlinked = errors.New("Instagram is not linked")
)

func main() {
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "still starts this program: still --instagram link")
		os.Exit(2)
	}
	fail(run(os.Args[1], os.Args[2]))
}

// fail reports why the bridge ends, and ends it.
func fail(err error) {
	if err == nil {
		os.Exit(0)
	}
	emit(object{"type": "error", "text": err.Error(), "unlinked": errors.Is(err, errUnlinked)})
	os.Exit(1)
}

type bridge struct {
	ctx    context.Context
	client *instameow.Client
	saved  saved

	mu sync.Mutex
	me int64
}

func run(mode, dir string) error {
	if mode != "link" && mode != "sync" && mode != "unlink" {
		return fmt.Errorf("unknown mode %q", mode)
	}
	ctx := context.Background()
	db, err := pipe.Open(filepath.Join(dir, "session.db"))
	if err != nil {
		return err
	}
	defer db.Close()
	keep, err := openSaved(ctx, db)
	if err != nil {
		return fmt.Errorf("session file: %w", err)
	}
	jar := &cookies.Cookies{Platform: types.Instagram}
	login, err := keep.login(ctx)
	if err != nil {
		return fmt.Errorf("session file: %w", err)
	}
	switch {
	case mode == "unlink":
		if err = keep.forgetAll(ctx); err == nil {
			emit(object{"type": "unlinked"})
		}
		return err
	case mode == "link" && login != "":
		return errors.New("Instagram is already linked")
	case mode == "sync" && login == "":
		return errUnlinked
	case mode == "link":
		emit(object{"type": "login"})
		select {
		case login = <-pipe.Logins:
		case <-time.After(15 * time.Minute):
			return errors.New("no login came")
		}
	}
	if err = json.Unmarshal([]byte(login), jar); err != nil || len(jar.GetMissingCookieNames()) > 0 {
		return errors.New("that is not an Instagram login")
	}
	b := &bridge{ctx: ctx, saved: keep}
	b.client = instameow.NewClient(instameow.ClientParams{
		Cookies: jar,
		// The library can log message contents, so it logs nothing.
		Log:           zerolog.Nop(),
		Settings:      exhttp.SensibleClientSettings,
		EventHandler:  b.handle,
		DisableTyping: true,
	})
	return b.stay(mode == "link")
}

// stay connects, fills in what was missed, and listens. It returns only to give up.
func (b *bridge) stay(linking bool) error {
	go b.chores()
	go pipe.Serve(b.send)
	linked := false
	for wait := time.Second; ; wait = min(wait*2, 5*time.Minute) {
		_, mailbox, err := b.client.LoadIndex(b.ctx)
		if err == nil {
			b.setMe(b.client.GetOwnFBID())
			if err = b.saveLogin(); err != nil {
				return errors.New("the session file could not be written")
			}
			if linking && !linked {
				emit(object{"type": "linked"})
				linked = true
			}
			err = b.catchUp(mailbox, linking)
		}
		if err != nil {
			if stop := explain(err); stop != nil {
				if linking && !linked && errors.Is(stop, errUnlinked) {
					return errors.New("Instagram did not accept that login. Sign in again")
				}
				return b.gaveUp(stop)
			}
			if linking && !linked {
				return errors.New("Instagram did not answer. Try again later")
			}
			emit(object{"type": "status", "online": false})
			time.Sleep(wait)
			continue
		}
		if linking {
			emit(object{"type": "history", "progress": 100, "done": true})
			linking = false
		}
		emit(object{"type": "caught_up"})
		start := time.Now()
		// This returns when Instagram asks for a fresh start.
		b.client.Connect(b.ctx)
		emit(object{"type": "status", "online": false})
		if time.Since(start) > 10*time.Minute {
			wait = time.Second
		}
		time.Sleep(wait)
	}
}

// explain says why to stop, or returns nil when trying again may help.
func explain(err error) error {
	if errors.Is(err, instameow.ErrUserIDMissing) {
		return errors.New("Instagram closed the connection")
	}
	stop := meta.Explain(err, "Instagram", "instagram.com")
	if errors.Is(stop, meta.ErrLoggedOut) {
		return errUnlinked
	}
	return stop
}

func (b *bridge) gaveUp(err error) error {
	if errors.Is(err, errUnlinked) {
		_ = b.saved.forgetAll(b.ctx)
	}
	return err
}

func (b *bridge) saveLogin() error {
	login, err := json.Marshal(b.client.GetCookies())
	if err != nil {
		return err
	}
	return b.saved.setLogin(b.ctx, string(login))
}

func (b *bridge) setMe(id int64) {
	b.mu.Lock()
	defer b.mu.Unlock()
	if id != 0 {
		b.me = id
	}
}

func (b *bridge) own() int64 {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.me
}

// chores fetches attachments one at a time, drops expired ones, and keeps the
// login current, because Instagram changes parts of it.
func (b *bridge) chores() {
	tick := time.NewTicker(30 * time.Second)
	for {
		select {
		case ask := <-pipe.Fetches:
			b.fetch(ask[0], ask[1])
		case <-tick.C:
			_ = b.saved.forgetExpired(b.ctx)
			if b.own() != 0 {
				_ = b.saveLogin()
			}
		}
	}
}

// handle returns an error only when Instagram should send the event again.
func (b *bridge) handle(ctx context.Context, evt slidetypes.ClientEvent) error {
	switch evt := evt.(type) {
	case *slidetypes.Connected:
		emit(object{"type": "status", "online": true})
	case *slidetypes.Disconnected:
		emit(object{"type": "status", "online": false})
		if stop := explain(evt.Error); stop != nil {
			fail(b.gaveUp(stop))
		}
	case *slidetypes.AuthError:
		if stop := explain(evt.Error); stop != nil {
			fail(b.gaveUp(stop))
		}
	case *slidetypes.Delta:
		return b.delta(ctx, evt)
	}
	return nil
}

func (b *bridge) delta(ctx context.Context, d *slidetypes.Delta) error {
	chat := d.ThreadIGID
	var message *slidetypes.Message
	switch evt := d.Data.(type) {
	case *slidetypes.NewMessageEvent:
		message = evt.Message
	case *slidetypes.AdminMessageEvent:
		message = evt.Message
	case *slidetypes.UpdateThreadFolderEvent:
		if evt.Folder != "INBOX" {
			return nil
		}
	case *slidetypes.UpdateThreadNameEvent:
		if chat != "" && evt.ThreadName != "" {
			b.deliver(nil, object{roomID(chat): evt.ThreadName})
		}
		return nil
	case *slidetypes.ReadReceiptEvent:
		if chat != "" {
			b.hear(chat, evt.ReadReceipt, false)
		}
		return nil
	case *slidetypes.CreateReactionEvent, *slidetypes.DeleteReactionEvent, *slidetypes.EditMessageEvent, *slidetypes.DeleteMessageEvent:
	default:
		return nil
	}
	if chat == "" && message != nil {
		chat = message.ThreadFBID
	}
	if chat == "" {
		return nil
	}
	known, err := b.saved.chat(ctx, chat)
	if err != nil {
		return err
	}
	if known == nil {
		if message == nil && d.TypeName != "SlideUQPPUpdateThreadFolder" {
			return nil
		}
		// A chat that is new here. Its history includes this message.
		return b.syncChat(ctx, chat, false)
	}
	if message != nil {
		return b.messages(ctx, chat, []*slidetypes.Message{message}, nil)
	}
	switch evt := d.Data.(type) {
	case *slidetypes.CreateReactionEvent:
		event, err := b.reaction(ctx, chat, evt.MessageID, &evt.Reaction, false)
		if err != nil {
			return err
		}
		b.deliver([]object{event}, nil)
	case *slidetypes.DeleteReactionEvent:
		event, err := b.reaction(ctx, chat, evt.MessageID, &evt.Reaction, true)
		if err != nil {
			return err
		}
		b.deliver([]object{event}, nil)
	case *slidetypes.EditMessageEvent:
		event, err := b.edit(ctx, chat, evt)
		if err != nil {
			return err
		}
		b.deliver([]object{event}, nil)
	case *slidetypes.DeleteMessageEvent:
		if err := b.saved.forget(ctx, eventID(chat, evt.MessageID)); err != nil {
			return err
		}
		b.deliver([]object{deletion(chat, evt.MessageID, b.own())}, nil)
	}
	return nil
}

// catchUp reads each chat that changed since the last time.
func (b *bridge) catchUp(mailbox *slidetypes.Mailbox, first bool) error {
	page, read := mailbox.ThreadsByFolder, 0
	most := mostChats
	if first {
		most = firstChats
	}
	for {
		// Chats come newest first, so a page with nothing new is the end.
		changed := false
		for _, edge := range page.Edges {
			thread := edge.Node.AsIGDirectThread
			if thread == nil || thread.ID == "" {
				continue
			}
			known, err := b.saved.chat(b.ctx, thread.ID)
			if err != nil {
				return err
			}
			if known != nil {
				b.readers(thread)
			}
			if known != nil && known.seen >= thread.LastActivityTimestampMS.UnixMilli() {
				continue
			}
			changed = true
			if read++; read > most {
				return nil
			}
			if err = b.syncChat(b.ctx, thread.ID, true); err != nil {
				return err
			}
			if first {
				emit(object{"type": "history", "progress": min(99, read*100/firstChats)})
			}
			time.Sleep(pause)
		}
		if !changed || !page.PageInfo.HasNextPage || page.PageInfo.EndCursor == "" || b.own() == 0 {
			return nil
		}
		next, err := b.client.PaginateMailbox(b.ctx, slidetypes.MakePaginateMailboxRequest(b.own(), page.PageInfo.EndCursor, "INBOX", nil))
		if next == nil || next.Mailbox == nil {
			if err == nil {
				return nil
			}
			return err
		}
		page = next.Mailbox.ThreadsByFolder
		time.Sleep(pause)
	}
}

// syncChat saves a chat's newest messages, back to the last one still has.
// Message requests stay on the phone until they are accepted there.
func (b *bridge) syncChat(ctx context.Context, id string, listed bool) error {
	resp, err := b.client.GetThread(ctx, slidetypes.MakeGetThreadInfoRequest(id))
	if err != nil {
		return err
	}
	thread := resp.ThreadInfo.AsIGDirectThread
	if thread == nil || thread.SystemFolder == "PENDING" || thread.SystemFolder == "SPAM" {
		return nil
	}
	if thread.Viewer != nil {
		b.setMe(thread.Viewer.InteropMessagingUserFBID)
	}
	if b.own() == 0 {
		// Without this, your messages would look like a stranger's.
		return errors.New("Instagram did not say who you are")
	}
	known, err := b.saved.chat(ctx, id)
	if err != nil {
		return err
	}
	var since int64
	if known != nil {
		since = known.seen
	}
	if err = b.saved.setNames(ctx, thread.Users); err != nil {
		return err
	}
	var all []*slidetypes.Message
	page := thread.SlideMessages
	for pages := 1; page != nil; pages++ {
		reached := since == 0
		for _, edge := range page.Edges {
			if edge.Node == nil {
				continue
			}
			all = append(all, edge.Node)
			reached = reached || edge.Node.TimestampMS.UnixMilli() <= since
		}
		if reached || pages == mostPages || !page.PageInfo.HasNextPage {
			break
		}
		time.Sleep(pause)
		more, err := b.client.PaginateMessages(ctx, &slidetypes.PaginateMessagesRequest{
			AfterCursor: &page.PageInfo.EndCursor, ThreadID: id, FirstN: 20, InitialMessagePageCount: 20,
		})
		if err != nil {
			return err
		}
		if more.ThreadInfo.AsIGDirectThread == nil {
			break
		}
		page = more.ThreadInfo.AsIGDirectThread.Messages
	}
	seen := since
	for _, message := range all {
		seen = max(seen, message.TimestampMS.UnixMilli())
	}
	if listed {
		// Some activity is not a message, and would look new every time.
		seen = max(seen, thread.LastActivityTimestampMS.UnixMilli())
	}
	if err = b.messages(ctx, id, all, object{roomID(id): title(thread)}); err != nil {
		return err
	}
	b.readers(thread)
	return b.saved.setChat(ctx, id, chat{long: thread.ThreadID, key: thread.ThreadKey, seen: seen})
}

// directCard is the address book's entry for the one person in a direct chat, with their
// username. Groups have none.
func directCard(thread *slidetypes.ThreadInfo) object {
	if thread.IsGroup || len(thread.Users) != 1 || thread.Users[0] == nil {
		return nil
	}
	user := thread.Users[0]
	card := object{"id": roomID(thread.ID), "name": nameOf(user), "saved": false}
	if user.Username != "" {
		card["handle"] = "@" + user.Username
	}
	return card
}

// readers says how many other people a chat has, and how far each of them has read.
func (b *bridge) readers(thread *slidetypes.ThreadInfo) {
	if thread.IsGroup && len(thread.Users) > 0 {
		pipe.Deliver(object{"events": []object{}, "others": object{roomID(thread.ID): len(thread.Users)}})
	}
	if card := directCard(thread); card != nil {
		pipe.Deliver(object{"events": []object{}, "people": []object{card}})
	}
	for _, r := range thread.SlideReadReceipts {
		b.hear(thread.ID, r, !thread.IsGroup)
	}
}

// hear passes on that someone else saw a chat. Instagram says up to which
// message, not when, and does not say that a message was delivered.
func (b *bridge) hear(chat string, r slidetypes.ReadReceipt, direct bool) {
	if r.ParticipantFBID == 0 || r.ParticipantFBID == b.own() || b.own() == 0 {
		return
	}
	pipe.Hear(pipe.Receipt{
		Room: roomID(chat), Person: userID(r.ParticipantFBID), Seen: true, Upto: r.WatermarkTimestampMS.UnixMilli(), Direct: direct,
	})
}

func title(thread *slidetypes.ThreadInfo) string {
	if thread.ThreadTitle != "" {
		return thread.ThreadTitle
	}
	var names []string
	for _, user := range thread.Users {
		names = append(names, nameOf(user))
	}
	return strings.Join(names, ", ")
}

// messages converts, saves what opening an attachment needs, and delivers.
func (b *bridge) messages(ctx context.Context, chat string, all []*slidetypes.Message, rooms object) error {
	var batch []object
	var newest int64
	for _, message := range all {
		events, err := b.convert(ctx, chat, message)
		if err != nil {
			return err
		}
		batch = append(batch, events...)
		newest = max(newest, message.TimestampMS.UnixMilli())
	}
	b.deliver(batch, rooms)
	return b.saved.advance(ctx, chat, newest)
}

func (b *bridge) deliver(batch []object, rooms object) {
	kept := []object{}
	for _, event := range batch {
		if event != nil {
			kept = append(kept, event)
		}
	}
	if len(kept) == 0 && len(rooms) == 0 {
		return
	}
	out := object{"events": kept, "rooms": rooms}
	if me := b.own(); me != 0 {
		out["me"] = userID(me)
	}
	pipe.Deliver(out)
}
