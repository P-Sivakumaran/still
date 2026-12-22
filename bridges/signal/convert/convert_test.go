package convert

import (
	"testing"
	"time"
)

func TestDirectAndGroupRooms(t *testing.T) {
	aci := "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
	room, ok := DirectRoom(aci)
	if !ok || room != "!sg/"+aci {
		t.Fatalf("direct room %q %v", room, ok)
	}
	if _, ok = DirectRoom("not-a-uuid"); ok {
		t.Fatal("a phone number is not an account id")
	}
	got, ok := DirectACI(room)
	if !ok || got != aci {
		t.Fatalf("aci %q %v", got, ok)
	}
	if _, ok = DirectACI("!sg/g/abc"); ok {
		t.Fatal("a group is not a direct chat")
	}
	group, ok := GroupRoom("ab/c+def=")
	if !ok || group != "!sg/g/ab/c+def=" {
		t.Fatalf("group %q %v", group, ok)
	}
	if _, ok = DirectACI(group); ok {
		t.Fatal("a group is not a direct chat")
	}
	if _, ok = GroupRoom("hello world"); ok {
		t.Fatal("a space does not belong in a group id")
	}
}

func TestNamesAndText(t *testing.T) {
	if DisplayName("Ada", "nick", "profile", "+1555") != "Ada" {
		t.Fatal("the address book wins")
	}
	if DisplayName("", "", "Pat", "") != "Pat" {
		t.Fatal("profile is the fallback")
	}
	if DisplayName("  ", "", "", "+1555") != "+1555" {
		t.Fatal("a blank name is not a name")
	}
	aci := "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
	sender, ok := Sender(aci)
	if !ok || sender != "@sg/"+aci {
		t.Fatal(sender)
	}
	event := Text("!sg/"+aci, sender, "Ada", "hello", 1700000000000)
	if event["event_id"] != "$sg/"+aci+"/1700000000000" {
		t.Fatal(event["event_id"])
	}
	if event["content"].(map[string]any)["body"] != "hello" {
		t.Fatal(event["content"])
	}
}

func TestAMessageDisappears(t *testing.T) {
	saved := time.UnixMilli(1700000009000)
	event := Text("!sg/a", "@sg/a", "Ada", "hello", 1700000000000)
	Ends(event, saved, 0)
	if _, ok := event["still.expires_ts"]; ok {
		t.Fatal("no timer means it stays")
	}
	Ends(event, saved, 30)
	if event["still.expires_ts"] != int64(1700000039000) {
		t.Fatal("the time counts from when it was saved", event["still.expires_ts"])
	}
}

func TestADeleteNamesTheMessage(t *testing.T) {
	sent := Text("!sg/a", "@sg/a", "Ada", "oops", 1700000000000)
	gone := Deletion("!sg/a", "@sg/a", 1700000000000)
	if gone["redacts"] != sent["event_id"] || gone["event_id"] == sent["event_id"] {
		t.Fatal(gone)
	}
	if gone["still.admin"] != false {
		t.Fatal("anyone could delete anything")
	}
}

func TestAnOldTimerDoesNotComeBack(t *testing.T) {
	timer := Timer{}.Next(60, 0)
	if timer.Seconds != 60 {
		t.Fatal("a chat without numbers still has a timer")
	}
	timer = timer.Next(0, 3)
	if timer.Next(60, 2) != (Timer{0, 3}) {
		t.Fatal("an old message turned the timer back on")
	}
	if timer.Next(30, 4) != (Timer{30, 4}) {
		t.Fatal("a new change counts")
	}
}
