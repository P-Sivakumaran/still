package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"image"
	_ "image/jpeg"
	"io"
	"net/http"
	"net/url"
	"slices"
	"strings"
	"time"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/types"

	"still/pipe"
)

// A portrait is 48 by 48 levels of light, one hex digit each. Nothing else of a photo is kept.
const (
	faceSide    = 48
	mostFace    = 256 * 1024
	mostAbout   = 140
	facesAtOnce = 20
	// Pictures are fetched one at a time, this far apart, and groups further apart.
	facePause = time.Second
	faceGap   = 3 * time.Second
	// How long asks are dropped after WhatsApp refuses one.
	faceQuiet = 5 * time.Minute
)

// faceAsk is one person still wants a face for, with the picture id it already has.
type faceAsk struct {
	ID      string `json:"id"`
	Picture string `json:"picture"`
}

// parseFace accepts only a person's own WhatsApp chat.
func parseFace(line string) (types.JID, string, bool) {
	var ask faceAsk
	if json.Unmarshal([]byte(line), &ask) != nil || !strings.HasPrefix(ask.ID, "!wa/") {
		return types.JID{}, "", false
	}
	jid, err := types.ParseJID(strings.TrimPrefix(ask.ID, "!wa/"))
	if err != nil || skipChat(jid) || jid.IsBot() || (jid.Server != types.DefaultUserServer && jid.Server != types.HiddenUserServer) {
		return types.JID{}, "", false
	}
	return jid, ask.Picture, true
}

// faces answers still's asks in groups: one look-up for the about lines and picture ids,
// then a small preview for each picture that changed. Groups are spaced out, and after
// WhatsApp refuses one, asks are dropped for a while.
func (b *bridge) faces() {
	var quietUntil time.Time
	for line := range pipe.Faces {
		asks := map[types.JID]faceAsk{}
		take := func(line string) {
			if jid, known, ok := parseFace(line); ok {
				var ask faceAsk
				_ = json.Unmarshal([]byte(line), &ask)
				asks[b.canonical(jid)] = faceAsk{ID: ask.ID, Picture: known}
			}
		}
		take(line)
		for more := true; more && len(asks) < facesAtOnce; {
			select {
			case line := <-pipe.Faces:
				take(line)
			default:
				more = false
			}
		}
		if len(asks) == 0 || !b.client.IsLoggedIn() || time.Now().Before(quietUntil) {
			continue
		}
		if err := b.lookUp(asks); err != nil {
			quietUntil = time.Now().Add(faceQuiet)
		}
		time.Sleep(faceGap)
	}
}

// lookUp answers one group of asks, each under the id still asked with, and each as soon as
// it is ready. About lines come in one batch. Each picture is asked for on its own, because
// only that answer says for certain whether there is one, and it costs no download when the
// picture still has the id still knows. It gives up after WhatsApp says to slow down, or after
// a few failures.
func (b *bridge) lookUp(asks map[types.JID]faceAsk) error {
	jids := make([]types.JID, 0, len(asks))
	for jid, ask := range asks {
		jids = append(jids, jid)
		b.faced.Store(jid, ask.ID)
	}
	infos, err := b.client.GetUserInfo(b.ctx, jids)
	if errors.Is(err, whatsmeow.ErrIQRateOverLimit) {
		return err
	}
	failed := 0
	for _, jid := range jids {
		ask := asks[jid]
		face := object{"id": ask.ID}
		if info, ok := userInfo(infos, jid); ok {
			face["about"] = aboutLine(info.Status)
		}
		picture, levels, changed, err := b.portrait(jid, ask.Picture)
		switch {
		case errors.Is(err, whatsmeow.ErrIQRateOverLimit):
			return err
		case err != nil:
			if failed++; failed >= 3 {
				return err
			}
		case changed:
			face["picture"], face["levels"] = picture, levels
		default:
			face["picture"] = picture
		}
		pipe.Deliver(object{"events": []object{}, "rooms": object{}, "faces": []object{face}, "aliases": b.newAliases(), "me": b.me()})
		time.Sleep(facePause)
	}
	return nil
}

// userInfo finds a person's answer, which may come back under a device id.
func userInfo(infos map[types.JID]types.UserInfo, jid types.JID) (types.UserInfo, bool) {
	if info, ok := infos[jid]; ok {
		return info, true
	}
	for got, info := range infos {
		if got.User == jid.User && got.Server == jid.Server {
			return info, true
		}
	}
	return types.UserInfo{}, false
}

// hiddenPicture is the id kept for a picture someone hides from you, so they are not
// looked up again for a while. It is never sent to WhatsApp.
const hiddenPicture = "hidden"

// portrait asks for someone's picture and returns its id and levels. changed is false
// when the picture still has the id still knows, and then nothing is downloaded.
func (b *bridge) portrait(jid types.JID, known string) (picture, levels string, changed bool, err error) {
	existing := known
	if existing == hiddenPicture {
		existing = ""
	}
	info, err := b.client.GetProfilePictureInfo(b.ctx, jid, &whatsmeow.GetProfilePictureParams{Preview: true, ExistingID: existing})
	switch {
	case errors.Is(err, whatsmeow.ErrProfilePictureNotSet):
		return "", "", true, nil
	case errors.Is(err, whatsmeow.ErrProfilePictureUnauthorized):
		return hiddenPicture, "", true, nil
	case err != nil:
		return "", "", false, err
	case info == nil:
		return known, "", false, nil
	}
	shot, err := fetchPicture(b.ctx, info.URL)
	if err != nil {
		return "", "", false, err
	}
	return info.ID, levelsOf(shot), true, nil
}

// pictureClient follows no redirects, so a picture cannot come from anywhere else.
var pictureClient = &http.Client{CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}

// fetchPicture downloads a small picture, only from WhatsApp's own servers.
func fetchPicture(ctx context.Context, address string) (image.Image, error) {
	where, err := url.Parse(address)
	if err != nil || where.Scheme != "https" || !strings.HasSuffix(where.Hostname(), ".whatsapp.net") {
		return nil, errors.New("not a WhatsApp picture")
	}
	ctx, cancel := context.WithTimeout(ctx, 20*time.Second)
	defer cancel()
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, where.String(), nil)
	if err != nil {
		return nil, err
	}
	response, err := pictureClient.Do(request)
	if err != nil {
		return nil, err
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		return nil, errors.New(response.Status)
	}
	data, err := io.ReadAll(io.LimitReader(response.Body, mostFace+1))
	if err != nil || len(data) > mostFace {
		return nil, errors.New("the picture is too big")
	}
	return decodeSmall(data)
}

// decodeSmall refuses anything too large to be a preview before decoding it.
func decodeSmall(data []byte) (image.Image, error) {
	config, _, err := image.DecodeConfig(bytes.NewReader(data))
	if err != nil || config.Width > 1024 || config.Height > 1024 || config.Width < 1 || config.Height < 1 {
		return nil, errors.New("not a small picture")
	}
	picture, _, err := image.Decode(bytes.NewReader(data))
	return picture, err
}

// levelsOf averages the middle square of a picture into 48 by 48 cells of brightness,
// stretched so the darkest cells are 0 and the brightest are f.
func levelsOf(picture image.Image) string {
	bounds := picture.Bounds()
	side := min(bounds.Dx(), bounds.Dy())
	left, top := bounds.Min.X+(bounds.Dx()-side)/2, bounds.Min.Y+(bounds.Dy()-side)/2
	var light [faceSide * faceSide]float64
	for cy := range faceSide {
		for cx := range faceSide {
			x0, x1 := left+cx*side/faceSide, left+(cx+1)*side/faceSide
			y0, y1 := top+cy*side/faceSide, top+(cy+1)*side/faceSide
			var sum, n float64
			for y := y0; y < max(y1, y0+1); y++ {
				for x := x0; x < max(x1, x0+1); x++ {
					r, g, b, _ := picture.At(x, y).RGBA()
					sum += 0.299*float64(r) + 0.587*float64(g) + 0.114*float64(b)
					n++
				}
			}
			light[cy*faceSide+cx] = sum / n
		}
	}
	// The darkest and lightest few cells are left out, so one bright spot does not grey the rest.
	sorted := light
	slices.Sort(sorted[:])
	low, high := sorted[len(sorted)/50], sorted[len(sorted)-1-len(sorted)/50]
	var out strings.Builder
	for _, l := range light {
		level := 8
		if high > low {
			level = int(min(1, max(0, (l-low)/(high-low))) * 15.999)
		}
		out.WriteByte("0123456789abcdef"[level])
	}
	return out.String()
}

// aboutLine is the about text on one short line.
func aboutLine(status string) string {
	line := strings.Join(strings.Fields(status), " ")
	if runes := []rune(line); len(runes) > mostAbout {
		line = string(runes[:mostAbout])
	}
	return line
}

// pictureChanged looks again at someone whose picture WhatsApp says changed, only if
// still asked about them since the bridge started. A full queue drops it.
func (b *bridge) pictureChanged(jid types.JID) {
	room, asked := b.faced.Load(jid)
	if !asked {
		return
	}
	line, _ := json.Marshal(faceAsk{ID: room.(string)})
	select {
	case pipe.Faces <- string(line):
	default:
	}
}

// aboutChanged passes on a new about line, only for someone still asked about.
func (b *bridge) aboutChanged(jid types.JID, status string) {
	if room, asked := b.faced.Load(jid); asked {
		pipe.Deliver(object{"events": []object{}, "rooms": object{}, "faces": []object{{"id": room, "about": aboutLine(status)}}, "aliases": b.newAliases(), "me": b.me()})
	}
}
