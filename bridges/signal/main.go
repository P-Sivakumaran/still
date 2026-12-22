// still-signal is a Signal linked device for still.
//
// It saves text that arrives while it is open, and tells Signal a message
// arrived only after still has saved it. It does not send read receipts or
// typing, and it does not ask for a message backup. Older history stays on
// the phone. bridges/pipe describes the pipe. See SECURITY.md.
package main

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/google/uuid"
	"github.com/rs/zerolog"
	"go.mau.fi/util/dbutil"
	"still/pipe"
	"still/signal/convert"

	"go.mau.fi/mautrix-signal/pkg/libsignalgo"
	"go.mau.fi/mautrix-signal/pkg/signalmeow"
	"go.mau.fi/mautrix-signal/pkg/signalmeow/events"
	"go.mau.fi/mautrix-signal/pkg/signalmeow/protobuf/signalpb"
	"go.mau.fi/mautrix-signal/pkg/signalmeow/store"
	"go.mau.fi/mautrix-signal/pkg/signalmeow/types"
)

const notYet = "still cannot send this yet"

type object = pipe.Object

var emit = pipe.Emit

func main() {
	zerolog.SetGlobalLevel(zerolog.Disabled)
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "still starts this program: still --signal link")
		os.Exit(2)
	}
	if err := run(os.Args[1], os.Args[2]); err != nil {
		emit(object{"type": "error", "text": err.Error(), "unlinked": errors.Is(err, errUnlinked)})
		os.Exit(1)
	}
}

var errUnlinked = errors.New("Signal is not linked")

func run(mode, dir string) error {
	if mode != "link" && mode != "sync" && mode != "unlink" {
		return fmt.Errorf("unknown mode %q", mode)
	}
	ctx := context.Background()
	raw, err := pipe.Open(filepath.Join(dir, "session.db"))
	if err != nil {
		return err
	}
	defer raw.Close()
	db, err := dbutil.NewWithDB(raw, "sqlite3")
	if err != nil {
		return errors.New("open session")
	}
	container := store.NewStore(db, dbutil.ZeroLogger(zerolog.Nop()))
	if err = container.Upgrade(ctx); err != nil {
		return errors.New("open session")
	}
	device, err := loggedIn(ctx, container)
	if err != nil {
		return err
	}
	if mode == "link" && device != nil {
		return errors.New("Signal is already linked; use --signal sync")
	}
	if mode != "link" && device == nil {
		return errUnlinked
	}
	clocks, err := openTimers(ctx, raw)
	if err != nil {
		return errors.New("open session")
	}
	b := &bridge{ctx: ctx, container: container, timers: clocks, names: map[uuid.UUID]string{}, rooms: map[string]string{}}
	if mode == "link" {
		device, err = b.link()
		if err != nil {
			return err
		}
	}
	b.client = signalmeow.NewClient(device, zerolog.Nop(), b.handle)
	if mode == "unlink" {
		return b.unlink()
	}
	return b.start()
}

func loggedIn(ctx context.Context, container *store.Container) (*store.Device, error) {
	devices, err := container.GetAllDevices(ctx)
	if err != nil {
		return nil, errors.New("read session")
	}
	for _, device := range devices {
		if device.IsDeviceLoggedIn() {
			return device, nil
		}
	}
	return nil, nil
}

type bridge struct {
	ctx       context.Context
	container *store.Container
	client    *signalmeow.Client
	timers    timers

	mu    sync.Mutex
	names map[uuid.UUID]string
	rooms map[string]string
	once  sync.Once
}

func (b *bridge) link() (*store.Device, error) {
	// allowBackup is false, so linking does not pull a message backup.
	for resp := range signalmeow.PerformProvisioning(b.ctx, b.container, "still", false) {
		if resp.Err != nil {
			return nil, linkErr(resp.Err)
		}
		switch resp.State {
		case signalmeow.StateProvisioningURLReceived:
			emit(object{"type": "qr", "code": resp.ProvisioningURL})
		case signalmeow.StateProvisioningDataReceived:
			if resp.ProvisioningData == nil || resp.ProvisioningData.ACI == uuid.Nil {
				return nil, errors.New("linking failed")
			}
			emit(object{"type": "linked"})
			device, err := b.container.DeviceByACI(b.ctx, resp.ProvisioningData.ACI)
			if err != nil || device == nil || !device.IsDeviceLoggedIn() {
				return nil, errors.New("linking failed")
			}
			return device, nil
		default:
			return nil, errors.New("linking failed")
		}
	}
	return nil, errors.New("the code was not scanned in time")
}

// Signal closes the provisioning socket about a minute after the code appears.
// That is a websocket read error, not a deadline, and it must not be shown raw: some link errors carry keys.
func linkErr(err error) error {
	var denied signalmeow.DeviceLinkError
	if errors.As(err, &denied) {
		return fmt.Errorf("Signal refused the link (http %d)", denied.StatusCode)
	}
	if errors.Is(err, context.DeadlineExceeded) || strings.Contains(err.Error(), "failed to read websocket message") {
		return errors.New("the code was not scanned in time")
	}
	return errors.New("linking failed")
}

func (b *bridge) start() error {
	b.client.SyncContactsOnConnect = true
	status, err := b.client.StartReceiveLoops(b.ctx)
	if err != nil {
		return errors.New("could not connect to Signal")
	}
	go b.watch(status)
	go b.chores()
	go pipe.Serve(b.send)
	select {}
}

func (b *bridge) unlink() error {
	status, err := b.client.StartReceiveLoops(b.ctx)
	if err != nil {
		return errors.New("could not connect to Signal")
	}
	if err = waitOnline(status); err != nil {
		return err
	}
	if err = b.client.Unlink(b.ctx); err != nil {
		return errors.New("Signal did not remove this device. Remove still under Linked devices on your phone")
	}
	if err = b.container.DeleteDevice(b.ctx, &b.client.Store.DeviceData); err != nil {
		return errors.New("the session file could not be updated")
	}
	emit(object{"type": "unlinked"})
	return nil
}

func waitOnline(status <-chan signalmeow.SignalConnectionStatus) error {
	timer := time.NewTimer(30 * time.Second)
	defer timer.Stop()
	for {
		select {
		case s, ok := <-status:
			if !ok {
				return errors.New("Signal did not answer")
			}
			switch s.Event {
			case signalmeow.SignalConnectionEventConnected:
				return nil
			case signalmeow.SignalConnectionEventLoggedOut, signalmeow.SignalConnectionEventFatalError:
				return errUnlinked
			}
		case <-timer.C:
			return errors.New("Signal did not answer; remove still under Linked devices on your phone")
		}
	}
}

func (b *bridge) watch(status <-chan signalmeow.SignalConnectionStatus) {
	for s := range status {
		switch s.Event {
		case signalmeow.SignalConnectionEventConnected:
			emit(object{"type": "status", "online": true})
		case signalmeow.SignalConnectionEventDisconnected, signalmeow.SignalConnectionEventError:
			emit(object{"type": "status", "online": false})
		case signalmeow.SignalConnectionEventLoggedOut, signalmeow.SignalConnectionEventFatalError:
			emit(object{"type": "error", "text": "Signal unlinked this device", "unlinked": true})
			os.Exit(1)
		}
	}
}

func (b *bridge) chores() {
	for ask := range pipe.Fetches {
		emit(object{"type": ask[0], "id": ask[1], "error": "still cannot open this yet"})
	}
}

func (b *bridge) handle(evt events.SignalEvent) bool {
	switch evt := evt.(type) {
	case *events.ChatEvent:
		return b.chat(evt)
	case *events.ContactList:
		b.contacts(evt.Contacts)
		return true
	case *events.QueueEmpty:
		b.once.Do(func() {
			emit(object{"type": "notice", "text": "Older messages stay on your phone. New ones are saved while still is open."})
			emit(object{"type": "caught_up"})
		})
		return true
	case *events.LoggedOut:
		emit(object{"type": "error", "text": "Signal unlinked this device", "unlinked": true})
		os.Exit(1)
		return true
	default:
		// Edits, reactions, calls, and the rest are acknowledged so Signal does not retry them.
		return true
	}
}

func (b *bridge) chat(evt *events.ChatEvent) bool {
	dm, ok := evt.Event.(*signalpb.DataMessage)
	if !ok {
		return true
	}
	room, ok := roomOf(evt.Info.ChatID)
	if !ok {
		return true
	}
	sender, ok := convert.Sender(evt.Info.Sender.String())
	if !ok {
		return true
	}
	if gone := dm.GetDelete().GetTargetSentTimestamp(); gone != 0 {
		pipe.Deliver(object{"events": []object{convert.Deletion(room, sender, int64(gone))}, "me": "@sg/" + b.client.Store.ACI.String()})
		return true
	}
	changed := dm.GetFlags()&uint32(signalpb.DataMessage_EXPIRATION_TIMER_UPDATE) != 0
	body := dm.GetBody()
	if changed || dm.GetIsViewOnce() || strings.TrimSpace(body) != "" {
		if err := b.follow(room, dm); err != nil {
			// Signal sends it again. Forgetting a timer would leave messages that should disappear.
			return false
		}
	}
	if changed || dm.GetIsViewOnce() || strings.TrimSpace(body) == "" {
		return true
	}
	name := b.nameOf(evt.Info.Sender)
	if b.client.Store.ACI == evt.Info.Sender {
		name = "me"
	}
	if name == "" {
		name = "Signal"
	}
	ts := int64(dm.GetTimestamp())
	if ts == 0 {
		ts = int64(evt.Info.ServerTimestamp)
	}
	event := convert.Text(room, sender, name, body, ts)
	convert.Ends(event, time.Now(), dm.GetExpireTimer())
	batch := object{
		"events": []object{event},
		"me":     "@sg/" + b.client.Store.ACI.String(),
	}
	if label := b.remember(room, name); label != "" {
		batch["rooms"] = object{room: label}
	}
	// Deliver returns only after still has saved the batch, and the delivery receipt follows this return.
	pipe.Deliver(batch)
	return true
}

// follow keeps the disappearing time of a direct chat, which every ordinary message carries.
func (b *bridge) follow(room string, dm *signalpb.DataMessage) error {
	if _, direct := convert.DirectACI(room); !direct {
		return nil
	}
	known, err := b.timers.of(b.ctx, room)
	if err != nil {
		return err
	}
	next := known.Next(dm.GetExpireTimer(), dm.GetExpireTimerVersion())
	if next == known {
		return nil
	}
	return b.timers.keep(b.ctx, room, next)
}

func (b *bridge) contacts(list []*types.Recipient) {
	rooms := object{}
	people := []object{}
	b.mu.Lock()
	for _, person := range list {
		if person == nil || person.ACI == uuid.Nil {
			continue
		}
		name := convert.DisplayName(person.ContactName, person.Nickname, person.Profile.Name, person.E164)
		if name == "" {
			continue
		}
		room, ok := convert.DirectRoom(person.ACI.String())
		if !ok {
			continue
		}
		b.names[person.ACI] = name
		b.rooms[room] = name
		rooms[room] = name
		one := object{"id": room, "name": name, "saved": strings.TrimSpace(person.ContactName) != ""}
		if strings.HasPrefix(person.E164, "+") {
			one["phone"] = person.E164
		}
		people = append(people, one)
	}
	b.mu.Unlock()
	pipe.Deliver(object{
		"rooms":  rooms,
		"people": people,
		"events": []object{},
		"me":     "@sg/" + b.client.Store.ACI.String(),
	})
}

func (b *bridge) nameOf(id uuid.UUID) string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.names[id]
}

func (b *bridge) remember(room, speaker string) string {
	b.mu.Lock()
	defer b.mu.Unlock()
	if known := b.rooms[room]; known != "" {
		return known
	}
	if speaker != "" && speaker != "me" && speaker != "Signal" {
		b.rooms[room] = speaker
		return speaker
	}
	return ""
}

func (b *bridge) send(line string) {
	req, err := pipe.Parse(line)
	refuse := func() {
		emit(object{"type": "sent", "n": req.N, "error": notYet})
	}
	if err != nil || req.File != nil || req.React != nil || req.Delete != nil || req.Edit != nil || strings.TrimSpace(req.Text) == "" {
		refuse()
		return
	}
	aci, ok := convert.DirectACI(req.Chat)
	if !ok {
		refuse()
		return
	}
	id, err := uuid.Parse(aci)
	if err != nil {
		refuse()
		return
	}
	timer, err := b.timers.of(b.ctx, req.Chat)
	if err != nil {
		emit(object{"type": "sent", "n": req.N, "error": "Not sent: still could not read this chat's timer"})
		return
	}
	body := req.Text
	now := time.Now()
	ts := uint64(now.UnixMilli())
	message := &signalpb.DataMessage{Body: &body, Timestamp: &ts}
	if timer.Seconds > 0 {
		message.ExpireTimer = &timer.Seconds
		if timer.Version > 0 {
			message.ExpireTimerVersion = &timer.Version
		}
	}
	result := b.client.SendMessage(b.ctx, libsignalgo.NewACIServiceID(id), signalmeow.WrapDataMessage(message))
	if !result.WasSuccessful {
		emit(object{"type": "sent", "n": req.N, "error": "Signal did not accept the message"})
		return
	}
	// Signal does not send this Mac its own message back, so it is saved here.
	me := "@sg/" + b.client.Store.ACI.String()
	event := convert.Text(req.Chat, me, "me", body, int64(ts))
	convert.Ends(event, now, timer.Seconds)
	pipe.Deliver(object{"events": []object{event}, "me": me})
	emit(object{"type": "sent", "n": req.N})
}

func roomOf(chatID string) (string, bool) {
	if room, ok := convert.DirectRoom(chatID); ok {
		return room, true
	}
	return convert.GroupRoom(chatID)
}
