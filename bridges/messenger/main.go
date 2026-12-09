// still-messenger reads and writes Facebook Messenger chats for still, as the
// website does. Encrypted chats use a device of their own, which is registered
// once, while linking.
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
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/rs/zerolog"
	"github.com/rs/zerolog/log"
	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
	"go.mau.fi/util/exhttp"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/store/sqlstore"
	"go.mau.fi/whatsmeow/types/events"
	waLog "go.mau.fi/whatsmeow/util/log"
	"still/meta"
	"still/pipe"
)

// The page Messenger gives out goes stale, so it is loaded again this often.
const freshFor = 20 * time.Hour

type object = pipe.Object

var (
	emit        = pipe.Emit
	errUnlinked = errors.New("Messenger is not linked")
	errFile     = errors.New("the session file could not be written")
)

func main() {
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "still starts this program: still --messenger link")
		os.Exit(2)
	}
	// Parts of the library use the global logger.
	log.Logger = zerolog.Nop()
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
	ctx       context.Context
	saved     saved
	container *sqlstore.Container
	// linking is true until a new login is saved.
	linking bool
	// again ends the current connection and starts a fresh one.
	again chan error

	mu     sync.Mutex
	me     int64
	plain  *messagix.Client
	secret *whatsmeow.Client
	// Both connections have to be up before still says it is live.
	plainUp, secretUp, online bool

	work    []func()
	wake    chan struct{}
	release sync.Mutex
	// Only the worker uses these.
	sync syncing
	// pinLeft is the tries Messenger reported. historyOn means this Mac is already enrolled.
	pinLeft    *int
	historyOn  atomic.Bool
	historyAsk bool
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
	container := sqlstore.NewWithDB(db, "sqlite3", waLog.Noop)
	if err = container.Upgrade(ctx); err != nil {
		return fmt.Errorf("session file: %w", err)
	}
	keep, err := openSaved(ctx, db)
	if err != nil {
		return fmt.Errorf("session file: %w", err)
	}
	login, err := keep.login(ctx)
	if err != nil {
		return fmt.Errorf("session file: %w", err)
	}
	b := &bridge{ctx: ctx, saved: keep, container: container, again: make(chan error, 1), wake: make(chan struct{}, 1)}
	if device, err := keep.historyDevice(ctx); err != nil {
		return fmt.Errorf("session file: %w", err)
	} else if device != nil {
		b.historyOn.Store(true)
	}
	switch {
	case mode == "unlink":
		if err = b.forgetAll(); err == nil {
			emit(object{"type": "unlinked"})
		}
		return err
	case mode == "link" && login != "":
		return errors.New("Messenger is already linked")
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
	jar := &cookies.Cookies{Platform: types.Facebook}
	if err = json.Unmarshal([]byte(login), jar); err != nil || len(jar.GetMissingCookieNames()) > 0 {
		return errors.New("that is not a Facebook login")
	}
	b.linking = mode == "link"
	return b.stay(jar)
}

// stay keeps both connections up. It returns only to give up.
func (b *bridge) stay(jar *cookies.Cookies) error {
	b.sync.restart()
	b.sync.first = b.linking
	go b.worker()
	go b.chores(jar)
	go pipe.Serve(b.send)
	go b.historian(liveBackup{b})
	for wait := time.Second; ; wait = min(wait*2, 5*time.Minute) {
		start := time.Now()
		err := b.connect(jar)
		if err == nil {
			select {
			case err = <-b.again:
			case <-time.After(freshFor):
			}
		}
		b.disconnect()
		if stop := explain(err); stop != nil {
			if b.linking && errors.Is(stop, errUnlinked) {
				return errors.New("Facebook did not accept that login. Sign in again")
			}
			return b.gaveUp(stop)
		}
		if b.linking {
			return errors.New("Facebook did not answer. Try again later")
		}
		if time.Since(start) > 10*time.Minute {
			wait = time.Second
		}
		time.Sleep(wait)
	}
}

// stopped is an error that trying again cannot fix.
type stopped struct{ error }

func (s stopped) Unwrap() error { return s.error }

// explain says why to stop, or returns nil when trying again may help.
func explain(err error) error {
	var stop stopped
	if errors.As(err, &stop) {
		return stop.error
	}
	why := meta.Explain(err, "Facebook", "facebook.com")
	if errors.Is(why, meta.ErrLoggedOut) {
		return errUnlinked
	}
	return why
}

func (b *bridge) gaveUp(err error) error {
	if errors.Is(err, errUnlinked) {
		_ = b.forgetAll()
	}
	return err
}

func (b *bridge) forgetAll() error {
	devices, err := b.container.GetAllDevices(b.ctx)
	if err != nil {
		return err
	}
	for _, device := range devices {
		if err = device.Delete(b.ctx); err != nil {
			return err
		}
	}
	return b.saved.forgetAll(b.ctx)
}

func (b *bridge) connect(jar *cookies.Cookies) error {
	select {
	case <-b.again:
	default:
	}
	client := messagix.NewClient(jar, zerolog.Nop(), &messagix.Config{ClientSettings: exhttp.SensibleClientSettings})
	user, first, err := client.LoadMessagesPage(b.ctx)
	if err != nil {
		return err
	}
	me := user.GetFBID()
	if me == 0 || me != jar.GetUserID() {
		return stopped{errors.New("Facebook opened a different account than the login is for")}
	}
	if err = b.device(client, me); err != nil {
		return err
	}
	if b.saveLogin(jar) != nil {
		return stopped{errFile}
	}
	if b.linking {
		b.linking = false
		emit(object{"type": "linked"})
	}
	secret, err := client.PrepareE2EEClient()
	if err != nil {
		return err
	}
	// Meta is told a message arrived only after still has saved it.
	secret.SynchronousAck = true
	secret.EnableDecryptedEventBuffer = true
	secret.UseRetryMessageStore = false
	secret.SetMediaHTTPClient(&http.Client{Transport: pipe.Capped{RoundTripper: http.DefaultTransport.(*http.Transport).Clone()}})
	secret.AddEventHandlerWithSuccessStatus(b.handleSecret)
	client.SetEventHandler(func(_ context.Context, evt any) { b.handlePlain(client, first, evt) })
	b.mu.Lock()
	b.me, b.plain, b.secret = me, client, secret
	b.mu.Unlock()
	if err = client.Connect(b.ctx); err != nil {
		return err
	}
	if err = secret.Connect(); err != nil {
		return err
	}
	if !b.historyOn.Load() && !b.historyAsk {
		b.historyAsk = true
		emit(object{"type": "pin"})
	}
	return nil
}

// device gives the client its key for encrypted chats. Every registration adds
// a device to the account, which the person's contacts can be told about, so
// only linking may do it.
func (b *bridge) device(client *messagix.Client, me int64) error {
	device, err := b.container.GetFirstDevice(b.ctx)
	if err != nil {
		return stopped{errFile}
	}
	mine := device.ID != nil && int64(device.ID.UserInt()) == me
	if !mine && !b.linking {
		return stopped{errUnlinked}
	}
	if !mine && device.ID != nil {
		if err = device.Delete(b.ctx); err != nil {
			return stopped{errFile}
		}
		device = b.container.NewDevice()
	}
	client.SetDevice(device)
	if mine {
		return nil
	}
	if err = client.RegisterE2EE(b.ctx, me); err != nil {
		return stopped{errors.New(registerRefusal(err))}
	}
	if err = device.Save(b.ctx); err != nil {
		return stopped{errFile}
	}
	return nil
}

func (b *bridge) disconnect() {
	plain, secret := b.clients()
	if plain != nil {
		plain.SetEventHandler(nil)
		plain.Disconnect()
	}
	if secret != nil {
		secret.Disconnect()
	}
	b.up(&b.plainUp, false)
	b.up(&b.secretUp, false)
}

func (b *bridge) clients() (*messagix.Client, *whatsmeow.Client) {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.plain, b.secret
}

func (b *bridge) own() int64 {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.me
}

func (b *bridge) up(which *bool, up bool) {
	b.mu.Lock()
	defer b.mu.Unlock()
	*which = up
	if online := b.plainUp && b.secretUp; online != b.online {
		b.online = online
		emit(object{"type": "status", "online": online})
	}
}

func (b *bridge) restart(err error) {
	select {
	case b.again <- err:
	default:
	}
}

func (b *bridge) saveLogin(jar *cookies.Cookies) error {
	login, err := json.Marshal(jar)
	if err != nil {
		return err
	}
	return b.saved.setLogin(b.ctx, string(login))
}

// chores fetches attachments one at a time, drops expired ones, lets waiting
// messages through, and keeps the login current.
func (b *bridge) chores(jar *cookies.Cookies) {
	tick := time.NewTicker(15 * time.Second)
	for {
		select {
		case ask := <-pipe.Fetches:
			b.fetch(ask[0], ask[1])
		case <-tick.C:
			_ = b.saved.forgetExpired(b.ctx)
			if b.own() != 0 {
				if rooms, err := b.saved.undescribed(b.ctx); err == nil {
					for _, room := range rooms {
						b.noteUnknown(room)
					}
				}
				b.letThrough()
				_ = b.saveLogin(jar)
				b.later(b.overdue)
			}
		}
	}
}

// later hands work to the one worker, in order. It never waits, because the
// connection that calls it also brings the answers the worker waits for.
func (b *bridge) later(work func()) {
	b.mu.Lock()
	b.work = append(b.work, work)
	b.mu.Unlock()
	select {
	case b.wake <- struct{}{}:
	default:
	}
}

func (b *bridge) worker() {
	for range b.wake {
		for {
			b.mu.Lock()
			work := b.work
			b.work = nil
			b.mu.Unlock()
			if len(work) == 0 {
				break
			}
			for _, do := range work {
				do()
			}
		}
	}
}

func (b *bridge) handlePlain(client *messagix.Client, first *table.LSTable, evt any) {
	switch evt := evt.(type) {
	case *table.LSTable:
		b.later(func() {
			b.table(client, evt)
			// This moves Meta's bookmark, so it comes after still has saved the messages.
			client.PostHandlePublishResponse(evt)
		})
	case *messagix.ConnectedEvent:
		b.up(&b.plainUp, true)
		b.later(func() {
			b.sync.restart()
			b.table(client, first)
			b.sync.loaded = true
			b.settle()
			emit(object{"type": "caught_up"})
		})
	case *messagix.ReconnectedEvent:
		b.up(&b.plainUp, true)
		b.later(b.sync.restart)
	case *messagix.TransientDisconnectEvent:
		b.up(&b.plainUp, false)
		if explain(evt.Err) != nil || errors.Is(evt.Err, messagix.ErrFatalSocketSyncError) {
			b.restart(evt.Err)
		}
	case *messagix.PermanentErrorEvent:
		b.up(&b.plainUp, false)
		b.restart(evt.Err)
	}
}

// handleSecret returns false when the message should come again.
func (b *bridge) handleSecret(evt any) bool {
	stop := func(why string) { b.restart(stopped{errors.New(why)}) }
	switch evt := evt.(type) {
	case *events.FBMessage:
		return b.hold(evt)
	case *events.Receipt:
		b.secretReceipt(evt)
	case *events.Connected:
		b.up(&b.secretUp, true)
	case *events.Disconnected, *events.KeepAliveTimeout:
		b.up(&b.secretUp, false)
	case *events.KeepAliveRestored:
		b.up(&b.secretUp, true)
	case *events.CATRefreshError:
		b.restart(evt.Error)
	case *events.LoggedOut:
		// The key is gone. Making a new one is the person's decision.
		b.restart(stopped{errUnlinked})
	case *events.StreamReplaced:
		stop("another still is already using this link")
	case *events.ClientOutdated:
		stop("Messenger needs a newer bridge; update mautrix-meta")
	case *events.TemporaryBan:
		stop("Messenger temporarily banned this account")
	case *events.ConnectFailure:
		switch evt.Reason {
		case events.ConnectFailureGeneric, events.ConnectFailureInternalServerError, events.ConnectFailureServiceUnavailable:
			b.restart(nil)
		default:
			stop("Messenger refused the connection for encrypted chats. Unlink it, then link it again")
		}
	}
	return true
}

// registerRefusal says why Messenger did not take this Mac for encrypted chats. The library's
// reasons hold no keys or tokens, only what step failed, so the person can see them.
func registerRefusal(err error) string {
	const lead = "Messenger did not accept this Mac for encrypted chats"
	switch {
	case errors.Is(err, messagix.ErrICDCUnauthorized):
		return lead + ": Facebook did not trust this sign-in for them. Unlink Messenger, sign in again, and link it"
	case strings.Contains(err.Error(), "failed to send request"):
		return lead + ": Facebook could not be reached. Check the connection and try again"
	}
	reason := err.Error()
	if len(reason) > 160 {
		reason = reason[:160]
	}
	return lead + " (" + reason + "). Try again later"
}
