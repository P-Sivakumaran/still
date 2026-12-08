package main

import (
	"encoding/base64"

	"still/meta"
)

// fetch answers one request from still. kind is photo or file, and only labels the answer.
func (b *bridge) fetch(kind, id string) {
	reply := object{"type": kind, "id": id}
	link, err := b.saved.url(b.ctx, id)
	var data []byte
	if err == nil && link != "" {
		data, err = meta.Get(b.ctx, link)
	}
	switch {
	case err != nil:
		reply["error"] = meta.WhyNot(err)
	case link == "":
		reply["error"] = "still has no copy of this. Open it on your phone"
	default:
		reply["data"] = base64.StdEncoding.EncodeToString(data)
	}
	emit(reply)
}
