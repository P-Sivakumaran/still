package main

import (
	"context"
	"encoding/base64"
	"errors"
	"regexp"
	"strings"
	"time"

	"still/meta"
)

var (
	reelLink = regexp.MustCompile(`^https://(?:www\.)?instagram\.com/(?:[\w.]+/)?reels?/([\w-]+)/?(?:\?|$)`)
	number   = regexp.MustCompile(`^[1-9][0-9]{0,24}$`)
	errReel  = errors.New("no video")
)

// reelOf is what the bridge keeps to find a reel later, or nothing.
func reelOf(link, id string) string {
	code := reelLink.FindStringSubmatch(link)
	if code == nil || !number.MatchString(id) {
		return ""
	}
	return "reel:" + id + "/" + code[1]
}

// reel asks Instagram where the video is now, the way its website does.
func (b *bridge) reel(post string) (string, error) {
	if b.own() == 0 {
		return "", errors.New("not connected yet")
	}
	ctx, cancel := context.WithTimeout(b.ctx, 30*time.Second)
	defer cancel()
	id, code, _ := strings.Cut(post, "/")
	found, err := b.client.FetchMedia(ctx, id, code)
	if err != nil {
		return "", err
	}
	if found == nil || len(found.Items) == 0 || found.Items[0] == nil {
		return "", errReel
	}
	var all []version
	for _, video := range found.Items[0].VideoVersions {
		all = append(all, version{video.URL, video.Width})
	}
	if url := fitting(all); url != "" {
		return url, nil
	}
	return "", errReel
}

type version struct {
	url  string
	wide int
}

// fitting is the smallest video that still fills the screen, or the largest there is.
func fitting(all []version) string {
	const enough = 720
	var best version
	for _, v := range all {
		if v.url != "" && (best.url == "" || best.wide < enough && v.wide > best.wide || v.wide >= enough && v.wide < best.wide) {
			best = v
		}
	}
	return best.url
}

// fetch answers one request from still. kind is photo or file, and only labels the answer.
func (b *bridge) fetch(kind, id string) {
	reply := object{"type": kind, "id": id}
	link, err := b.saved.url(b.ctx, id)
	if post, ok := strings.CutPrefix(link, "reel:"); ok && err == nil {
		link, err = b.reel(post)
	}
	var data []byte
	if err == nil && link != "" {
		data, err = meta.Get(b.ctx, link)
	}
	switch {
	case errors.Is(err, errReel):
		reply["error"] = "Instagram has no video for this. Open it on your phone"
	case err != nil:
		reply["error"] = meta.WhyNot(err)
	case link == "":
		reply["error"] = "still has no copy of this. Open it on your phone"
	default:
		reply["data"] = base64.StdEncoding.EncodeToString(data)
	}
	emit(reply)
}
