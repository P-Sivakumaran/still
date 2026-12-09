// still-whatsapp is a WhatsApp linked device for still.
//
// bridges/pipe describes how it talks to still. See SECURITY.md.
package main

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waE2E"
	"go.mau.fi/whatsmeow/proto/waHistorySync"
	"go.mau.fi/whatsmeow/store"
	"go.mau.fi/whatsmeow/store/sqlstore"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	waLog "go.mau.fi/whatsmeow/util/log"
	"still/pipe"
)

const batchSize = 100

type object = pipe.Object

var emit = pipe.Emit

func main() {
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "still starts this program: still --whatsapp link")
		os.Exit(2)
	}
	if err := run(os.Args[1], os.Args[2]); err != nil {
		emit(object{"type": "error", "text": err.Error(), "unlinked": errors.Is(err, errUnlinked)})
		os.Exit(1)
	}
}

var errUnlinked = errors.New("WhatsApp is not linked")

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
		return fmt.Errorf("open session: %w", err)
	}
	device, err := container.GetFirstDevice(ctx)
	if err != nil {
		return fmt.Errorf("read session: %w", err)
	}
	if mode == "link" && device.ID != nil {
		return errors.New("WhatsApp is already linked; use --whatsapp sync")
	}
	if mode != "link" && device.ID == nil {
		return errUnlinked
	}

	// The name shown under Linked devices on the phone.
	name := "still"
	store.DeviceProps.Os = &name
	// The library can log message contents and keys, so it logs nothing.
	client := whatsmeow.NewClient(device, waLog.Noop)
	// WhatsApp is told a message arrived only after still has saved it.
	client.SynchronousAck = true
	client.EnableDecryptedEventBuffer = true
	client.UseRetryMessageStore = false
	// History is fetched inside the message handler, so it is acknowledged only once saved.
	client.ManualHistorySyncDownload = true
	client.DisableManualHistorySyncReceipt = true
	transport := http.DefaultTransport.(*http.Transport).Clone()
	client.SetMediaHTTPClient(&http.Client{Transport: pipe.Capped{RoundTripper: transport}})
	keys, err := openKeyring(ctx, db)
	if err == nil {
		err = keys.forgetExpired(ctx)
	}
	if err != nil {
		return fmt.Errorf("photo keys: %w", err)
	}
	b := &bridge{ctx: ctx, client: client, keys: keys}
	if mode == "unlink" {
		return b.unlink()
	}
	client.AddEventHandlerWithSuccessStatus(b.handle)
	var codes <-chan whatsmeow.QRChannelItem
	if mode == "link" {
		if codes, err = client.GetQRChannel(ctx); err != nil {
			return err
		}
	}
	if err = client.Connect(); err != nil {
		return fmt.Errorf("connect to WhatsApp: %w", err)
	}
	go b.chores()
	go pipe.Serve(b.send)
	go b.tellRead()
	go b.resendHistory()
	go b.faces()
	for item := range codes {
		switch item.Event {
		case "code":
			emit(object{"type": "qr", "code": item.Code})
		case "success":
			emit(object{"type": "linked"})
		case "timeout":
			return errors.New("the code was not scanned in time")
		default:
			if item.Error != nil {
				return fmt.Errorf("linking failed: %w", item.Error)
			}
			if item.PasskeyRequest != nil {
				return errors.New("this account needs a passkey to link a device, which still does not support yet")
			}
			return fmt.Errorf("linking failed: %s", item.Event)
		}
	}
	select {}
}

type bridge struct {
	ctx    context.Context
	client *whatsmeow.Client
	keys   keyring

	mu      sync.Mutex
	known   map[types.JID]bool
	aliases object
	// The phone's answers to requests to upload media again, by message id.
	retries map[types.MessageID]chan *events.MediaRetry
	// After the phone fails to answer, others wait instead of each waiting in turn.
	quietUntil time.Time
}

// newAliases pairs each hidden id with its phone number, once per run. still
// uses them to repair rows it saved before the number was known.
func (b *bridge) newAliases() object {
	b.mu.Lock()
	defer b.mu.Unlock()
	fresh := b.aliases
	b.aliases = nil
	return fresh
}

// me is how still tells your messages from a contact who calls themselves "me".
func (b *bridge) me() string {
	if b.client.Store.ID == nil {
		return ""
	}
	return "@wa/" + b.canonical(*b.client.Store.ID).String()
}

func (b *bridge) learn(hidden, phone types.JID) {
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.known[hidden] {
		return
	}
	if b.known == nil {
		b.known = map[types.JID]bool{}
	}
	if b.aliases == nil {
		b.aliases = object{}
	}
	b.known[hidden] = true
	b.aliases["wa/"+hidden.String()] = "wa/" + phone.String()
}

// chores fetches attachments one at a time and drops expired keys.
func (b *bridge) chores() {
	tick := time.NewTicker(30 * time.Second)
	for {
		select {
		case ask := <-pipe.Fetches:
			b.fetch(ask[0], ask[1])
		case <-tick.C:
			_ = b.keys.forgetExpired(b.ctx)
		}
	}
}

// event converts a message and keeps its photo key, if it has one.
func (b *bridge) event(evt *events.Message) object {
	event := convert(evt, b)
	if err := b.keys.note(b.ctx, evt, event); err != nil {
		// A key that outlives its deleted message is worse than a restart.
		emit(object{"type": "error", "text": "the session file could not be written"})
		os.Exit(1)
	}
	return event
}

func (b *bridge) unlink() error {
	connected := make(chan struct{}, 1)
	b.client.AddEventHandler(func(evt any) {
		if _, ok := evt.(*events.Connected); ok {
			connected <- struct{}{}
		}
	})
	if err := b.client.Connect(); err != nil {
		return err
	}
	select {
	case <-connected:
	case <-time.After(30 * time.Second):
		return errors.New("WhatsApp did not answer; remove still under Linked devices on your phone")
	}
	if err := b.client.Logout(b.ctx); err != nil {
		return err
	}
	if err := b.keys.forgetAll(b.ctx); err != nil {
		return err
	}
	emit(object{"type": "unlinked"})
	return nil
}

func (b *bridge) handle(evt any) bool {
	switch evt := evt.(type) {
	case *events.Message:
		if notice := evt.Message.GetProtocolMessage().GetHistorySyncNotification(); notice != nil && evt.Info.IsFromMe {
			return b.fetchHistory(evt.Info.ID, notice)
		}
		b.deliver([]object{b.event(evt)}, nil)
	case *events.Receipt:
		if r, ok := receipt(evt, b); ok {
			pipe.Hear(r)
		} else if r, ok = readElsewhere(evt, b); ok {
			pipe.Hear(r)
		}
	case *events.MarkChatAsRead:
		if r, ok := markedElsewhere(evt, b); ok {
			pipe.Hear(r)
		}
	case *events.GroupInfo:
		if len(evt.Join)+len(evt.Leave) > 0 {
			go b.groupSize(evt.JID)
		}
	case *events.MediaRetry:
		b.answerRetry(evt)
	case *events.Picture:
		askFace(b.canonical(evt.JID))
	case *events.UserAbout:
		if person := b.canonical(evt.JID); person.Server == types.DefaultUserServer || person.Server == types.HiddenUserServer {
			go pipe.Deliver(object{"events": []object{}, "rooms": object{}, "faces": []object{{"id": roomID(person), "about": aboutLine(evt.Status)}}, "aliases": b.newAliases(), "me": b.me()})
		}
	case *events.UndecryptableMessage:
		b.deliver([]object{missed(evt, b)}, nil)
	case *events.Disconnected:
		emit(object{"type": "status", "online": false})
	case *events.KeepAliveTimeout:
		emit(object{"type": "status", "online": false})
	case *events.KeepAliveRestored:
		emit(object{"type": "status", "online": true})
	case *events.Connected:
		emit(object{"type": "status", "online": true})
		go b.groupNames()
		go b.contactNames()
	case *events.AppStateSyncComplete:
		// The contact list arrives after the history that needs it.
		go b.contactNames()
	case *events.OfflineSyncCompleted:
		emit(object{"type": "caught_up"})
	case *events.LoggedOut:
		_ = b.keys.forgetAll(b.ctx)
		emit(object{"type": "error", "text": "WhatsApp unlinked this device", "unlinked": true})
		os.Exit(1)
	case *events.TemporaryBan:
		emit(object{"type": "error", "text": "WhatsApp temporarily banned this account: " + evt.String()})
		os.Exit(1)
	case *events.ClientOutdated:
		emit(object{"type": "error", "text": "WhatsApp needs a newer bridge; update whatsmeow"})
		os.Exit(1)
	case *events.StreamReplaced:
		emit(object{"type": "error", "text": "another still is already using this link"})
		os.Exit(1)
	}
	return true
}

// fetchHistory returns false when the chunk should be offered again on the next connection.
func (b *bridge) fetchHistory(id types.MessageID, notice *waE2E.HistorySyncNotification) bool {
	// true stores the phone number behind each hidden id before the messages are converted.
	data, err := b.client.DownloadHistorySync(b.ctx, notice, true)
	gone := errors.Is(err, whatsmeow.ErrMediaDownloadFailedWith403) ||
		errors.Is(err, whatsmeow.ErrMediaDownloadFailedWith404) || errors.Is(err, whatsmeow.ErrMediaDownloadFailedWith410)
	if err != nil && !gone {
		emit(object{"type": "history", "failed": true})
		return false
	}
	if err == nil {
		b.history(data)
		kind := data.GetSyncType()
		main := kind == waHistorySync.HistorySync_RECENT || kind == waHistorySync.HistorySync_FULL
		emit(object{"type": "history", "progress": data.GetProgress(), "done": main && data.GetProgress() >= 100})
	}
	_ = b.client.SendProtocolMessageReceipt(b.ctx, id, types.ReceiptTypeHistorySync)
	return true
}

func (b *bridge) history(data *waHistorySync.HistorySync) {
	for _, conversation := range data.GetConversations() {
		chat, err := types.ParseJID(conversation.GetID())
		if err != nil || skipChat(chat) {
			continue
		}
		rooms := object{}
		if name := conversation.GetName(); name != "" {
			rooms[roomID(b.canonical(chat))] = name
		}
		var batch []object
		for _, message := range conversation.GetMessages() {
			evt, err := b.client.ParseWebMessage(chat, message.GetMessage())
			if err != nil {
				continue
			}
			batch = append(batch, b.event(evt))
			if len(batch) == batchSize {
				b.deliver(batch, rooms)
				batch, rooms = nil, nil
			}
		}
		b.deliver(batch, rooms)
	}
}

func (b *bridge) groupNames() {
	groups, err := b.client.GetJoinedGroups(b.ctx)
	if err != nil {
		return
	}
	rooms, others := object{}, object{}
	for _, group := range groups {
		rooms[roomID(group.JID)] = group.Name
		// A community can come without its people.
		if len(group.Participants) > 1 {
			others[roomID(group.JID)] = len(group.Participants) - 1
		}
	}
	b.deliver(nil, rooms)
	pipe.Deliver(object{"events": []object{}, "others": others})
}

// groupSize tells still how many other people a group has, after someone joins or leaves.
func (b *bridge) groupSize(chat types.JID) {
	if group, err := b.client.GetGroupInfo(b.ctx, chat); err == nil && len(group.Participants) > 1 {
		pipe.Deliver(object{"events": []object{}, "others": object{roomID(chat): len(group.Participants) - 1}})
	}
}

// receipt is what someone else's phone says about messages of yours. Your own
// devices say the same things about messages you read, which readElsewhere takes.
func receipt(evt *events.Receipt, r resolver) (pipe.Receipt, bool) {
	seen := evt.Type == types.ReceiptTypeRead || evt.Type == types.ReceiptTypePlayed
	if evt.IsFromMe || skipChat(evt.Chat) || (!seen && evt.Type != types.ReceiptTypeDelivered) {
		return pipe.Receipt{}, false
	}
	chat := r.canonical(evt.Chat)
	out := pipe.Receipt{
		Room: roomID(chat), Person: "@wa/" + r.canonical(evt.Sender).String(), Seen: seen,
		At: evt.Timestamp.UnixMilli(), Direct: chat.Server != types.GroupServer,
	}
	for _, id := range evt.MessageIDs {
		out.IDs = append(out.IDs, eventID(chat, id))
	}
	return out, true
}

func (b *bridge) contactNames() {
	contacts, err := b.client.Store.Contacts.GetAllContacts(b.ctx)
	if err != nil {
		return
	}
	rooms := object{}
	var people []object
	for jid, contact := range contacts {
		person := b.canonical(jid)
		name := b.name(person)
		if name == "" {
			name = b.name(jid)
		}
		if name == "" {
			continue
		}
		rooms[roomID(person)] = name
		if own := b.client.Store.ID; own != nil && own.User == person.User {
			continue
		}
		if card := personCard(person, name, contact); card != nil {
			people = append(people, card)
		}
	}
	if len(people) > 0 {
		pipe.Deliver(object{"events": []object{}, "rooms": object{}, "people": people, "aliases": b.newAliases(), "me": b.me()})
	}
	b.deliver(nil, rooms)
}

// personCard is one entry of the address book. A number is shown only when WhatsApp gave one,
// never a hidden id. saved is whether the person is in your phone's contacts.
func personCard(person types.JID, name string, contact types.ContactInfo) object {
	if person.IsBot() || person.Server == types.GroupServer || skipChat(person) {
		return nil
	}
	card := object{"id": roomID(person), "name": name, "saved": contact.FullName != "" || contact.FirstName != ""}
	if person.Server == types.DefaultUserServer {
		card["phone"] = "+" + person.User
	}
	return card
}

// deliver returns once still has saved the batch. If still cannot, the process
// ends before WhatsApp is told the messages arrived, and they come again.
func (b *bridge) deliver(batch []object, rooms object) {
	kept := batch[:0]
	for _, event := range batch {
		if event != nil {
			kept = append(kept, event)
		}
	}
	if len(kept) == 0 && len(rooms) == 0 {
		return
	}
	// A direct chat is named after the person, from the contact list.
	if rooms == nil {
		rooms = object{}
	}
	for _, event := range kept {
		room := event["room_id"].(string)
		chat, err := types.ParseJID(strings.TrimPrefix(room, "!wa/"))
		if err == nil && chat.Server != types.GroupServer && rooms[room] == nil {
			name := b.name(chat)
			if name == "" {
				name = botName(chat)
			}
			if name != "" {
				rooms[room] = name
			}
		}
	}
	pipe.Deliver(object{"events": kept, "rooms": rooms, "aliases": b.newAliases(), "me": b.me()})
}

// canonical drops the device part and prefers a phone number over a hidden id,
// so one person is one chat.
func (b *bridge) canonical(jid types.JID) types.JID {
	jid = jid.ToNonAD()
	if number := botNumber(jid); number != jid {
		b.learn(jid, number)
		return number
	}
	if jid.Server == types.HiddenUserServer {
		if phone, err := b.client.Store.LIDs.GetPNForLID(b.ctx, jid); err == nil && !phone.IsEmpty() {
			b.learn(jid, phone.ToNonAD())
			return phone.ToNonAD()
		}
	}
	return jid
}

func (b *bridge) name(jid types.JID) string {
	contact, err := b.client.Store.Contacts.GetContact(b.ctx, jid)
	if err != nil {
		return ""
	}
	for _, name := range []string{contact.FullName, contact.BusinessName, contact.PushName} {
		if name != "" {
			return name
		}
	}
	return ""
}
