// Package pipe is the part of a bridge that talks to still.
//
// A bridge opens no port. stdin is the database key, then "ack N" per saved
// batch, "photo ID" or "file ID" to fetch an attachment, "send JSON" for a
// message the person confirmed, "login JSON" while linking, and "pin" plus six
// digits once, for Messenger history. stdout is one JSON object per line. When
// stdin closes, the process exits. See SECURITY.md.
package pipe

import (
	"bufio"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	_ "github.com/ncruces/go-sqlite3/driver"
	_ "github.com/ncruces/go-sqlite3/vfs/adiantum"
)

// MaxMedia is the largest attachment a bridge downloads.
const MaxMedia = 32 * 1024 * 1024

type Object = map[string]any

var ErrTooBig = errors.New("too big")

// Requests wait here until the bridge is connected and free.
var (
	Fetches = make(chan [2]string, 8)
	Sends   = make(chan string, 8)
	Logins  = make(chan string, 1)
	// Reads is what a person read in still. Only the WhatsApp bridge listens.
	Reads = make(chan string, 64)
	// Requests to send part of a chat's history again. Only WhatsApp reads them.
	Resends = make(chan string, 4)
	// Faces are people whose picture and about line still wants. Only WhatsApp reads them.
	Faces = make(chan string, 64)
	// Pins is one six-digit Messenger PIN. It is not logged and not stored.
	Pins = make(chan string, 1)
)

// Open reads the key, starts reading requests, and opens the session file.
func Open(path string) (*sql.DB, error) {
	lines := bufio.NewScanner(os.Stdin)
	lines.Buffer(nil, 64*1024*1024)
	if !lines.Scan() {
		return nil, errors.New("no database key on stdin")
	}
	key := lines.Text()
	if raw, err := hex.DecodeString(key); err != nil || len(raw) != 32 {
		return nil, errors.New("the database key is not 32 bytes of hex")
	}
	go readInput(lines)
	return OpenDB(path, key)
}

func OpenDB(path, key string) (*sql.DB, error) {
	// Created here so the mode is right from the first byte.
	file, err := os.OpenFile(path, os.O_CREATE|os.O_RDWR, 0o600)
	if err != nil {
		return nil, fmt.Errorf("session file: %w", err)
	}
	file.Close()
	query := url.Values{"vfs": {"adiantum"}, "_txlock": {"immediate"}, "_pragma": {
		"hexkey('" + key + "')", "busy_timeout(10000)", "foreign_keys(1)", "temp_store(memory)", "secure_delete(1)",
	}}
	// The sandbox on Windows opens a file the bridge may use, but not the folders above it. SQLite's
	// driver looks at all of them for links, unless the path starts in the current folder.
	if _, err = filepath.EvalSymlinks(path); err != nil {
		if err = os.Chdir(filepath.Dir(path)); err != nil {
			return nil, fmt.Errorf("session folder: %w", err)
		}
		path = filepath.Base(path)
	}
	// SQLite wants file:C:/folder/file on Windows, and a plain path escapes the drive and the slashes wrongly.
	escaped := (&url.URL{Path: filepath.ToSlash(path)}).EscapedPath()
	return sql.Open("sqlite3", (&url.URL{Scheme: "file", Opaque: escaped, RawQuery: query.Encode()}).String())
}

var output sync.Mutex

func Emit(value Object) {
	line, err := json.Marshal(value)
	if err != nil {
		os.Exit(1)
	}
	output.Lock()
	defer output.Unlock()
	if _, err = os.Stdout.Write(append(line, '\n')); err != nil {
		os.Exit(1)
	}
}

var acks = struct {
	sync.Mutex
	last    uint64
	waiting map[uint64]chan struct{}
}{waiting: map[uint64]chan struct{}{}}

// Deliver returns once still has saved the batch. If still cannot, the process
// ends before the network is told the messages arrived, and they come again.
func Deliver(batch Object) {
	saved := make(chan struct{})
	acks.Lock()
	acks.last++
	batch["n"] = acks.last
	acks.waiting[acks.last] = saved
	acks.Unlock()
	batch["type"] = "batch"
	Emit(batch)
	select {
	case <-saved:
	case <-time.After(60 * time.Second):
		os.Exit(1)
	}
}

// readInput is the whole input surface after the key. Anything else ends the process.
func readInput(lines *bufio.Scanner) {
	for lines.Scan() {
		verb, rest, _ := strings.Cut(lines.Text(), " ")
		// Nothing here waits, because that would also hold up the acks.
		switch verb {
		case "photo", "file":
			select {
			case Fetches <- [2]string{verb, rest}:
			default:
				Emit(Object{"type": verb, "id": rest, "error": "Too many downloads at once. Try again"})
			}
			continue
		case "send":
			select {
			case Sends <- rest:
			default:
				r, _ := Parse(rest)
				Emit(Object{"type": "sent", "n": r.N, "error": "Not sent: too many messages are waiting"})
			}
			continue
		case "read":
			select {
			case Reads <- rest:
			default:
			}
			continue
		case "resend":
			select {
			case Resends <- rest:
			default:
			}
			continue
		case "face":
			select {
			case Faces <- rest:
			default:
			}
			continue
		case "login":
			select {
			case Logins <- rest:
			default:
			}
			continue
		case "pin":
			if len(rest) == 6 && digitsOnly(rest) {
				select {
				case Pins <- rest:
				default:
				}
			}
			continue
		}
		var number uint64
		if _, err := fmt.Sscanf(lines.Text(), "ack %d", &number); err != nil {
			os.Exit(1)
		}
		Ack(number)
	}
	os.Exit(0)
}

func digitsOnly(s string) bool {
	for _, r := range s {
		if r < '0' || r > '9' {
			return false
		}
	}
	return true
}

// Ack says that still has saved a batch.
func Ack(number uint64) {
	acks.Lock()
	defer acks.Unlock()
	if saved, ok := acks.waiting[number]; ok {
		close(saved)
		delete(acks.waiting, number)
	}
}

// Request is one message a person confirmed in still. It holds exactly one of
// text, file, react, delete, or edit, except that a file can have text as its caption.
// An edit is new words for a message of yours, and nothing else.
type Request struct {
	N      uint64  `json:"n"`
	Chat   string  `json:"chat"`
	Text   string  `json:"text"`
	Reply  *Target `json:"reply"`
	React  *Target `json:"react"`
	Emoji  string  `json:"emoji"`
	Delete *Target `json:"delete"`
	Edit   *Target `json:"edit"`
	File   *File   `json:"file"`
	// New starts a chat that still has not seen. Secret is that choice for Messenger.
	New    bool  `json:"new"`
	Secret *bool `json:"secret"`
	// Timer is the chat's disappearing time in seconds, so a reply disappears too.
	Timer uint32 `json:"timer"`
}

type Target struct {
	ID     string `json:"id"`
	Sender string `json:"sender"`
	Mine   bool   `json:"mine"`
	Text   string `json:"text"`
}

// Message is the network's own id for the message.
func (t *Target) Message() string { return t.ID[strings.LastIndexByte(t.ID, '/')+1:] }

type File struct {
	Name    string `json:"name"`
	Mime    string `json:"mime"`
	Image   bool   `json:"image"`
	W       uint32 `json:"w"`
	H       uint32 `json:"h"`
	Thumb   []byte `json:"thumb"`
	Data    []byte `json:"data"`
	Voice   bool   `json:"voice"`
	Seconds uint32 `json:"seconds"`
}

// Parse refuses anything that is not one clear message.
func Parse(line string) (Request, error) {
	var r Request
	if err := json.Unmarshal([]byte(line), &r); err != nil {
		return r, errors.New("unreadable request")
	}
	if len(r.Text) > 64*1024 || (r.File != nil && len(r.File.Data) == 0) || (r.File != nil && r.File.Voice && (r.File.Image || r.File.Seconds == 0 || strings.TrimSpace(r.Text) != "")) {
		return r, errors.New("still cannot send this")
	}
	if r.Edit != nil {
		if !r.Edit.Mine || strings.TrimSpace(r.Text) == "" || r.File != nil || r.Reply != nil || r.React != nil || r.Delete != nil || r.New || r.Secret != nil {
			return r, errors.New("still cannot send this")
		}
		return r, nil
	}
	if r.Secret != nil && !r.New || r.New && (r.React != nil || r.Delete != nil || r.Reply != nil || strings.TrimSpace(r.Text) == "" && r.File == nil) {
		return r, errors.New("still cannot send this")
	}
	kinds := 0
	for _, has := range []bool{r.React != nil, r.Delete != nil, r.File != nil || strings.TrimSpace(r.Text) != ""} {
		if has {
			kinds++
		}
	}
	if kinds != 1 || (r.Delete != nil && !r.Delete.Mine) {
		return r, errors.New("still cannot send this")
	}
	return r, nil
}

// Limited marks a request whose download stops at MaxMedia.
type Limited struct{}

// Capped stops a download at MaxMedia, because the size in a message is only a claim.
type Capped struct{ http.RoundTripper }

func (c Capped) RoundTrip(req *http.Request) (*http.Response, error) {
	resp, err := c.RoundTripper.RoundTrip(req)
	if err == nil && req.Context().Value(Limited{}) != nil {
		resp.Body = &cappedBody{resp.Body, MaxMedia + 1024}
	}
	return resp, err
}

type cappedBody struct {
	io.ReadCloser
	left int
}

func (c *cappedBody) Read(into []byte) (int, error) {
	n, err := c.ReadCloser.Read(into)
	if c.left -= n; c.left < 0 {
		return 0, ErrTooBig
	}
	return n, err
}
