package main

import (
	"bytes"
	"context"
	"image"
	"image/color"
	"image/jpeg"
	"strings"
	"testing"

	"go.mau.fi/whatsmeow/types"

	"still/pipe"
)

func TestOnlyAPersonsOwnChatGetsAFace(t *testing.T) {
	for line, want := range map[string]bool{
		`{"id":"!wa/61400000001@s.whatsapp.net","picture":"12"}`: true,
		`{"id":"!wa/123456@lid"}`:                                true,
		`{"id":"!wa/1203630@g.us"}`:                              false,
		`{"id":"!wa/status@broadcast"}`:                          false,
		`{"id":"!wa/1313@bot"}`:                                  false,
		`{"id":"!ig/1"}`:                                         false,
		`not json`:                                               false,
	} {
		jid, _, ok := parseFace(line)
		if ok != want {
			t.Errorf("%s: got %v", line, ok)
		}
		if ok && jid.Server != types.DefaultUserServer && jid.Server != types.HiddenUserServer {
			t.Errorf("%s: %s", line, jid)
		}
	}
	if _, known, _ := parseFace(`{"id":"!wa/1@s.whatsapp.net","picture":"77"}`); known != "77" {
		t.Errorf("known picture %q", known)
	}
}

func TestAPictureBecomesFortyEightByFortyEightLevels(t *testing.T) {
	// Dark on the left, light on the right, and wider than tall: the middle square is kept.
	picture := image.NewGray(image.Rect(0, 0, 96, 64))
	for y := range 64 {
		for x := range 96 {
			picture.SetGray(x, y, color.Gray{Y: uint8(min(255, max(0, (x-16)*4)))})
		}
	}
	out := levelsOf(picture)
	if len(out) != faceSide*faceSide || strings.Trim(out, "0123456789abcdef") != "" {
		t.Fatalf("levels %q", out)
	}
	row := out[:faceSide]
	if row[0] != '0' || row[faceSide-1] != 'f' {
		t.Errorf("first row %q", row)
	}
	for i := 1; i < faceSide; i++ {
		if row[i] < row[i-1] {
			t.Errorf("not brighter to the right: %q", row)
		}
	}
	if out[faceSide:2*faceSide] != row {
		t.Errorf("rows differ: %q", out[faceSide:2*faceSide])
	}
	if flat := levelsOf(image.NewGray(image.Rect(0, 0, 8, 8))); flat != strings.Repeat("8", faceSide*faceSide) {
		t.Errorf("a flat picture is grey, got %q", flat[:16])
	}
}

func TestOnlySmallPicturesFromWhatsAppAreFetched(t *testing.T) {
	for _, address := range []string{"http://pps.whatsapp.net/a.jpg", "https://evil.example/a.jpg", "https://whatsapp.net.evil.example/a", "file:///etc/passwd"} {
		if _, err := fetchPicture(context.Background(), address); err == nil || err.Error() != "not a WhatsApp picture" {
			t.Errorf("%s: %v", address, err)
		}
	}
	var big bytes.Buffer
	if err := jpeg.Encode(&big, image.NewGray(image.Rect(0, 0, 2000, 10)), nil); err != nil {
		t.Fatal(err)
	}
	if _, err := decodeSmall(big.Bytes()); err == nil {
		t.Error("a 2000 pixel picture was decoded")
	}
	var small bytes.Buffer
	_ = jpeg.Encode(&small, image.NewGray(image.Rect(0, 0, 96, 96)), nil)
	if _, err := decodeSmall(small.Bytes()); err != nil {
		t.Error(err)
	}
}

func TestAnAboutLineIsOneShortLine(t *testing.T) {
	if got := aboutLine("  busy\n\nat  work "); got != "busy at work" {
		t.Errorf("%q", got)
	}
	if got := aboutLine(strings.Repeat("é", 300)); len([]rune(got)) != mostAbout {
		t.Errorf("%d runes", len([]rune(got)))
	}
}

func TestOnlyPeopleStillAskedAboutAreLookedAtAgain(t *testing.T) {
	b := &bridge{}
	phone := types.NewJID("61400000001", types.DefaultUserServer)
	b.pictureChanged(phone)
	select {
	case line := <-pipe.Faces:
		t.Fatalf("asked about someone still never showed: %s", line)
	default:
	}
	// still asked under the hidden id, so the answer goes back under it.
	b.faced.Store(phone, "!wa/123@lid")
	b.pictureChanged(phone)
	if line := <-pipe.Faces; line != `{"id":"!wa/123@lid","picture":""}` {
		t.Errorf("%s", line)
	}
	if pictureClient.CheckRedirect(nil, nil) == nil {
		t.Error("a redirect is followed")
	}
}

func TestAnAnswerUnderADeviceIdStillCounts(t *testing.T) {
	person := types.NewJID("61400000001", types.DefaultUserServer)
	device := person
	device.Device = 3
	infos := map[types.JID]types.UserInfo{device: {Status: "hi"}}
	if info, ok := userInfo(infos, person); !ok || info.Status != "hi" {
		t.Errorf("not found: %v", ok)
	}
	if _, ok := userInfo(infos, types.NewJID("61400000002", types.DefaultUserServer)); ok {
		t.Error("someone else's answer")
	}
}
