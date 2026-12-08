// Package meta is what the Instagram and Messenger bridges share. It uses
// mautrix-meta, so it is under the GNU AGPL, version 3 or later.
package meta

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"image"
	_ "image/gif"
	"image/jpeg"
	_ "image/png"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"

	"go.mau.fi/mautrix-meta/pkg/messagix/dgw"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
	"golang.org/x/image/draw"
	_ "golang.org/x/image/webp"
	"still/pipe"
)

const thumbnailSide = 320

var (
	// ErrLoggedOut means the login no longer works.
	ErrLoggedOut = errors.New("logged out")
	errHost      = errors.New("not one of Meta's file servers")
)

// Explain says what the person has to do, or returns nil when trying again may
// help. Trying again after a refusal is what gets an account locked.
func Explain(err error, name, site string) error {
	var refused *types.ErrorResponse
	switch {
	case errors.Is(err, httpclient.ErrTokenInvalidated):
		return ErrLoggedOut
	case dgw.IsUnauthorized(err):
		return fmt.Errorf("%s closed the connection", name)
	case errors.Is(err, httpclient.ErrAccountSuspended):
		return fmt.Errorf("%s suspended this account. Open %s to see why", name, site)
	case errors.Is(err, types.ErrContentUnavailable):
		return fmt.Errorf("%s is limiting this account. Open %s to see why", name, site)
	case httpclient.IsPermanentRequestError(err), errors.Is(err, httpclient.ErrUserIDIsZero),
		// The code for a login that is blocked until the person acts.
		errors.As(err, &refused) && refused.ErrorCode == 1357053:
		return fmt.Errorf("%s wants to check it is you. Open %s, then try again", name, site)
	}
	return nil
}

// Ours says whether a link goes to Meta's own file servers. A message must not
// be able to make this Mac contact anyone else.
func Ours(link *url.URL) bool {
	host := strings.ToLower(link.Hostname())
	return link.Scheme == "https" && link.Port() == "" && (strings.HasSuffix(host, ".cdninstagram.com") || strings.HasSuffix(host, ".fbcdn.net"))
}

// files downloads without a login, and does not leave Meta's servers.
var files = http.Client{
	Transport: pipe.Capped{RoundTripper: http.DefaultTransport.(*http.Transport).Clone()},
	CheckRedirect: func(req *http.Request, via []*http.Request) error {
		if !Ours(req.URL) || len(via) > 3 {
			return errHost
		}
		return nil
	},
}

type statusError int

func (s statusError) Error() string { return fmt.Sprintf("status %d", int(s)) }

// Get downloads one file from Meta's servers.
func Get(ctx context.Context, link string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(context.WithValue(ctx, pipe.Limited{}, true), time.Minute)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, link, nil)
	if err != nil {
		return nil, err
	}
	if !Ours(req.URL) {
		return nil, errHost
	}
	resp, err := files.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return nil, statusError(resp.StatusCode)
	}
	return io.ReadAll(resp.Body)
}

// WhyNot explains a failed download.
func WhyNot(err error) string {
	var status statusError
	switch {
	case errors.Is(err, pipe.ErrTooBig):
		return "Too big for still. Open it on your phone"
	case errors.As(err, &status):
		// Meta's links stop working after a while.
		return "This link has expired. Open it on your phone"
	}
	return "The download failed. Try again"
}

// Thumbnail is a small JPEG of the preview, or nil. Meta puts no picture in the
// message, so without this a photo would be only a word.
func Thumbnail(ctx context.Context, link string) []byte {
	data, err := Get(ctx, link)
	if err != nil {
		return nil
	}
	return Shrink(data)
}

// Shrink makes a small JPEG of a picture, or nil.
func Shrink(data []byte) []byte {
	size, _, err := image.DecodeConfig(bytes.NewReader(data))
	if err != nil || size.Width < 1 || size.Height < 1 || size.Width > 4096 || size.Height > 4096 {
		return nil
	}
	full, _, err := image.Decode(bytes.NewReader(data))
	if err != nil {
		return nil
	}
	w, h := size.Width, size.Height
	if longest := max(w, h); longest > thumbnailSide {
		w, h = max(1, w*thumbnailSide/longest), max(1, h*thumbnailSide/longest)
	}
	small := image.NewRGBA(image.Rect(0, 0, w, h))
	draw.ApproxBiLinear.Scale(small, small.Bounds(), full, full.Bounds(), draw.Src, nil)
	var out bytes.Buffer
	if jpeg.Encode(&out, small, &jpeg.Options{Quality: 75}) != nil {
		return nil
	}
	return out.Bytes()
}
