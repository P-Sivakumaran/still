// still-telegram reads and writes Telegram messages for still, as a desktop app of your own.
//
// bridges/pipe describes how it talks to still. See SECURITY.md.
//
// It uses gotd (MIT). Like the other bridges, it is under the GNU AGPL, version 3 or later.
package main

import (
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"
	"time"

	"github.com/gotd/td/crypto"
	"github.com/gotd/td/telegram"
	"github.com/gotd/td/telegram/auth"
	"github.com/gotd/td/telegram/auth/qrlogin"
	"github.com/gotd/td/telegram/dcs"
	"github.com/gotd/td/telegram/updates"
	"github.com/gotd/td/tg"
	"github.com/gotd/td/tgerr"
	"still/pipe"
)

const (
	// How far back the first sync goes: the newest chats, one page each.
	firstChats = 20
	firstPage  = 20
	// The most chats and pages a later sync reads to fill a gap.
	mostChats = 60
	mostPages = 5
	// A pause between history requests, so they do not come in a burst.
	pause = time.Second
	// The longest Telegram may ask still to wait before it asks again.
	mostWait = 5 * time.Minute
)

type object = pipe.Object

var (
	emit        = pipe.Emit
	errUnlinked = errors.New("Telegram is not linked")
)

func main() {
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "still starts this program: still --telegram link")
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
	ctx   context.Context
	saved saved
	// client and feed change on each reconnect. Code outside stay reads them with live.
	client *telegram.Client
	feed   *updates.Manager
	up     bool
	// signing is true while the QR login runs. Its updates skip the manager, which is not started yet.
	signing atomic.Bool
	login   tg.UpdateDispatcher

	mu sync.Mutex
	me int64
}

// device is how still appears in your list of Telegram devices. It is honest about what it is.
func device() telegram.DeviceConfig {
	return telegram.DeviceConfig{
		DeviceModel: "still", SystemVersion: "macOS", AppVersion: "still", SystemLangCode: "en", LangCode: "en",
		Params: telegram.TimezoneParams(time.Local),
	}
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
	linked, err := keep.linked(ctx)
	if err != nil {
		return fmt.Errorf("session file: %w", err)
	}
	b := &bridge{ctx: ctx, saved: keep}
	switch {
	case mode == "unlink":
		b.logOut()
		if err = keep.forgetAll(ctx); err == nil {
			emit(object{"type": "unlinked"})
		}
		return err
	case mode == "link" && linked:
		return errors.New("Telegram is already linked")
	case mode == "sync" && !linked:
		return errUnlinked
	case mode == "link":
		// A link that did not finish starts again from nothing. If Telegram had already
		// accepted it, still logs that session out first, so it leaves your devices.
		if held, _ := keep.LoadSession(ctx); len(held) > 0 {
			b.logOut()
		}
		if err = keep.forgetAll(ctx); err != nil {
			return fmt.Errorf("session file: %w", err)
		}
		emit(object{"type": "login", "needs": "keys"})
		var keys struct {
			ID   int    `json:"api_id"`
			Hash string `json:"api_hash"`
		}
		select {
		case line := <-pipe.Logins:
			if json.Unmarshal([]byte(line), &keys) != nil || !validKeys(keys.ID, keys.Hash) {
				return errors.New("those are not a Telegram API ID and hash. Copy them from my.telegram.org")
			}
		case <-time.After(15 * time.Minute):
			return errors.New("no API key came")
		}
		if err = keep.setKeys(ctx, keys.ID, keys.Hash); err != nil {
			return fmt.Errorf("session file: %w", err)
		}
	}
	return b.stay(mode == "link")
}

// validKeys is an API ID and hash of the shape my.telegram.org gives.
func validKeys(id int, hash string) bool {
	raw, err := hex.DecodeString(hash)
	return id > 0 && err == nil && len(raw) == 16
}

func (b *bridge) newClient() (*telegram.Client, error) {
	id, hash, err := b.saved.keys(b.ctx)
	if err != nil || !validKeys(id, hash) {
		return nil, errUnlinked
	}
	feed := tg.NewUpdateDispatcher()
	b.handlers(feed)
	b.login = tg.NewUpdateDispatcher()
	manager := updates.New(updates.Config{Handler: feed, Storage: b.saved, AccessHasher: b.saved, StopOnApplyError: true})
	b.mu.Lock()
	b.feed = manager
	b.mu.Unlock()
	route := telegram.UpdateHandlerFunc(func(ctx context.Context, u tg.UpdatesClass) error {
		if b.signing.Load() {
			return b.login.Handle(ctx, u)
		}
		return b.feed.Handle(ctx, u)
	})
	return telegram.NewClient(id, hash, telegram.Options{
		SessionStorage: b.saved, UpdateHandler: route, Device: device(), Resolver: only443{dcs.DefaultResolver()}, FileDCRegularOnly: true,
	}), nil
}

// stay connects, signs in if linking, fills in what was missed, and listens. It returns only to give up.
func (b *bridge) stay(linking bool) error {
	go b.chores()
	go pipe.Serve(b.send)
	for wait := time.Second; ; wait = min(wait*2, mostWait) {
		client, err := b.newClient()
		if err != nil {
			return err
		}
		b.mu.Lock()
		b.client = client
		b.mu.Unlock()
		start := time.Now()
		err = client.Run(b.ctx, func(ctx context.Context) error {
			// The catch-up lives as long as this connection, and uses only this connection's client.
			connected, api := ctx, client.API()
			if linking {
				if err := b.signIn(ctx); err != nil {
					return err
				}
			}
			self, err := client.Self(ctx)
			if err != nil {
				return err
			}
			b.setMe(self.ID)
			emit(object{"type": "status", "online": true})
			return b.feed.Run(ctx, client.API(), self.ID, updates.AuthOptions{OnStart: func(ctx context.Context) {
				b.setUp(true)
				first := linking
				if linking {
					linking = false
					emit(object{"type": "linked"})
				}
				// Live messages keep coming while old ones load.
				go func() {
					if err := b.catchUp(connected, api, first); err != nil && connected.Err() == nil {
						emit(object{"type": "notice", "text": "Some Telegram chats did not load. The next sync tries again"})
					}
					if first {
						emit(object{"type": "history", "progress": 100, "done": true})
					}
					emit(object{"type": "caught_up"})
				}()
			}})
		})
		b.setUp(false)
		emit(object{"type": "status", "online": false})
		if stop := explain(err); stop != nil {
			if errors.Is(stop, errUnlinked) {
				_ = b.saved.forgetAll(b.ctx)
			}
			return stop
		}
		if linking {
			return errors.New("Telegram did not answer. Try again later")
		}
		if time.Since(start) > 10*time.Minute {
			wait = time.Second
		}
		time.Sleep(wait)
	}
}

// explain says why to stop, or returns nil when trying again may help.
func explain(err error) error {
	switch {
	case err == nil:
		return nil
	case tgerr.Is(err, "AUTH_KEY_UNREGISTERED", "SESSION_REVOKED", "SESSION_EXPIRED", "USER_DEACTIVATED", "AUTH_KEY_DUPLICATED"):
		return errUnlinked
	case tgerr.Is(err, "USER_DEACTIVATED_BAN"):
		return errors.New("Telegram banned this account. Open Telegram to see why")
	case tgerr.Is(err, "API_ID_INVALID", "API_ID_PUBLISHED_FLOOD"):
		return fmt.Errorf("%w: Telegram refused the API ID. Link again with your own key from my.telegram.org", errUnlinked)
	case errors.Is(err, errUnlinked), errors.Is(err, errLogin):
		return err
	}
	return nil
}

var errLogin = errors.New("the Telegram login did not finish")

// signIn shows a code to scan with Telegram on your phone, and asks for the password if the account has one.
func (b *bridge) signIn(ctx context.Context) error {
	id, hash, err := b.saved.keys(ctx)
	if err != nil {
		return err
	}
	b.signing.Store(true)
	defer b.signing.Store(false)
	scanned := qrlogin.OnLoginToken(b.login)
	wrong := false
	password := func(ctx context.Context) (string, error) {
		emit(object{"type": "password", "wrong": wrong})
		select {
		case line := <-pipe.Logins:
			var answer struct {
				Password string `json:"password"`
			}
			if json.Unmarshal([]byte(line), &answer) != nil || answer.Password == "" {
				return "", errLogin
			}
			return answer.Password, nil
		case <-time.After(15 * time.Minute):
			return "", errLogin
		case <-ctx.Done():
			return "", ctx.Err()
		}
	}
	qr := qrlogin.NewQR(b.client.API(), id, hash, qrlogin.Options{Migrate: b.client.MigrateTo, Password: password})
	show := func(ctx context.Context, token qrlogin.Token) error {
		emit(object{"type": "qr", "code": token.URL(), "net": "telegram"})
		return nil
	}
	waiting, cancel := context.WithTimeout(ctx, 15*time.Minute)
	_, err = qr.Auth(waiting, scanned, show)
	cancel()
	// The code was scanned, so only the password is asked again, not a new scan.
	for tries := 0; tries < 4 && tgerr.Is(err, "PASSWORD_HASH_INVALID"); tries++ {
		wrong = true
		var word string
		if word, err = password(ctx); err == nil {
			_, err = auth.NewClient(b.client.API(), crypto.DefaultRand(), id, hash).Password(ctx, word)
		}
	}
	switch {
	case err == nil:
		return nil
	case tgerr.Is(err, "PASSWORD_HASH_INVALID"):
		return fmt.Errorf("%w: that password was wrong too often", errLogin)
	case errors.Is(err, errLogin), errors.Is(err, context.DeadlineExceeded):
		return errLogin
	}
	// Telegram's error names hold no secrets, only what failed.
	if rpc, ok := tgerr.As(err); ok {
		return fmt.Errorf("%w (%s)", errLogin, rpc.Type)
	}
	return errLogin
}

// logOut asks Telegram to drop this Mac from your devices. Unlinking goes on if it cannot.
func (b *bridge) logOut() {
	client, err := b.newClient()
	if err != nil {
		return
	}
	b.client = client
	ctx, cancel := context.WithTimeout(b.ctx, 20*time.Second)
	defer cancel()
	_ = client.Run(ctx, func(ctx context.Context) error {
		_, err := client.API().AuthLogOut(ctx)
		return err
	})
}

func (b *bridge) setUp(up bool) {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.up = up
}

// live is the connection to send on, while there is one.
func (b *bridge) live() (*telegram.Client, *updates.Manager, bool) {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.client, b.feed, b.up && b.me != 0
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

// chores answers requests for media, one at a time.
func (b *bridge) chores() {
	for ask := range pipe.Fetches {
		b.fetch(ask[0], ask[1])
	}
}

// waited sleeps when Telegram asks still to slow down, and says whether to try again.
func waited(ctx context.Context, err error) bool {
	d, ok := tgerr.AsFloodWait(err)
	if !ok || d > mostWait {
		return false
	}
	select {
	case <-time.After(d + time.Second):
		return true
	case <-ctx.Done():
		return false
	}
}

func (b *bridge) deliver(events []object, rooms object, people []object) {
	kept := []object{}
	for _, event := range events {
		if event != nil {
			kept = append(kept, event)
		}
	}
	if len(kept) == 0 && len(rooms) == 0 && len(people) == 0 {
		return
	}
	out := object{"events": kept, "rooms": rooms}
	if len(people) > 0 {
		out["people"] = people
	}
	if me := b.own(); me != 0 {
		out["me"] = userID(me)
	}
	pipe.Deliver(out)
}
