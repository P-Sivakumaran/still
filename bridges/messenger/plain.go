package main

import (
	"context"
	"encoding/base64"
	"fmt"
	"slices"
	"strconv"
	"strings"
	"time"

	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/socket"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/whatsmeow"
	"still/meta"
	"still/pipe"
)

const (
	// How many chats get history while linking, and at most after a connection.
	firstChats = 20
	mostChats  = 60
	// The most pages read to fill one gap.
	mostPages = 10
	// A pause between history requests, so they do not come in a burst.
	pause = time.Second
	// How long to wait for a page of history.
	patience = time.Minute
)

// syncing is what the worker knows about the current connection.
type syncing struct {
	// first is true until the history of a new link is in.
	first, loaded bool
	// live chats have no gap, so a new message follows the last one still has.
	live  map[int64]bool
	gaps  map[int64]*gap
	asked int
	// described is when still last asked Facebook what an unknown chat is.
	described map[int64]time.Time
}

// gap is missing history: everything after since, and before oldest.
type gap struct {
	since, newest, oldest int64
	pages                 int
	asked                 time.Time
	// from is the id of the oldest message.
	from string
}

func (s *syncing) restart() {
	s.live, s.gaps, s.asked = map[int64]bool{}, map[int64]*gap{}, 0
}

func roomID(room int64) string { return "!fb/" + strconv.FormatInt(room, 10) }

func userID(id int64) string { return "@fb/" + strconv.FormatInt(id, 10) }

// plainID is Facebook's own id for a message, which is unique across chats.
func plainID(message string) string { return "$fb/m/" + message }

// file is how to open an attachment: a link, or a path and key for an encrypted one.
type file struct {
	url   string
	kind  whatsmeow.MediaType
	media []byte
}

// part is one thing a message shows. Messenger can send several photos in one.
type part struct {
	content object
	sticker bool
	file    file
	// preview makes a small picture. It may download something.
	preview func(context.Context) []byte
}

func text(body string) object { return object{"msgtype": "m.text", "body": body} }

func notice(body string) []part {
	return []part{{content: object{"msgtype": "m.notice", "body": body}}}
}

func media(msgtype, name string, f file) part {
	return part{content: object{"msgtype": msgtype, "body": name, "filename": name, "info": object{}}, file: f}
}

func viewOnce(video bool) []part {
	once := media("m.image", "view once, open it on your phone", file{})
	if video {
		once.content["msgtype"] = "m.video"
	}
	once.content["com.beeper.view_limited"] = object{"type": "once"}
	return []part{once}
}

// header is what every message has.
type header struct {
	id, reply                   string
	room, sender, sent, expires int64
}

// message returns the Matrix-shaped events still's parser already reads. Links
// and keys stay in the bridge's own file.
func (b *bridge) message(ctx context.Context, h header, parts []part) ([]object, error) {
	name, err := b.saved.name(ctx, h.sender)
	if err != nil {
		return nil, err
	}
	if h.sender == b.own() {
		name = "me"
	}
	var events []object
	for n, part := range parts {
		id := h.id
		if n > 0 {
			id += "+" + strconv.Itoa(n)
		}
		fresh, err := b.saved.note(ctx, id, h.id, h.room, h.sender, h.expires, part.file)
		if err != nil {
			return nil, err
		}
		// A message still already has keeps the preview it came with.
		if part.preview != nil && fresh {
			if small := part.preview(ctx); small != nil {
				part.content["still.thumbnail"] = base64.StdEncoding.EncodeToString(small)
			}
		}
		if h.reply != "" && n == 0 {
			part.content["m.relates_to"] = object{"m.in_reply_to": object{"event_id": h.reply}}
		}
		event := object{
			"event_id": id, "room_id": roomID(h.room), "sender": userID(h.sender), "still.name": name,
			"origin_server_ts": h.sent, "type": "m.room.message", "content": part.content,
		}
		if part.sticker {
			event["type"] = "m.sticker"
		}
		if h.expires > 0 {
			part.content["com.beeper.disappearing_timer"] = object{"type": "after_send"}
			event["still.expires_ts"] = h.expires
		}
		events = append(events, event)
	}
	return events, nil
}

// reaction: one per person per message, so a new one replaces the old one, and an empty one removes it.
func (b *bridge) reaction(ctx context.Context, room int64, target string, sender, when int64, emoji string) (object, error) {
	name, err := b.saved.name(ctx, sender)
	if sender == b.own() {
		name = "me"
	}
	return object{
		"event_id": fmt.Sprintf("%s/reaction/%d", target, sender), "room_id": roomID(room), "sender": userID(sender), "still.name": name,
		"origin_server_ts": when, "type": "m.reaction",
		"content": object{"m.relates_to": object{"rel_type": "m.annotation", "event_id": target, "key": emoji}},
	}, err
}

func edit(room int64, target string, sender, when, version int64, body string) object {
	return object{
		"event_id": fmt.Sprintf("%s/edit/%d", target, version), "room_id": roomID(room), "sender": userID(sender),
		"origin_server_ts": when, "type": "m.room.message",
		"content": object{
			"msgtype": "m.text", "body": "edit", "m.new_content": text(body),
			"m.relates_to": object{"rel_type": "m.replace", "event_id": target},
		},
	}
}

// deletion removes a message and its other photos. Whoever calls it has checked who asked.
func deletion(room int64, target string, sender int64) object {
	return object{
		"event_id": target + "/deleted", "room_id": roomID(room), "sender": userID(sender),
		"type": "m.room.redaction", "redacts": target, "still.admin": true, "still.parts": true,
	}
}

func (b *bridge) deliver(events []object, rooms, moved object) {
	if len(events)+len(rooms)+len(moved) == 0 {
		return
	}
	if events == nil {
		events = []object{}
	}
	pipe.Deliver(object{"events": events, "rooms": rooms, "moved": moved, "me": userID(b.own())})
}

// conversation leaves out communities, channels, and folders.
func conversation(kind table.ThreadType) bool {
	switch kind {
	case table.ONE_TO_ONE, table.GROUP_THREAD, table.ROOM, table.MARKETPLACE, table.ENCRYPTED_OVER_WA_ONE_TO_ONE, table.ENCRYPTED_OVER_WA_GROUP, table.AI_BOT:
		return true
	}
	return false
}

// table saves one update from Facebook. It ends the bridge if it cannot, so the update comes again.
func (b *bridge) table(client *messagix.Client, t *table.LSTable) {
	asks, err := b.update(b.ctx, t)
	if err != nil {
		fail(errFile)
	}
	b.letThrough()
	for _, key := range asks {
		b.ask(client, key)
	}
	b.settle()
}

// update returns the chats whose history should be asked for.
func (b *bridge) update(ctx context.Context, t *table.LSTable) ([]int64, error) {
	rooms, moved := object{}, object{}
	name := func(id int64, name string) error {
		if id == 0 || name == "" {
			return nil
		}
		// A direct chat has the id of the person.
		rooms[roomID(id)] = name
		return b.saved.setName(ctx, id, name)
	}
	for _, c := range t.LSDeleteThenInsertContact {
		if err := name(c.Id, c.Name); err != nil {
			return nil, err
		}
	}
	for _, c := range t.LSVerifyContactRowExists {
		if err := name(c.ContactId, c.Name); err != nil {
			return nil, err
		}
	}

	move := func(key, room int64) error {
		if key == 0 || room == 0 || key == room {
			return nil
		}
		// Said every time, because still may have missed it before.
		moved[roomID(key)] = roomID(room)
		return b.saved.move(ctx, key, room)
	}
	for _, m := range t.LSVerifyHybridThreadExists {
		if err := move(m.ThreadKey, m.ThreadJID); err != nil {
			return nil, err
		}
	}
	for _, m := range t.LSUpdateThreadAuthorityAndMappingWithOTIDFromJID {
		if err := move(m.ThreadKey, m.ThreadJID); err != nil {
			return nil, err
		}
	}
	for _, m := range t.LSCreateOpenToE2EEThreadLink {
		if err := move(m.OpenThreadID, m.ArmadilloThreadID); err != nil {
			return nil, err
		}
	}

	// newest is the last thing that happened in each chat this update mentions.
	newest := map[int64]int64{}
	// direct are the chats with one person, by thread and room, for the address book.
	var direct [][2]int64
	thread := func(key int64, kind table.ThreadType, folder, title string, activity int64) error {
		if !conversation(kind) {
			return nil
		}
		room, err := b.saved.roomOf(ctx, key)
		if err != nil {
			return err
		}
		newest[key] = max(newest[key], activity)
		if kind.IsOneToOne() && kind != table.AI_BOT {
			direct = append(direct, [2]int64{key, room})
		}
		if title == "" && !kind.IsOneToOne() {
			title = b.members(ctx, t, key)
		}
		if title != "" {
			rooms[roomID(room)] = title
		}
		request := folder == "pending" || folder == "spam" || folder == "other"
		if folder == "" {
			// This update does not say, so what still knew stays true.
			old, err := b.saved.chat(ctx, key)
			if err != nil {
				return err
			}
			request = old != nil && old.request
		}
		return b.saved.setChat(ctx, chat{key: key, room: room, kind: kind, request: request})
	}
	for _, r := range t.LSVerifyThreadExists {
		if err := thread(r.ThreadKey, r.ThreadType, r.FolderName, "", 0); err != nil {
			return nil, err
		}
	}
	for _, r := range t.LSUpdateOrInsertThread {
		if err := thread(r.ThreadKey, r.ThreadType, r.FolderName, r.ThreadName, r.LastActivityTimestampMs); err != nil {
			return nil, err
		}
	}
	for _, r := range t.LSDeleteThenInsertThread {
		if err := thread(r.ThreadKey, r.ThreadType, r.FolderName, r.ThreadName, r.LastActivityTimestampMs); err != nil {
			return nil, err
		}
	}
	for _, r := range t.LSMoveThreadToE2EECutoverFolder {
		if c, err := b.saved.chat(ctx, r.ThreadKey); err != nil {
			return nil, err
		} else if c != nil && c.kind == table.ONE_TO_ONE {
			c.kind = table.ENCRYPTED_OVER_WA_ONE_TO_ONE
			if err = b.saved.setChat(ctx, *c); err != nil {
				return nil, err
			}
		}
	}
	for _, r := range t.LSSyncUpdateThreadName {
		room, err := b.saved.roomOf(ctx, r.ThreadKey)
		if err != nil {
			return nil, err
		}
		if r.ThreadName != "" {
			rooms[roomID(room)] = r.ThreadName
		}
	}

	ranges, messages := t.WrapMessages()
	for _, r := range ranges {
		messages = append(messages, r.Messages...)
	}
	slices.SortStableFunc(messages, func(a, b *table.WrappedMessage) int { return int(a.TimestampMs - b.TimestampMs) })
	oldest := map[int64]*table.WrappedMessage{}
	var events []object
	for _, m := range messages {
		c, err := b.saved.chat(ctx, m.ThreadKey)
		if err != nil {
			return nil, err
		}
		// Nothing is lost here: the chat's history is read once it is known and accepted.
		if c == nil || c.request {
			continue
		}
		newest[c.key] = max(newest[c.key], m.TimestampMs)
		if oldest[c.key] == nil {
			oldest[c.key] = m
		}
		more, err := b.plainMessage(ctx, c.room, m)
		if err != nil {
			return nil, err
		}
		events = append(events, more...)
	}
	changes, gone, err := b.changes(ctx, t)
	if err != nil {
		return nil, err
	}
	b.deliver(append(events, changes...), rooms, moved)
	if people := b.directPeople(ctx, direct, rooms); len(people) > 0 {
		pipe.Deliver(object{"events": []object{}, "people": people})
	}
	if err = b.receipts(ctx, t); err != nil {
		return nil, err
	}
	// After still has the deletes, so one that is interrupted comes again.
	for _, base := range gone {
		if err = b.saved.forget(ctx, base); err != nil {
			return nil, err
		}
	}

	var asks []int64
	for key, last := range newest {
		ask, err := b.follow(ctx, key, last, oldest[key], ranges[key])
		if err != nil {
			return nil, err
		}
		if ask {
			asks = append(asks, key)
		}
	}
	slices.SortFunc(asks, func(a, b int64) int { return int(newest[b] - newest[a]) })
	return asks, nil
}

// receipts are how far other people got in each chat. Facebook gives a time, not messages.
func (b *bridge) receipts(ctx context.Context, t *table.LSTable) error {
	hear := func(key, person, upto, at int64, seen bool) error {
		if upto == 0 || person == 0 || person == b.own() {
			return nil
		}
		c, err := b.saved.chat(ctx, key)
		if err != nil || c == nil || c.request {
			return err
		}
		pipe.Hear(pipe.Receipt{Room: roomID(c.room), Person: userID(person), Seen: seen, At: at, Upto: upto, Direct: c.kind.IsOneToOne()})
		return nil
	}
	for _, p := range t.LSAddParticipantIdToGroupThread {
		if err := hear(p.ThreadKey, p.ContactId, p.DeliveredWatermarkTimestampMs, 0, false); err != nil {
			return err
		}
		if err := hear(p.ThreadKey, p.ContactId, p.ReadWatermarkTimestampMs, p.ReadActionTimestampMs, true); err != nil {
			return err
		}
	}
	for _, r := range t.LSUpdateDeliveryReceipt {
		if err := hear(r.ThreadKey, r.ContactId, r.DeliveredWatermarkTimestampMs, 0, false); err != nil {
			return err
		}
	}
	for _, r := range t.LSUpdateReadReceipt {
		if err := hear(r.ThreadKey, r.ContactId, r.ReadWatermarkTimestampMs, r.ReadActionTimestampMs, true); err != nil {
			return err
		}
	}
	return nil
}

// follow keeps track of what is missing in one chat. seen moves only when
// nothing is. It returns whether to ask for older messages.
func (b *bridge) follow(ctx context.Context, key, last int64, first *table.WrappedMessage, page *table.UpsertMessages) (bool, error) {
	c, err := b.saved.chat(ctx, key)
	// Encrypted messages come over the other connection, which keeps its own place.
	if err != nil || c == nil || c.request || c.kind.IsWhatsApp() || last == 0 {
		return false, err
	}
	s := &b.sync
	if s.live[key] || last <= c.seen {
		s.live[key] = true
		return false, b.saved.advance(ctx, key, last)
	}
	g := s.gaps[key]
	if g == nil {
		g = &gap{since: c.seen}
		s.gaps[key] = g
	}
	g.newest = max(g.newest, last)
	var back int64
	var from string
	more := true
	if first != nil {
		back, from = first.TimestampMs, first.MessageId
	}
	if page != nil && page.Range != nil {
		back, from, more = page.Range.MinTimestampMs, page.Range.MinMessageId, page.Range.HasMoreBefore
	}
	if back == 0 && g.oldest == 0 {
		// Something happened, but no message came with it, as when a request is accepted.
		back = last + 1
	}
	if back == 0 || (g.oldest != 0 && back >= g.oldest) {
		// Nothing older came. overdue gives up if nothing does.
		return false, nil
	}
	g.oldest, g.from = back, from
	enough := mostPages
	if g.since == 0 {
		enough = 1
	}
	most := mostChats
	if s.first {
		most = firstChats
	}
	if back <= g.since || !more || g.pages >= enough || (g.pages == 0 && s.asked >= most) {
		delete(s.gaps, key)
		s.live[key] = true
		return false, b.saved.advance(ctx, key, g.newest)
	}
	if g.pages == 0 {
		s.asked++
	}
	g.pages++
	g.asked = time.Now()
	return true, nil
}

// noteUnknown asks Facebook what a chat is. The answer is a thread row, which
// decides whether the held messages can be shown. A request stays held.
func (b *bridge) noteUnknown(room int64) {
	b.later(func() { b.describe(room) })
}

func (b *bridge) describe(room int64) {
	client, _ := b.clients()
	if client == nil || room == 0 {
		return
	}
	if b.sync.described == nil {
		b.sync.described = map[int64]time.Time{}
	}
	if asked := b.sync.described[room]; !asked.IsZero() && time.Since(asked) < patience {
		return
	}
	b.sync.described[room] = time.Now()
	ctx, cancel := context.WithTimeout(b.ctx, 30*time.Second)
	defer cancel()
	// The same load the website uses for a chat it has no messages of. It does not accept the chat.
	answer, err := client.ExecuteTasks(ctx, &socket.CreateThreadTask{ThreadFBID: room, SyncGroup: 1})
	if err == nil && answer != nil {
		b.later(func() { b.table(client, answer) })
	}
}

// ask requests the page before the oldest message of a gap. The page comes as an update.
func (b *bridge) ask(client *messagix.Client, key int64) {
	g := b.sync.gaps[key]
	if g == nil {
		return
	}
	ctx, cancel := context.WithTimeout(b.ctx, 30*time.Second)
	defer cancel()
	var task socket.Task = &socket.FetchMessagesTask{
		ThreadKey: key, ReferenceTimestampMs: g.oldest, ReferenceMessageId: g.from, SyncGroup: 1, Cursor: client.GetCursor(1),
	}
	if g.from == "" {
		// Despite its name, this is how the website loads a chat it has no messages of.
		task = &socket.CreateThreadTask{ThreadFBID: key, SyncGroup: 1}
	}
	answer, err := client.ExecuteTasks(ctx, task)
	if err == nil && answer != nil {
		b.later(func() { b.table(client, answer) })
	}
	time.Sleep(pause)
}

// overdue stops waiting for history that did not come. seen stays, so the next connection tries again.
func (b *bridge) overdue() {
	for key, g := range b.sync.gaps {
		if time.Since(g.asked) > patience {
			delete(b.sync.gaps, key)
		}
	}
	b.settle()
}

// settle says when the history of a new link is in.
func (b *bridge) settle() {
	if b.sync.first && b.sync.loaded && len(b.sync.gaps) == 0 {
		b.sync.first = false
		emit(object{"type": "history", "progress": 100, "done": true})
	}
}

func (b *bridge) members(ctx context.Context, t *table.LSTable, key int64) string {
	var names []string
	for _, p := range t.LSAddParticipantIdToGroupThread {
		if p.ThreadKey != key || p.ContactId == b.own() || len(names) == 5 {
			continue
		}
		if name, err := b.saved.name(ctx, p.ContactId); err == nil {
			names = append(names, name)
		}
	}
	return strings.Join(names, ", ")
}

// changes are edits, reactions, and deletes. Facebook has already checked who
// may make them. It also returns the deleted messages.
func (b *bridge) changes(ctx context.Context, t *table.LSTable) (events []object, gone []string, err error) {
	now := time.Now().UnixMilli()
	add := func(id string, make func(m *message) (object, error)) {
		if err != nil {
			return
		}
		var m *message
		if m, err = b.saved.message(ctx, plainID(id)); err != nil || m == nil {
			return
		}
		var event object
		if event, err = make(m); err == nil {
			events = append(events, event)
		}
	}
	for _, e := range t.LSEditMessage {
		add(e.MessageID, func(m *message) (object, error) {
			return edit(m.room, m.base, m.sender, now, e.EditCount, e.Text), nil
		})
	}
	for _, r := range t.LSUpsertReaction {
		add(r.MessageId, func(m *message) (object, error) {
			return b.reaction(ctx, m.room, m.base, r.ActorId, r.TimestampMs, r.Reaction)
		})
	}
	for _, r := range t.LSDeleteReaction {
		add(r.MessageId, func(m *message) (object, error) { return b.reaction(ctx, m.room, m.base, r.ActorId, now, "") })
	}
	remove := func(id string) {
		add(id, func(m *message) (object, error) {
			gone = append(gone, m.base)
			return deletion(m.room, m.base, m.sender), nil
		})
	}
	for _, d := range t.LSDeleteMessage {
		remove(d.MessageId)
	}
	for _, d := range t.LSDeleteThenInsertMessage {
		if d.IsUnsent {
			remove(d.MessageId)
		}
	}
	return
}

func (b *bridge) plainMessage(ctx context.Context, room int64, m *table.WrappedMessage) ([]object, error) {
	if m.MessageId == "" || m.IsUnsent {
		return nil, nil
	}
	h := header{id: plainID(m.MessageId), room: room, sender: m.SenderId, sent: m.TimestampMs}
	if m.ReplySourceId != "" {
		h.reply = plainID(m.ReplySourceId)
	}
	if m.EphemeralDurationInSec > 0 {
		h.expires = m.TimestampMs + m.EphemeralDurationInSec*1000
	}
	return b.message(ctx, h, plainParts(m))
}

func plainParts(m *table.WrappedMessage) []part {
	if m.IsAdminMessage {
		if m.Text == "" {
			return nil
		}
		return notice(m.Text)
	}
	var parts []part
	attach := func(kind table.AttachmentType, name, mime, url, preview string, ms int64) {
		if url == "" {
			url = preview
		}
		msgtype, label := "m.file", name
		switch {
		case kind == table.AttachmentTypeImage || kind == table.AttachmentTypeEphemeralImage:
			msgtype, label = "m.image", "photo"
		case kind == table.AttachmentTypeVideo || kind == table.AttachmentTypeEphemeralVideo:
			msgtype, label = "m.video", "video"
		case kind == table.AttachmentTypeAnimatedImage:
			msgtype, label = "m.video", "gif"
		case kind == table.AttachmentTypeAudio || kind == table.AttachmentTypeSoundBite:
			msgtype, label = "m.audio", "audio"
		default:
			msgtype = pipe.FileKind(mime)
			if label == "" {
				label = "document"
			}
		}
		p := media(msgtype, label, file{url: url})
		info := object{}
		if mime != "" {
			info["mimetype"] = mime
		}
		if ms > 0 {
			info["duration"] = ms
		}
		p.content["info"] = info
		switch label {
		case "gif":
			p.content["fi.mau.gif"] = true
		case "audio":
			p.content["org.matrix.msc3245.voice"] = object{}
			delete(p.content, "filename")
		}
		if preview != "" && msgtype != "m.audio" && msgtype != "m.file" {
			p.preview = func(ctx context.Context) []byte { return meta.Thumbnail(ctx, preview) }
		}
		parts = append(parts, p)
	}
	twice := map[string]bool{}
	for _, a := range m.BlobAttachments {
		// Facebook sometimes lists the same attachment twice.
		if a.AttachmentFbid != "" && twice[a.AttachmentFbid] {
			continue
		}
		twice[a.AttachmentFbid] = true
		attach(a.AttachmentType, a.Filename, a.AttachmentMimeType, a.PlayableUrl, a.PreviewUrl, a.PlayableDurationMs)
	}
	for _, a := range m.Attachments {
		ephemeral := a.AttachmentType == table.AttachmentTypeEphemeralImage || a.AttachmentType == table.AttachmentTypeEphemeralVideo
		if ephemeral && a.EphemeralMediaViewMode != table.EphemeralMediaPermanent {
			parts = append(parts, viewOnce(a.AttachmentType == table.AttachmentTypeEphemeralVideo)...)
			continue
		}
		attach(a.AttachmentType, a.Filename, a.AttachmentMimeType, a.PlayableUrl, a.PreviewUrl, a.PlayableDurationMs)
	}
	for _, s := range m.Stickers {
		link := s.ImageUrl
		// The moving version, when it is a format still reads.
		if s.PlayableUrl != "" && (link == "" || s.PlayableUrlMimeType == "image/webp" || s.PlayableUrlMimeType == "image/gif") {
			link = s.PlayableUrl
		}
		if link == "" {
			link = s.PreviewUrl
		}
		parts = append(parts, part{content: object{"body": "sticker", "info": object{}}, file: file{url: link}, sticker: true})
	}
	lines := []string{m.Text}
	for _, x := range m.XMAAttachments {
		p, words := shared(x)
		if p == nil {
			lines = append(lines, words)
			continue
		}
		p.content["body"] = words
		parts = append(parts, *p)
		if len(m.XMAAttachments) == 1 && len(parts) == 1 {
			lines = append(lines, words)
		}
	}
	if m.PollQuestion != "" {
		lines = append(lines, "poll: "+m.PollQuestion)
		if m.PollEventType == table.PollEventCreate {
			for _, option := range m.PollOptions {
				lines = append(lines, "- "+option.Text)
			}
			lines = append(lines, "vote on your phone")
		}
	}
	if words := join(lines); words != "" {
		if len(parts) == 1 && !parts[0].sticker {
			parts[0].content["body"] = words
		} else {
			parts = append(parts, part{content: text(words)})
		}
	}
	if len(parts) == 0 {
		return notice("something still cannot show, open it on your phone")
	}
	return parts
}

// shared is a post, video, or place someone shared, and its words. A link to a
// website stays words, and so does a story, because stories go away.
func shared(x *table.WrappedXMA) (*part, string) {
	cta := x.CTA
	if cta == nil {
		cta = &table.LSInsertAttachmentCta{}
	}
	words := join([]string{x.TitleText, x.SubtitleText, meta.Link(x.ActionUrl), meta.Link(cta.ActionUrl)})
	for _, link := range []string{cta.NativeUrl, cta.ActionUrl, x.ActionUrl} {
		if at := meta.Spot(link); at != "" {
			return &part{content: object{"msgtype": "m.location", "geo_uri": at}}, words
		}
	}
	website := cta.Type_ == "xma_web_url" && cta.TargetId == 0 && cta.NativeUrl == ""
	story := meta.Story(meta.Link(x.ActionUrl)) || meta.Story(meta.Link(cta.ActionUrl)) || meta.Story(cta.NativeUrl) || strings.Contains(cta.Type_, "story")
	if website || story {
		return nil, words
	}
	var p part
	switch {
	case meta.Held(x.PlayableUrl) && (strings.HasPrefix(x.PlayableUrlMimeType, "video/") || x.ShouldAutoplayVideo):
		p = media("m.video", "video", file{url: x.PlayableUrl})
		if x.ShouldAutoplayVideo {
			p.content["fi.mau.gif"] = true
		}
	case meta.Held(x.PreviewUrl):
		p = media("m.image", "post", file{url: x.PreviewUrl})
	default:
		return nil, words
	}
	if words == "" {
		words = p.content["filename"].(string)
	}
	if preview := x.PreviewUrl; preview != "" {
		p.preview = func(ctx context.Context) []byte { return meta.Thumbnail(ctx, preview) }
	}
	return &p, words
}

// join puts lines together, without empty ones or repeats.
func join(lines []string) string {
	var all string
	for _, line := range lines {
		if line = strings.TrimSpace(line); line != "" && !strings.Contains(all, line) {
			all = strings.TrimPrefix(all+"\n"+line, "\n")
		}
	}
	return all
}

// directPeople is an address book entry for each direct chat whose person has a name.
// A direct chat has the id of the person, so their contact name is under the thread.
func (b *bridge) directPeople(ctx context.Context, direct [][2]int64, rooms object) []object {
	var people []object
	seen := map[int64]bool{}
	for _, pair := range direct {
		key, room := pair[0], pair[1]
		if seen[room] {
			continue
		}
		seen[room] = true
		name, _ := rooms[roomID(room)].(string)
		if name == "" {
			if saved, err := b.saved.name(ctx, key); err == nil && !strings.HasPrefix(saved, "facebook ") {
				name = saved
			}
		}
		if name != "" {
			people = append(people, object{"id": roomID(room), "name": name, "saved": false})
		}
	}
	return people
}
