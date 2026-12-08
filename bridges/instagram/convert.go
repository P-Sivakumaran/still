package main

import (
	"context"
	"encoding/base64"
	"fmt"
	"strconv"
	"strings"

	"go.mau.fi/mautrix-meta/pkg/instameow/slidetypes"
	"still/meta"
)

func roomID(chat string) string { return "!ig/" + chat }

func eventID(chat, message string) string { return "$ig/" + chat + "/" + message }

func userID(id int64) string { return "@ig/" + strconv.FormatInt(id, 10) }

func nameOf(user *slidetypes.User) string {
	if user.FullName != "" {
		return user.FullName
	}
	return user.Username
}

// part is one thing a message shows. Instagram can send several photos in one.
type part struct {
	content object
	// url is the full attachment, and preview a small picture of it.
	url, preview string
	sticker      bool
}

// convert returns the Matrix-shaped events still's parser already reads. No
// link to an attachment is in them: those stay in the bridge's own file.
func (b *bridge) convert(ctx context.Context, chat string, m *slidetypes.Message) ([]object, error) {
	if m == nil || m.ID == "" {
		return nil, nil
	}
	name, err := b.saved.name(ctx, m.SenderFBID)
	if err != nil {
		return nil, err
	}
	if m.Sender != nil && nameOf(&m.Sender.UserDict) != "" {
		name = nameOf(&m.Sender.UserDict)
	}
	if m.SenderFBID == b.own() {
		name = "me"
	}
	var expires int64
	if !m.ExpirationTimestampMS.IsZero() && m.ExpirationTimestampMS.UnixMilli() > 0 {
		expires = m.ExpirationTimestampMS.UnixMilli()
	}
	var events []object
	for n, part := range contentOf(m) {
		id := eventID(chat, m.ID)
		if n > 0 {
			id += "+" + strconv.Itoa(n)
		}
		old, err := b.saved.sender(ctx, id)
		if err != nil {
			return nil, err
		}
		if err = b.saved.note(ctx, id, m.SenderFBID, expires, part.url); err != nil {
			return nil, err
		}
		// A message still already has keeps the preview it came with.
		if part.preview != "" && old == 0 {
			if small := meta.Thumbnail(ctx, part.preview); small != nil {
				part.content["still.thumbnail"] = base64.StdEncoding.EncodeToString(small)
			}
		}
		if m.RepliedToMessageID != "" && n == 0 {
			part.content["m.relates_to"] = object{"m.in_reply_to": object{"event_id": eventID(chat, m.RepliedToMessageID)}}
		}
		event := object{
			"event_id": id, "room_id": roomID(chat), "sender": userID(m.SenderFBID), "still.name": name,
			"origin_server_ts": m.TimestampMS.UnixMilli(), "type": "m.room.message", "content": part.content,
		}
		if part.sticker {
			event["type"] = "m.sticker"
		}
		if expires > 0 {
			part.content["com.beeper.disappearing_timer"] = object{"type": "after_send"}
			event["still.expires_ts"] = expires
		}
		events = append(events, event)
	}
	if len(events) == 0 {
		return nil, nil
	}
	for _, reaction := range m.Reactions {
		if reaction == nil {
			continue
		}
		event, err := b.reaction(ctx, chat, m.ID, reaction, false)
		if err != nil {
			return nil, err
		}
		events = append(events, event)
	}
	return events, nil
}

func (b *bridge) reaction(ctx context.Context, chat, message string, r *slidetypes.Reaction, gone bool) (object, error) {
	target, sender := eventID(chat, message), r.SenderFBID
	if sender == 0 {
		// Some removals name only the reaction itself.
		found, err := b.saved.one(ctx, []any{&target, &sender}, "SELECT event_id, sender FROM reactions WHERE id = ?", r.LogMessageID)
		if !found {
			return nil, err
		}
	} else if !gone && r.LogMessageID != "" {
		if _, err := b.saved.db.ExecContext(ctx, "INSERT OR REPLACE INTO reactions VALUES (?, ?, ?)", r.LogMessageID, target, sender); err != nil {
			return nil, err
		}
	}
	name, err := b.saved.name(ctx, sender)
	if err != nil {
		return nil, err
	}
	key := r.Reaction
	if gone {
		key = ""
	}
	// One reaction per person per message, so a new one replaces the old one, and an empty one removes it.
	return object{
		"event_id": fmt.Sprintf("%s/reaction/%d", target, sender), "room_id": roomID(chat), "sender": userID(sender), "still.name": name,
		"origin_server_ts": r.ReactionTimestampMS.UnixMilli(), "type": "m.reaction",
		"content": object{"m.relates_to": object{"rel_type": "m.annotation", "event_id": target, "key": key}},
	}, nil
}

// edit is signed with the author still has for the message, because Instagram
// does not repeat who that is.
func (b *bridge) edit(ctx context.Context, chat string, evt *slidetypes.EditMessageEvent) (object, error) {
	target := eventID(chat, evt.MessageID)
	sender, err := b.saved.sender(ctx, target)
	if err != nil || sender == 0 {
		return nil, err
	}
	when := evt.SlideEditHistoryEntry.TimestampMS.UnixMilli()
	return object{
		"event_id": fmt.Sprintf("%s/edit/%d", target, when), "room_id": roomID(chat), "sender": userID(sender),
		"origin_server_ts": when, "type": "m.room.message",
		"content": object{
			"msgtype": "m.text", "body": "edit", "m.new_content": text(evt.TextBody),
			"m.relates_to": object{"rel_type": "m.replace", "event_id": target},
		},
	}, nil
}

// deletion removes a message. Instagram has already checked who may do that.
func deletion(chat, message string, me int64) object {
	target := eventID(chat, message)
	return object{
		"event_id": target + "/deleted", "room_id": roomID(chat), "sender": userID(me),
		"type": "m.room.redaction", "redacts": target, "still.admin": true, "still.parts": true,
	}
}

func text(body string) object { return object{"msgtype": "m.text", "body": body} }

func contentOf(m *slidetypes.Message) []part {
	media := func(msgtype, name, url, preview string) part {
		return part{content: object{"msgtype": msgtype, "body": name, "filename": name}, url: url, preview: preview}
	}
	attachments := func(all []*slidetypes.Attachment, video bool) (parts []part) {
		for _, a := range all {
			if a == nil {
				continue
			}
			if video || strings.Contains(a.Typename, "Video") || a.DashManifest != "" {
				parts = append(parts, media("m.video", "video", a.AttachmentCDNURL, a.PreviewCDNURL))
			} else {
				url := a.AttachmentCDNURL
				if url == "" {
					url = a.PreviewCDNURL
				}
				parts = append(parts, media("m.image", "photo", url, a.PreviewCDNURL))
			}
		}
		return
	}
	// A photo or video that can be seen once or twice stays on the phone.
	raven := func(r *slidetypes.MessageContentRavenImage, video bool) []part {
		if r.ViewMode == slidetypes.RavenViewModeKeepInChat && r.Attachment != nil {
			return attachments([]*slidetypes.Attachment{r.Attachment}, video)
		}
		kind := "m.image"
		if video {
			kind = "m.video"
		}
		once := media(kind, "view once, open it on your phone", "", "")
		once.content["com.beeper.view_limited"] = object{"type": "once"}
		return []part{once}
	}
	switch c := m.Content.Content.(type) {
	case *slidetypes.MessageContentText:
		body := c.TextBody
		if body == "" {
			body = m.TextBody
		}
		if body == "" {
			return nil
		}
		return []part{{content: text(body)}}
	case *slidetypes.MessageContentAdminText:
		if c.IsReactionActionLog {
			return nil
		}
		var all strings.Builder
		for _, fragment := range c.TextFragments {
			all.WriteString(fragment.Plaintext)
		}
		if all.Len() == 0 {
			return nil
		}
		return []part{{content: object{"msgtype": "m.notice", "body": all.String()}}}
	case *slidetypes.MessageContentImage:
		return attachments(c.Attachments, false)
	case *slidetypes.MessageContentVideo:
		return attachments(c.Videos, true)
	case *slidetypes.MessageContentMultiMedia:
		return attachments(c.Attachments, false)
	case *slidetypes.MessageContentRavenImage:
		return raven(c, false)
	case *slidetypes.MessageContentRavenVideo:
		return raven((*slidetypes.MessageContentRavenImage)(c), true)
	case *slidetypes.MessageContentAudio:
		var parts []part
		for _, a := range c.AudioAttachments {
			if a != nil {
				voice := media("m.audio", "audio", a.AttachmentCDNURL, "")
				voice.content["org.matrix.msc3245.voice"] = object{}
				voice.content["info"] = object{"duration": a.PlayableDurationMS}
				delete(voice.content, "filename")
				parts = append(parts, voice)
			}
		}
		return parts
	case *slidetypes.MessageContentAnimatedMedia:
		var parts []part
		for _, a := range c.AnimatedMedia {
			if a != nil {
				gif := media("m.video", "gif", a.AttachmentMP4URL, a.PreviewCDNURL)
				gif.content["fi.mau.gif"] = true
				parts = append(parts, gif)
			}
		}
		return parts
	case *slidetypes.MessageContentSticker:
		return []part{{content: object{"body": "sticker", "info": object{}}, url: c.PreviewURL, sticker: true}}
	case *slidetypes.MessageContentMusicSticker:
		words := strings.Trim("song: "+c.AudioTrack.Title+", "+c.AudioTrack.DisplayArtist, ", ")
		if !meta.Held(c.AudioTrack.Web30SPreviewDownloadURL) {
			return []part{{content: text(words)}}
		}
		return []part{media("m.audio", words, c.AudioTrack.Web30SPreviewDownloadURL, "")}
	case *slidetypes.MessageContentAISearchResponse:
		lines := []string{c.MessageTextBody}
		for _, source := range c.SearchSources {
			lines = append(lines, strings.TrimSpace(source.SourceTitle+" "+meta.Link(source.SourceURL)))
		}
		if words := strings.TrimSpace(strings.Join(lines, "\n")); words != "" {
			return []part{{content: text(words)}}
		}
	case *slidetypes.MessageContentXMA:
		// A shared post, reel, story, or profile.
		lines := []string{}
		add := func(line string) {
			if line = strings.TrimSpace(line); line != "" && !strings.Contains(strings.Join(lines, "\n"), line) {
				lines = append(lines, line)
			}
		}
		add(c.XMATextBody)
		add(m.TextBody)
		if x := c.XMA; x != nil {
			add(x.HeaderTitleText)
			add(x.TitleText)
			add(x.XMATitle)
			add(x.SubtitleText)
			add(x.CaptionBodyText)
			add(meta.Link(x.TargetURL))
			for _, link := range append([]string{x.TargetURL}, buttons(x)...) {
				if at := meta.Spot(link); at != "" {
					return []part{{content: object{"msgtype": "m.location", "body": strings.Join(lines, "\n"), "geo_uri": at}}}
				}
			}
			if shared := sharedPost(x); shared != nil {
				shared.content["body"] = strings.Join(lines, "\n")
				return []part{*shared}
			}
		}
		if len(lines) == 0 {
			lines = []string{"shared something, open it on your phone"}
		}
		return []part{{content: text(strings.Join(lines, "\n"))}}
	}
	if m.TextBody != "" {
		return []part{{content: text(m.TextBody)}}
	}
	return []part{{content: object{"msgtype": "m.notice", "body": "something still cannot show, open it on your phone"}}}
}

func buttons(x *slidetypes.XMAContent) (links []string) {
	for _, button := range x.CTAButtons {
		if button != nil {
			links = append(links, button.ActionURL)
		}
	}
	return links
}

// sharedPost is the picture of a post or reel, or nil. A reel keeps its number
// in place of a link, and is asked for when the person plays it.
func sharedPost(x *slidetypes.XMAContent) *part {
	image := x.PreviewImage
	if image == nil || image.URL == "" && image.FallbackURL == "" {
		image = x.XMAPreviewImage
	}
	if image == nil || meta.Story(x.TargetURL) {
		return nil
	}
	url := image.URL
	if url == "" {
		url = image.FallbackURL
	}
	if !meta.Held(url) {
		return nil
	}
	if post := reelOf(x.TargetURL, x.TargetID); post != "" {
		return &part{content: object{"msgtype": "m.video", "filename": "reel", "still.click": true}, url: post, preview: url}
	}
	return &part{content: object{"msgtype": "m.image", "filename": "post"}, url: url, preview: url}
}
