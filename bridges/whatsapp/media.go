package main

import (
	"context"
	"database/sql"
	"encoding/base64"
	"errors"
	"strings"
	"time"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waE2E"
	"go.mau.fi/whatsmeow/proto/waMmsRetry"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"
	"still/pipe"
)

const maxMedia = pipe.MaxMedia

var errNoKey = errors.New("still has no key for this one. Open it on your phone")

// keyring remembers how to fetch each photo, video, voice note, and file. The keys stay in the encrypted
// session file and never go to still. A deleted or expired message loses its key.
type keyring struct{ db *sql.DB }

func openKeyring(ctx context.Context, db *sql.DB) (keyring, error) {
	_, err := db.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS still_media (
		event_id TEXT PRIMARY KEY, sender TEXT NOT NULL, expires INTEGER NOT NULL, media BLOB NOT NULL,
		newness INTEGER NOT NULL DEFAULT 0)`)
	if err != nil {
		return keyring{}, err
	}
	// A table from before bots has no newness.
	var has int
	err = db.QueryRowContext(ctx, "SELECT COUNT(*) FROM pragma_table_info('still_media') WHERE name = 'newness'").Scan(&has)
	if err == nil && has == 0 {
		_, err = db.ExecContext(ctx, "ALTER TABLE still_media ADD COLUMN newness INTEGER NOT NULL DEFAULT 0")
	}
	if err != nil {
		return keyring{}, err
	}
	k := keyring{db}
	if err = k.adoptPhotos(ctx); err != nil {
		return k, err
	}
	return k, k.renameBots(ctx)
}

// renameBots files keys saved under a bot's newer id under its number, so a
// deleted message finds its key.
func (k keyring) renameBots(ctx context.Context) error {
	var old bool
	err := k.db.QueryRowContext(ctx, "SELECT EXISTS (SELECT 1 FROM still_media WHERE instr(event_id, '@bot') OR instr(sender, '@bot'))").Scan(&old)
	if err != nil || !old {
		return err
	}
	for bot, number := range types.BotJIDMap {
		_, err := k.db.ExecContext(ctx, `UPDATE OR REPLACE still_media SET event_id = replace(event_id, ?1, ?2), sender = replace(sender, ?1, ?2)
			WHERE instr(event_id, ?1) OR instr(sender, ?1)`, "wa/"+bot.String(), "wa/"+number.String())
		if err != nil {
			return err
		}
	}
	return nil
}

// adoptPhotos moves keys from the first version's table, which held only photos.
func (k keyring) adoptPhotos(ctx context.Context) error {
	var old int
	err := k.db.QueryRowContext(ctx, "SELECT COUNT(*) FROM sqlite_master WHERE name = 'still_photos'").Scan(&old)
	if err != nil || old == 0 {
		return err
	}
	tx, err := k.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	rows, err := tx.QueryContext(ctx, "SELECT event_id, sender, expires, media FROM still_photos")
	if err != nil {
		return err
	}
	type row struct {
		id, sender string
		expires    int64
		media      []byte
	}
	var all []row
	for rows.Next() {
		var r row
		if err = rows.Scan(&r.id, &r.sender, &r.expires, &r.media); err != nil {
			rows.Close()
			return err
		}
		all = append(all, r)
	}
	if err = rows.Close(); err != nil {
		return err
	}
	for _, r := range all {
		image := &waE2E.ImageMessage{}
		if proto.Unmarshal(r.media, image) != nil {
			continue
		}
		media, err := proto.Marshal(&waE2E.Message{ImageMessage: image})
		if err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "INSERT OR IGNORE INTO still_media (event_id, sender, expires, media) VALUES (?, ?, ?, ?)", r.id, r.sender, r.expires, media); err != nil {
			return err
		}
	}
	if _, err = tx.ExecContext(ctx, "DROP TABLE still_photos"); err != nil {
		return err
	}
	return tx.Commit()
}

type downloadable interface {
	whatsmeow.DownloadableMessage
	GetFileLength() uint64
}

// attachment is the part of a message that can be downloaded, without its
// captions and thumbnails, or nil. A view-once message has none.
func attachment(evt *events.Message) *waE2E.Message {
	msg := evt.Message
	if evt.IsViewOnce {
		return nil
	}
	switch {
	case msg.GetImageMessage() != nil && !msg.GetImageMessage().GetViewOnce():
		m := msg.GetImageMessage()
		return &waE2E.Message{ImageMessage: &waE2E.ImageMessage{DirectPath: m.DirectPath, MediaKey: m.MediaKey, FileSHA256: m.FileSHA256, FileEncSHA256: m.FileEncSHA256, FileLength: m.FileLength}}
	case msg.GetVideoMessage() != nil && !msg.GetVideoMessage().GetViewOnce():
		m := msg.GetVideoMessage()
		return &waE2E.Message{VideoMessage: &waE2E.VideoMessage{DirectPath: m.DirectPath, MediaKey: m.MediaKey, FileSHA256: m.FileSHA256, FileEncSHA256: m.FileEncSHA256, FileLength: m.FileLength}}
	case msg.GetPtvMessage() != nil && !msg.GetPtvMessage().GetViewOnce():
		m := msg.GetPtvMessage()
		return &waE2E.Message{VideoMessage: &waE2E.VideoMessage{DirectPath: m.DirectPath, MediaKey: m.MediaKey, FileSHA256: m.FileSHA256, FileEncSHA256: m.FileEncSHA256, FileLength: m.FileLength}}
	case msg.GetAudioMessage() != nil && !msg.GetAudioMessage().GetViewOnce():
		m := msg.GetAudioMessage()
		return &waE2E.Message{AudioMessage: &waE2E.AudioMessage{DirectPath: m.DirectPath, MediaKey: m.MediaKey, FileSHA256: m.FileSHA256, FileEncSHA256: m.FileEncSHA256, FileLength: m.FileLength}}
	case msg.GetDocumentMessage() != nil:
		m := msg.GetDocumentMessage()
		return &waE2E.Message{DocumentMessage: &waE2E.DocumentMessage{DirectPath: m.DirectPath, MediaKey: m.MediaKey, FileSHA256: m.FileSHA256, FileEncSHA256: m.FileEncSHA256, FileLength: m.FileLength}}
	case msg.GetStickerMessage() != nil && !moving(msg.GetStickerMessage()):
		m := msg.GetStickerMessage()
		return &waE2E.Message{StickerMessage: &waE2E.StickerMessage{DirectPath: m.DirectPath, MediaKey: m.MediaKey, FileSHA256: m.FileSHA256, FileEncSHA256: m.FileEncSHA256, FileLength: m.FileLength}}
	}
	return nil
}

func inside(msg *waE2E.Message) downloadable {
	switch {
	case msg.GetImageMessage() != nil:
		return msg.GetImageMessage()
	case msg.GetVideoMessage() != nil:
		return msg.GetVideoMessage()
	case msg.GetAudioMessage() != nil:
		return msg.GetAudioMessage()
	case msg.GetDocumentMessage() != nil:
		return msg.GetDocumentMessage()
	case msg.GetStickerMessage() != nil:
		return msg.GetStickerMessage()
	}
	return nil
}

// note reads the event that convert made from evt, so both agree on ids and expiry.
func (k keyring) note(ctx context.Context, evt *events.Message, event object) error {
	if event == nil {
		return nil
	}
	if target, ok := event["redacts"].(string); ok {
		_, err := k.db.ExecContext(ctx, "DELETE FROM still_media WHERE event_id = ? AND (sender = ? OR ?)",
			target, event["sender"], event["still.admin"] == true)
		return err
	}
	keep := attachment(evt)
	if keep == nil || len(inside(keep).GetMediaKey()) == 0 || len(inside(keep).GetFileEncSHA256()) == 0 {
		return nil
	}
	media, err := proto.Marshal(keep)
	if err != nil {
		return err
	}
	expires, _ := event["still.expires_ts"].(int64)
	// The first message with an id wins, as it does in still's own store. A
	// newer piece of a bot's answer is the exception.
	newness, _ := event["still.newness"].(int64)
	_, err = k.db.ExecContext(ctx, `INSERT INTO still_media (event_id, sender, expires, media, newness) VALUES (?, ?, ?, ?, ?)
		ON CONFLICT (event_id) DO UPDATE SET media = excluded.media, newness = excluded.newness
		WHERE excluded.newness > 0 AND excluded.newness >= newness AND sender = excluded.sender`,
		event["event_id"], event["sender"], expires, media, newness)
	return err
}

func (k keyring) forgetExpired(ctx context.Context) error {
	_, err := k.db.ExecContext(ctx, "DELETE FROM still_media WHERE expires > 0 AND expires < ?", time.Now().UnixMilli())
	return err
}

func (k keyring) forgetAll(ctx context.Context) error {
	_, err := k.db.ExecContext(ctx, "DELETE FROM still_media")
	return err
}

func (k keyring) find(ctx context.Context, id string) (downloadable, error) {
	msg, _, err := k.message(ctx, id)
	if err != nil {
		return nil, err
	}
	return inside(msg), nil
}

// message is the saved attachment for an event, and who sent it.
func (k keyring) message(ctx context.Context, id string) (*waE2E.Message, string, error) {
	// still may not have renamed a bot's chat yet.
	chat, message, _ := strings.Cut(strings.TrimPrefix(id, "$wa/"), "/")
	if jid, err := types.ParseJID(chat); err == nil && jid.IsBot() {
		id = eventID(botNumber(jid), message)
	}
	var media []byte
	var sender string
	err := k.db.QueryRowContext(ctx, "SELECT media, sender FROM still_media WHERE event_id = ? AND (expires = 0 OR expires > ?)",
		id, time.Now().UnixMilli()).Scan(&media, &sender)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, "", errNoKey
	} else if err != nil {
		return nil, "", err
	}
	msg := &waE2E.Message{}
	if err = proto.Unmarshal(media, msg); err != nil || inside(msg) == nil {
		return nil, "", errNoKey
	}
	return msg, sender, nil
}

// moved saves where the phone put the media again.
func (k keyring) moved(ctx context.Context, id string, msg *waE2E.Message) error {
	media, err := proto.Marshal(msg)
	if err != nil {
		return err
	}
	_, err = k.db.ExecContext(ctx, "UPDATE still_media SET media = ? WHERE event_id = ?", media, id)
	return err
}

// fetch answers one request from still. kind is photo or file, and only labels the answer.
func (b *bridge) fetch(kind, id string) {
	ctx, cancel := context.WithTimeout(context.WithValue(b.ctx, pipe.Limited{}, true), time.Minute)
	defer cancel()
	data, err := b.download(ctx, id)
	if err != nil {
		text := "The download failed. Try again"
		switch {
		case errors.Is(err, errNoKey), errors.Is(err, errNotOnPhone), errors.Is(err, errPhoneQuiet):
			text = err.Error()
		case errors.Is(err, pipe.ErrTooBig):
			text = "Too big for still. Open it on your phone"
		case errors.Is(err, whatsmeow.ErrMediaDownloadFailedWith403), errors.Is(err, whatsmeow.ErrMediaDownloadFailedWith404),
			errors.Is(err, whatsmeow.ErrMediaDownloadFailedWith410):
			text = "WhatsApp no longer has this. Open it on your phone"
		}
		emit(object{"type": kind, "id": id, "error": text})
		return
	}
	emit(object{"type": kind, "id": id, "data": base64.StdEncoding.EncodeToString(data)})
}

func (b *bridge) download(ctx context.Context, id string) ([]byte, error) {
	msg, sender, err := b.keys.message(ctx, id)
	if errors.Is(err, errNoKey) {
		// Saved under the hidden id, before the phone number was known.
		chat, message, _ := strings.Cut(strings.TrimPrefix(id, "$wa/"), "/")
		if phone, bad := types.ParseJID(chat); bad == nil {
			if hidden, bad := b.client.Store.LIDs.GetLIDForPN(ctx, phone); bad == nil && !hidden.IsEmpty() {
				id = eventID(hidden.ToNonAD(), message)
				msg, sender, err = b.keys.message(ctx, id)
			}
		}
	}
	if err != nil {
		return nil, err
	}
	media := inside(msg)
	if media.GetFileLength() > maxMedia {
		return nil, pipe.ErrTooBig
	}
	data, err := b.client.Download(ctx, media)
	if !gone(err) {
		return data, err
	}
	// WhatsApp's server let it go. The phone may still have it and can upload it again.
	path, retryErr := b.uploadAgain(ctx, id, sender, media.GetMediaKey())
	if retryErr != nil {
		return nil, retryErr
	}
	setPath(msg, path)
	if err := b.keys.moved(ctx, id, msg); err != nil {
		return nil, err
	}
	return b.client.Download(ctx, inside(msg))
}

func gone(err error) bool {
	return errors.Is(err, whatsmeow.ErrMediaDownloadFailedWith404) || errors.Is(err, whatsmeow.ErrMediaDownloadFailedWith410)
}

var errNotOnPhone = errors.New("Your phone no longer has this either")

// uploadAgain asks the phone to upload the media again, and returns where it went.
func (b *bridge) uploadAgain(ctx context.Context, id, sender string, key []byte) (string, error) {
	b.mu.Lock()
	quiet := time.Now().Before(b.quietUntil)
	b.mu.Unlock()
	if quiet {
		return "", errPhoneQuiet
	}
	chatPart, messageID, _ := strings.Cut(strings.TrimPrefix(id, "$wa/"), "/")
	chat, err := types.ParseJID(chatPart)
	if err != nil || messageID == "" || len(key) == 0 {
		return "", errNoKey
	}
	from, _ := types.ParseJID(strings.TrimPrefix(sender, "@wa/"))
	info := &types.MessageInfo{
		MessageSource: types.MessageSource{Chat: chat, Sender: from, IsFromMe: sender == b.me(), IsGroup: chat.Server == types.GroupServer},
		ID:            types.MessageID(messageID),
	}
	answer := make(chan *events.MediaRetry, 1)
	b.mu.Lock()
	if b.retries == nil {
		b.retries = map[types.MessageID]chan *events.MediaRetry{}
	}
	b.retries[info.ID] = answer
	b.mu.Unlock()
	defer func() {
		b.mu.Lock()
		delete(b.retries, info.ID)
		b.mu.Unlock()
	}()
	if err := b.client.SendMediaRetryReceipt(ctx, info, key); err != nil {
		return "", err
	}
	wait, stop := context.WithTimeout(ctx, retryWait)
	defer stop()
	select {
	case evt := <-answer:
		notice, err := whatsmeow.DecryptMediaRetryNotification(evt, key)
		if errors.Is(err, whatsmeow.ErrMediaNotAvailableOnPhone) {
			return "", errNotOnPhone
		} else if err != nil {
			return "", err
		}
		if notice.GetResult() != waMmsRetry.MediaRetryNotification_SUCCESS || notice.GetDirectPath() == "" {
			return "", errNotOnPhone
		}
		return notice.GetDirectPath(), nil
	case <-wait.Done():
		b.mu.Lock()
		b.quietUntil = time.Now().Add(2 * time.Minute)
		b.mu.Unlock()
		return "", errPhoneQuiet
	}
}

// The phone answers in a few seconds when it is online.
const retryWait = 30 * time.Second

var errPhoneQuiet = errors.New("Your phone did not answer. Open WhatsApp on it and try again")

func (b *bridge) answerRetry(evt *events.MediaRetry) {
	b.mu.Lock()
	answer := b.retries[evt.MessageID]
	b.mu.Unlock()
	if answer != nil {
		select {
		case answer <- evt:
		default:
		}
	}
}

func setPath(msg *waE2E.Message, path string) {
	switch {
	case msg.GetImageMessage() != nil:
		msg.ImageMessage.DirectPath = &path
	case msg.GetVideoMessage() != nil:
		msg.VideoMessage.DirectPath = &path
	case msg.GetAudioMessage() != nil:
		msg.AudioMessage.DirectPath = &path
	case msg.GetDocumentMessage() != nil:
		msg.DocumentMessage.DirectPath = &path
	case msg.GetStickerMessage() != nil:
		msg.StickerMessage.DirectPath = &path
	}
}
