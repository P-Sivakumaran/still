package main

import (
	"strings"
	"testing"
	"time"

	"still/pipe"
)

func TestTextInAndOut(t *testing.T) {
	cmd, err := sendCmd(4, "hi")
	if err != nil {
		t.Fatal(err)
	}
	if cmd != `/_send @4 json [{"msgContent":{"type":"text","text":"hi"}}]` {
		t.Fatal(cmd)
	}
	if strings.Contains(cmd, "live=") {
		t.Fatal(cmd)
	}
	contacts, groups := receiptsOff(3)
	if contacts != "/_set receipts contacts 3 off clear_overrides=on" || groups != "/_set receipts groups 3 off clear_overrides=on" {
		t.Fatal(contacts, groups)
	}
	ok, err := pipe.Parse(`{"n":1,"chat":"!sx/4","text":"hi"}`)
	if !canSend(ok, err) {
		t.Fatal("text")
	}
	file, err := pipe.Parse(`{"n":1,"chat":"!sx/4","text":"hi","file":{"name":"a","mime":"text/plain","data":"YQ=="}}`)
	if canSend(file, err) {
		t.Fatal("file")
	}
	raw := []byte(`{"type":"newChatItems","chatItems":[
		{"chatInfo":{"type":"direct","contact":{"contactId":4,"localDisplayName":"Ann","profile":{"displayName":"Ann"}}},
		 "chatItem":{"chatDir":{"type":"directRcv"},"meta":{"itemId":9,"itemTs":"2026-12-14T01:02:03.000Z","itemText":"hi"},
		  "content":{"type":"rcvMsgContent","msgContent":{"type":"text","text":"hi"}}}},
		{"chatInfo":{"type":"direct","contact":{"contactId":4,"profile":{"displayName":"Ann"}}},
		 "chatItem":{"chatDir":{"type":"directSnd"},"meta":{"itemId":10,"itemTs":"2026-12-14T01:02:04Z","itemText":"yo"},
		  "content":{"type":"sndMsgContent","msgContent":{"type":"text","text":"yo"}}}},
		{"chatInfo":{"type":"direct","contact":{"contactId":4,"profile":{"displayName":"Ann"}}},
		 "chatItem":{"chatDir":{"type":"directRcv"},"meta":{"itemId":11,"itemTs":"2026-12-14T01:02:05Z","itemText":"pic"},
		  "content":{"type":"rcvMsgContent","msgContent":{"type":"image","text":""}}}}
	]}`)
	batch, kind := batchOf(raw)
	if kind != "text" {
		t.Fatal(kind)
	}
	events := batch["events"].([]pipe.Object)
	if len(events) != 2 {
		t.Fatal(len(events))
	}
	if events[0]["event_id"] != "$sx/4/9" || events[0]["room_id"] != "!sx/4" || events[0]["sender"] != "@sx/4" || events[0]["still.name"] != "Ann" {
		t.Fatal(events[0])
	}
	if events[0]["content"].(pipe.Object)["body"] != "hi" {
		t.Fatal(events[0])
	}
	if events[1]["sender"] != "@sx/me" || events[1]["still.name"] != "me" || events[1]["event_id"] != "$sx/4/10" {
		t.Fatal(events[1])
	}
	if batch["me"] != "@sx/me" {
		t.Fatal(batch["me"])
	}
	if batch["rooms"].(pipe.Object)["!sx/4"] != "Ann" {
		t.Fatal(batch["rooms"])
	}
	contact, kind := batchOf([]byte(`{"type":"contactSndReady","contact":{"contactId":4,"localDisplayName":"Ann","profile":{"displayName":"Ann"}}}`))
	if kind != "contact" || contact["rooms"].(pipe.Object)["!sx/4"] != "Ann" {
		t.Fatal(kind, contact)
	}
	if _, kind = batchOf([]byte(`{"type":"chatCmdError"}`)); kind != "" {
		t.Fatal(kind)
	}
}

func TestDisappearingAndDeleted(t *testing.T) {
	item := func(dir, kind, timed string) string {
		return `{"chatInfo":{"type":"direct","contact":{"contactId":4,"profile":{"displayName":"Ann"}}},
			"chatItem":{"chatDir":{"type":"` + dir + `"},"meta":{"itemId":9,"itemTs":"2026-12-14T01:02:03Z","itemText":"hi"` + timed + `},
			"content":{"type":"` + kind + `","msgContent":{"type":"text","text":"hi"}}}}`
	}
	end := func(raw string) any {
		batch, _ := batchOf([]byte(`{"type":"newChatItems","chatItems":[` + raw + `]}`))
		return batch["events"].([]pipe.Object)[0]["still.expires_ts"]
	}
	if got := end(item("directRcv", "rcvMsgContent", "")); got != nil {
		t.Fatal("no timer means it stays", got)
	}
	before := time.Now().UnixMilli()
	got, _ := end(item("directRcv", "rcvMsgContent", `,"itemTimed":{"ttl":60}`)).(int64)
	if got < before+60000 || got > time.Now().UnixMilli()+60000 {
		t.Fatal("a message you got counts from now", got)
	}
	if got := end(item("directSnd", "sndMsgContent", `,"itemTimed":{"ttl":60,"deleteAt":"2026-12-14T01:03:03Z"}`)); got != time.Date(2026, 12, 14, 1, 3, 3, 0, time.UTC).UnixMilli() {
		t.Fatal("SimpleX's own time wins", got)
	}
	batch, kind := batchOf([]byte(`{"type":"chatItemsDeleted","byUser":false,"timed":false,"chatItemDeletions":[{"deletedChatItem":` + item("directRcv", "rcvMsgContent", "") + `}]}`))
	if kind != "text" {
		t.Fatal(kind)
	}
	gone := batch["events"].([]pipe.Object)[0]
	if gone["type"] != "m.room.redaction" || gone["redacts"] != "$sx/4/9" || gone["room_id"] != "!sx/4" {
		t.Fatal(gone)
	}
}
