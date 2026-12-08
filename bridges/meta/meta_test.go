package meta

import (
	"bytes"
	"context"
	"errors"
	"image"
	"image/jpeg"
	"net/url"
	"testing"

	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
)

func TestOnlyMetaServersAreContacted(t *testing.T) {
	for link, want := range map[string]bool{
		"https://scontent.cdninstagram.com/a": true, "https://scontent.xx.fbcdn.net/a": true,
		"http://scontent.cdninstagram.com/a": false, "https://cdninstagram.com.evil.com/a": false,
		"https://evilfbcdn.net/a": false, "https://127.0.0.1/a": false, "https://x.fbcdn.net:8443/a": false,
		"https://x.fbcdn.net@evil.com/a": false,
	} {
		parsed, err := url.Parse(link)
		if err != nil || Ours(parsed) != want {
			t.Fatal(link, err)
		}
	}
	var big bytes.Buffer
	_ = jpeg.Encode(&big, image.NewRGBA(image.Rect(0, 0, 1000, 500)), nil)
	size, err := jpeg.DecodeConfig(bytes.NewReader(Shrink(big.Bytes())))
	if err != nil || size.Width != 320 || size.Height != 160 || Shrink([]byte("no")) != nil {
		t.Fatal(size, err)
	}
}

func TestARefusalStopsTheBridge(t *testing.T) {
	if !errors.Is(Explain(httpclient.ErrTokenInvalidatedRedirect, "x", "y"), ErrLoggedOut) {
		t.Fatal("a logged-out session has to be linked again")
	}
	for _, err := range []error{httpclient.ErrChallengeRequired, httpclient.ErrAccountSuspended, httpclient.ErrConsentRequired, httpclient.ErrUserIDIsZero} {
		if Explain(err, "x", "y") == nil {
			t.Fatal("still would keep trying after", err)
		}
	}
	if Explain(context.DeadlineExceeded, "x", "y") != nil {
		t.Fatal("a slow network is worth another try")
	}
}
