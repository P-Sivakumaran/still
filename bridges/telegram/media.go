package main

import (
	"bytes"
	"cmp"
	"context"
	"encoding/base64"
	"errors"
	"strconv"
	"strings"
	"time"

	"github.com/gotd/td/telegram/dcs"
	"github.com/gotd/td/telegram/downloader"
	"github.com/gotd/td/telegram/downloader/fileref"
	"github.com/gotd/td/tg"
	"github.com/gotd/td/tgerr"
	"github.com/gotd/td/transport"
	"still/pipe"
)

const viewOnce = "view once, open it on your phone"

// shape is how still shows a photo or document, and where to fetch it. kind is the event type.
// content is nil for media still names in brackets instead.
func shape(m *tg.Message) (kind string, content object, keep *file) {
	caption := func(content object, fallback string) object {
		content["body"] = fallback
		if strings.TrimSpace(m.Message) != "" {
			content["body"] = m.Message
		}
		return content
	}
	switch media := m.Media.(type) {
	case *tg.MessageMediaPhoto:
		photo, ok := media.Photo.(*tg.Photo)
		if !ok {
			return "", nil, nil
		}
		if media.TTLSeconds > 0 {
			return "m.room.message", object{"msgtype": "m.text", "body": viewOnce}, nil
		}
		size, w, h, bytes := biggest(photo.Sizes)
		if size == "" {
			return "", nil, nil
		}
		info := object{"mimetype": "image/jpeg", "w": w, "h": h, "size": bytes}
		return "m.room.message", caption(object{"msgtype": "m.image", "filename": "photo", "info": info}, "photo"),
			&file{kind: 'p', id: photo.ID, hash: photo.AccessHash, ref: photo.FileReference, size: size}
	case *tg.MessageMediaDocument:
		doc, ok := media.Document.(*tg.Document)
		if !ok {
			return "", nil, nil
		}
		if media.TTLSeconds > 0 {
			return "m.room.message", object{"msgtype": "m.text", "body": viewOnce}, nil
		}
		keep = &file{kind: 'd', id: doc.ID, hash: doc.AccessHash, ref: doc.FileReference}
		info := object{"mimetype": doc.MimeType, "size": doc.Size}
		name := ""
		var video *tg.DocumentAttributeVideo
		var audio *tg.DocumentAttributeAudio
		var sticker *tg.DocumentAttributeSticker
		gif := false
		for _, attribute := range doc.Attributes {
			switch a := attribute.(type) {
			case *tg.DocumentAttributeFilename:
				name = a.FileName
			case *tg.DocumentAttributeVideo:
				video = a
			case *tg.DocumentAttributeAudio:
				audio = a
			case *tg.DocumentAttributeSticker:
				sticker = a
			case *tg.DocumentAttributeAnimated:
				gif = true
			case *tg.DocumentAttributeImageSize:
				info["w"], info["h"] = a.W, a.H
			}
		}
		switch {
		case sticker != nil && doc.MimeType == "image/webp":
			return "m.sticker", object{"body": strings.TrimSpace("sticker " + sticker.Alt), "info": info}, keep
		case sticker != nil:
			// A drawing program or a video, not a picture.
			return "m.room.message", object{"msgtype": "m.text", "body": "[" + strings.TrimSpace("animated sticker "+sticker.Alt) + "]"}, nil
		case video != nil:
			info["w"], info["h"], info["duration"] = video.W, video.H, int64(video.Duration*1000)
			fallback := "video"
			if video.RoundMessage {
				fallback = "video note"
			}
			if gif {
				fallback = "gif"
			}
			// With no caption, the body is the file name, so still shows no made-up caption.
			name = cmp.Or(name, fallback)
			content = object{"msgtype": "m.video", "filename": name, "info": info}
			if gif {
				content["fi.mau.gif"] = true
			}
			return "m.room.message", caption(content, name), keep
		case audio != nil:
			info["duration"] = int64(audio.Duration) * 1000
			name = cmp.Or(name, "audio")
			content = object{"msgtype": "m.audio", "filename": name, "info": info}
			if audio.Voice {
				content["org.matrix.msc3245.voice"] = object{}
				delete(content, "filename")
				return "m.room.message", caption(content, "voice note"), keep
			}
			return "m.room.message", caption(content, name), keep
		}
		name = cmp.Or(name, "file")
		return "m.room.message", caption(object{"msgtype": pipe.FileKind(doc.MimeType), "filename": name, "info": info}, name), keep
	}
	return "", nil, nil
}

// biggest is the largest size of a photo that still downloads.
func biggest(sizes []tg.PhotoSizeClass) (kind string, w, h, size int) {
	for _, one := range sizes {
		var t string
		var sw, sh, ss int
		switch s := one.(type) {
		case *tg.PhotoSize:
			t, sw, sh, ss = s.Type, s.W, s.H, s.Size
		case *tg.PhotoSizeProgressive:
			if len(s.Sizes) == 0 {
				continue
			}
			t, sw, sh, ss = s.Type, s.W, s.H, s.Sizes[len(s.Sizes)-1]
		default:
			continue
		}
		if ss <= pipe.MaxMedia && sw*sh > w*h {
			kind, w, h, size = t, sw, sh, ss
		}
	}
	return
}

func (f *file) location() tg.InputFileLocationClass {
	if f.kind == 'p' {
		return &tg.InputPhotoFileLocation{ID: f.id, AccessHash: f.hash, FileReference: f.ref, ThumbSize: f.size}
	}
	return &tg.InputDocumentFileLocation{ID: f.id, AccessHash: f.hash, FileReference: f.ref}
}

// parseEvent reads a message's event id back into its chat and number.
func parseEvent(id string) (room string, message int, ok bool) {
	rest, found := strings.CutPrefix(id, "$tg/")
	chat, number, cut := strings.Cut(rest, "/")
	if !found || !cut {
		return "", 0, false
	}
	message, err := strconv.Atoi(number)
	room = "!tg/" + chat
	_, _, ok = parseRoom(room)
	return room, message, ok && err == nil && message > 0
}

// capped keeps a download, and stops it at MaxMedia, because a size in a message is only a claim.
type capped struct{ bytes.Buffer }

func (c *capped) Write(p []byte) (int, error) {
	if c.Len()+len(p) > pipe.MaxMedia {
		return 0, pipe.ErrTooBig
	}
	return c.Buffer.Write(p)
}

var errNoFile = errors.New("still has no copy of this. Open it on your phone")

// fetch answers one request from still. kind is photo or file, and only labels the answer.
func (b *bridge) fetch(kind, id string) {
	reply := object{"type": kind, "id": id}
	data, err := b.download(id)
	switch {
	case err == nil:
		reply["data"] = base64.StdEncoding.EncodeToString(data)
	case errors.Is(err, errNoFile), errors.Is(err, errOffline):
		reply["error"] = err.Error()
	case errors.Is(err, pipe.ErrTooBig):
		reply["error"] = "Too big for still. Open it on your phone"
	case errors.Is(err, fileref.ErrNotFound):
		reply["error"] = "Telegram no longer has this. Open it on your phone"
	default:
		reply["error"] = "The download failed. Try again"
		if rpc, ok := tgerr.As(err); ok {
			reply["error"] = "The download failed (" + rpc.Type + "). Try again"
		}
	}
	emit(reply)
}

var errOffline = errors.New("still is not connected to Telegram yet")

func (b *bridge) download(id string) ([]byte, error) {
	client, _, up := b.live()
	if !up {
		return nil, errOffline
	}
	ctx, cancel := context.WithTimeout(b.ctx, 2*time.Minute)
	defer cancel()
	room, message, ok := parseEvent(id)
	if !ok {
		return nil, errNoFile
	}
	f, err := b.saved.file(ctx, room, message)
	if err != nil || f == nil {
		return nil, errors.Join(errNoFile, err)
	}
	peer, err := b.inputPeer(ctx, room)
	if err != nil {
		return nil, errNoFile
	}
	api := client.API()
	location := f.location()
	var out capped
	_, err = client.Downloader().Download(api, location).WithRefresh(fileref.Message(api, peer, message, location)).Stream(ctx, &out)
	if errors.Is(err, downloader.ErrFileNotFound) {
		return nil, fileref.ErrNotFound
	}
	return out.Bytes(), err
}

// only443 lets gotd use Telegram's addresses on port 443 only, the one port the sandbox opens.
type only443 struct{ dcs.Resolver }

func trim(list dcs.List) dcs.List {
	kept := list
	kept.Options = nil
	for _, option := range list.Options {
		if option.Port == 443 {
			kept.Options = append(kept.Options, option)
		}
	}
	return kept
}

func (r only443) Primary(ctx context.Context, dc int, list dcs.List) (transport.Conn, error) {
	return r.Resolver.Primary(ctx, dc, trim(list))
}

func (r only443) MediaOnly(ctx context.Context, dc int, list dcs.List) (transport.Conn, error) {
	return r.Resolver.MediaOnly(ctx, dc, trim(list))
}

func (r only443) CDN(ctx context.Context, dc int, list dcs.List) (transport.Conn, error) {
	return r.Resolver.CDN(ctx, dc, trim(list))
}
