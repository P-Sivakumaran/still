package main

import (
	"bufio"
	"bytes"
	"crypto/rand"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"

	"still/pipe"
)

var (
	errRefused = errors.New("simplex-chat refused the connection")
	errPlain   = errors.New("SimpleX was linked before still encrypted its files. Unlink it in settings, then link it again")
	errOpen    = errors.New("simplex-chat was built without still's changes; run scripts/build-bridge.sh")
)

// Talk starts simplex-chat and checks that /user comes back on its localhost socket.
// The server does not listen until a profile exists, or it waits on stdin for a name.
func Talk(bin, dir, key string) (string, error) {
	chat, err := openChat(bin, dir, key)
	if err != nil {
		return "", err
	}
	defer chat.Close()
	raw, err := chat.ask("/user")
	if err != nil {
		return "", err
	}
	if respType(raw) == "" {
		return "", errors.New("simplex-chat did not answer")
	}
	return respType(raw), nil
}

type live struct {
	cmd    *exec.Cmd
	exited chan struct{}
	conn   net.Conn
	br     *bufio.Reader
	mu     sync.Mutex
	write  sync.Mutex
	n      int
	wait   map[string]chan []byte
	events chan []byte
	stop   sync.Once
}

// patience is how long simplex-chat may do nothing before it answers. Its first start makes its
// database in hundreds of small steps, which a busy disk stretches from seconds to many minutes, so
// it may take as long as it likes while its files change.
const patience = 45 * time.Second

// said is how often still hears that it is not ready yet. still gives up after a longer silence.
const said = 30 * time.Second

// steps changes whenever simplex-chat writes to its files.
func steps(dir string) string {
	names, _ := filepath.Glob(filepath.Join(dir, "chat_*"))
	seen := ""
	for _, name := range names {
		if about, err := os.Stat(name); err == nil {
			seen += fmt.Sprintf("%s %d %d\n", name, about.Size(), about.ModTime().UnixNano())
		}
	}
	return seen
}

// openChat starts simplex-chat. The key of its database and the password of its socket go in on
// stdin, because other programs can read a program's arguments and environment.
func openChat(bin, dir, key string) (*live, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	// Older builds kept its output here, and it prints every message you send.
	if err := os.Remove(filepath.Join(dir, "chat.log")); err != nil && !errors.Is(err, os.ErrNotExist) {
		return nil, err
	}
	if plain(dir) {
		return nil, errPlain
	}
	port, err := freePort()
	if err != nil {
		return nil, err
	}
	password, err := newSecret()
	if err != nil {
		return nil, err
	}
	cmd := exec.Command(bin, chatArgs(dir, port)...)
	cmd.Dir = dir
	cmd.Env = []string{"HOME=" + dir, "TMPDIR=" + dir}
	hide(cmd)
	cmd.Stdin = strings.NewReader(key + "\n" + password + "\n")
	cmd.Stdout = io.Discard
	cmd.Stderr = io.Discard
	if err = cmd.Start(); err != nil {
		return nil, err
	}
	chat := &live{
		cmd:    cmd,
		exited: make(chan struct{}),
		wait:   map[string]chan []byte{},
		events: make(chan []byte, 256),
	}
	go func() {
		_ = cmd.Wait()
		close(chat.exited)
	}()
	moved, told, seen := time.Now(), time.Now(), ""
	var last error
	for time.Since(moved) < patience {
		if now := steps(dir); now != seen {
			moved, seen = time.Now(), now
		}
		if time.Since(told) > said {
			told = time.Now()
			pipe.Emit(pipe.Object{"type": "notice", "text": "SimpleX is getting ready. The first time can take a few minutes."})
		}
		select {
		case <-chat.exited:
			chat.Close()
			return nil, errors.New("simplex-chat stopped before it answered")
		default:
		}
		conn, br, err := dialWS(port, password)
		if err == nil {
			chat.conn = conn
			if err = locked(port, dir); err != nil {
				chat.Close()
				return nil, err
			}
			chat.br = br
			go chat.read()
			return chat, nil
		}
		last = err
		time.Sleep(200 * time.Millisecond)
	}
	chat.Close()
	return nil, fmt.Errorf("simplex-chat did not answer: %v", last)
}

func (c *live) Close() {
	if c == nil {
		return
	}
	if c.conn != nil {
		_ = c.conn.Close()
	}
	if c.cmd != nil && c.cmd.Process != nil {
		_ = c.cmd.Process.Kill()
	}
	if c.exited != nil {
		<-c.exited
	}
	c.finish()
}

func (c *live) finish() {
	c.stop.Do(func() {
		if c.events != nil {
			close(c.events)
		}
	})
}

func (c *live) ask(cmd string) ([]byte, error) {
	c.mu.Lock()
	c.n++
	id := strconv.Itoa(c.n)
	ch := make(chan []byte, 1)
	c.wait[id] = ch
	c.mu.Unlock()
	body, err := json.Marshal(map[string]string{"corrId": id, "cmd": cmd})
	if err != nil {
		return nil, err
	}
	c.write.Lock()
	err = writeFrame(c.conn, body, true)
	c.write.Unlock()
	if err != nil {
		return nil, err
	}
	select {
	case raw := <-ch:
		return raw, nil
	case <-c.exited:
		return nil, errors.New("simplex-chat stopped")
	case <-time.After(90 * time.Second):
		c.mu.Lock()
		delete(c.wait, id)
		c.mu.Unlock()
		return nil, errors.New("simplex-chat did not answer")
	}
}

func (c *live) read() {
	defer c.finish()
	for {
		payload, err := readFrame(c.br)
		if err != nil {
			return
		}
		var msg struct {
			Corr json.RawMessage `json:"corrId"`
			Resp json.RawMessage `json:"resp"`
		}
		if json.Unmarshal(payload, &msg) != nil || len(msg.Resp) == 0 {
			continue
		}
		id := corrString(msg.Corr)
		c.mu.Lock()
		ch := c.wait[id]
		if ch != nil {
			delete(c.wait, id)
		}
		c.mu.Unlock()
		if ch != nil {
			ch <- append([]byte(nil), msg.Resp...)
			continue
		}
		// shortcut: more than 256 events queued while a batch is saving stalls the next send.
		select {
		case c.events <- append([]byte(nil), msg.Resp...):
		case <-c.exited:
			return
		}
	}
}

func corrString(raw json.RawMessage) string {
	if len(raw) == 0 || string(raw) == "null" {
		return ""
	}
	var s string
	if json.Unmarshal(raw, &s) == nil {
		return s
	}
	return ""
}

func chatArgs(dir, port string) []string {
	return []string{
		"--database", filepath.Join(dir, "chat"),
		"--chat-server-port", port,
		"--mute",
		"--yes-migrate",
		"--disable-backup",
		"--temp-folder", dir,
		"--files-folder", dir,
		"--user-display-name", "still",
	}
}

func freePort() (string, error) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return "", err
	}
	port := ln.Addr().(*net.TCPAddr).Port
	ln.Close()
	return fmt.Sprint(port), nil
}

// newSecret is 32 random bytes, as hex.
func newSecret() (string, error) {
	raw := make([]byte, 32)
	if _, err := rand.Read(raw); err != nil {
		return "", err
	}
	return hex.EncodeToString(raw), nil
}

// plain says whether a database of simplex-chat is there without encryption.
func plain(dir string) bool {
	for _, name := range []string{"chat_chat.db", "chat_agent.db"} {
		file, err := os.Open(filepath.Join(dir, name))
		if err != nil {
			continue
		}
		head := make([]byte, 16)
		_, err = io.ReadFull(file, head)
		file.Close()
		if err == nil && bytes.Equal(head, []byte("SQLite format 3\x00")) {
			return true
		}
	}
	return false
}

// locked refuses a simplex-chat that ignores the password or the key, such as one built without
// scripts/simplex-chat.patch. Any program, and any web page, could use its socket.
func locked(port, dir string) error {
	conn, _, err := dialWS(port, "")
	if err == nil {
		conn.Close()
		return errOpen
	}
	if !errors.Is(err, errRefused) {
		return err
	}
	if plain(dir) {
		return errOpen
	}
	return nil
}

func command(port, corr, cmd string) (string, error) {
	conn, br, err := dialWS(port, "")
	if err != nil {
		return "", err
	}
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(8 * time.Second))
	body, err := json.Marshal(map[string]string{"corrId": corr, "cmd": cmd})
	if err != nil {
		return "", err
	}
	if err = writeFrame(conn, body, true); err != nil {
		return "", err
	}
	for {
		payload, err := readFrame(br)
		if err != nil {
			return "", err
		}
		var msg struct {
			Corr *string `json:"corrId"`
			Resp struct {
				Type string `json:"type"`
			} `json:"resp"`
		}
		if json.Unmarshal(payload, &msg) != nil || msg.Resp.Type == "" || msg.Corr == nil || *msg.Corr != corr {
			continue
		}
		return msg.Resp.Type, nil
	}
}

// dialWS connects with the password as the path. Its first bytes are the only place it is sent.
func dialWS(port, password string) (net.Conn, *bufio.Reader, error) {
	conn, err := net.DialTimeout("tcp", "127.0.0.1:"+port, 2*time.Second)
	if err != nil {
		return nil, nil, err
	}
	fail := func(err error) (net.Conn, *bufio.Reader, error) {
		conn.Close()
		return nil, nil, err
	}
	if err = conn.SetDeadline(time.Now().Add(8 * time.Second)); err != nil {
		return fail(err)
	}
	key := make([]byte, 16)
	if _, err = rand.Read(key); err != nil {
		return fail(err)
	}
	req := fmt.Sprintf("GET /%s HTTP/1.1\r\nHost: 127.0.0.1:%s\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: %s\r\nSec-WebSocket-Version: 13\r\n\r\n", password, port, base64.StdEncoding.EncodeToString(key))
	if _, err = conn.Write([]byte(req)); err != nil {
		return fail(err)
	}
	br := bufio.NewReader(conn)
	status, err := br.ReadString('\n')
	if err != nil {
		return fail(err)
	}
	if !strings.Contains(status, " 101 ") {
		return fail(fmt.Errorf("%w: %s", errRefused, strings.TrimSpace(status)))
	}
	for {
		line, err := br.ReadString('\n')
		if err != nil {
			return fail(err)
		}
		if line == "\r\n" {
			break
		}
	}
	if err = conn.SetDeadline(time.Time{}); err != nil {
		return fail(err)
	}
	return conn, br, nil
}

func writeFrame(w io.Writer, payload []byte, mask bool) error {
	if len(payload) > 1<<20 {
		return errors.New("frame too big")
	}
	header := []byte{0x81}
	n := len(payload)
	bit := byte(0)
	var key []byte
	if mask {
		bit = 0x80
		key = make([]byte, 4)
		if _, err := rand.Read(key); err != nil {
			return err
		}
	}
	if n < 126 {
		header = append(header, byte(n)|bit)
	} else if n <= 65535 {
		header = append(header, 126|bit, byte(n>>8), byte(n))
	} else {
		var ext [8]byte
		binary.BigEndian.PutUint64(ext[:], uint64(n))
		header = append(header, 127|bit)
		header = append(header, ext[:]...)
	}
	out := append([]byte{}, header...)
	if mask {
		out = append(out, key...)
		masked := make([]byte, n)
		for i := range payload {
			masked[i] = payload[i] ^ key[i%4]
		}
		payload = masked
	}
	_, err := w.Write(append(out, payload...))
	return err
}

func readFrame(r *bufio.Reader) ([]byte, error) {
	b0, err := r.ReadByte()
	if err != nil {
		return nil, err
	}
	b1, err := r.ReadByte()
	if err != nil {
		return nil, err
	}
	if b0&0x0f == 0x8 {
		return nil, errors.New("socket closed")
	}
	ln := int(b1 & 0x7f)
	if ln == 126 {
		ext := make([]byte, 2)
		if _, err = io.ReadFull(r, ext); err != nil {
			return nil, err
		}
		ln = int(ext[0])<<8 | int(ext[1])
	} else if ln == 127 {
		ext := make([]byte, 8)
		if _, err = io.ReadFull(r, ext); err != nil {
			return nil, err
		}
		n := binary.BigEndian.Uint64(ext)
		if n > 1<<20 {
			return nil, errors.New("frame too big")
		}
		ln = int(n)
	}
	if ln > 1<<20 {
		return nil, errors.New("frame too big")
	}
	var key []byte
	if b1&0x80 != 0 {
		key = make([]byte, 4)
		if _, err = io.ReadFull(r, key); err != nil {
			return nil, err
		}
	}
	buf := make([]byte, ln)
	if _, err = io.ReadFull(r, buf); err != nil {
		return nil, err
	}
	for i := range key {
		for j := i; j < len(buf); j += 4 {
			buf[j] ^= key[i]
		}
	}
	if op := b0 & 0x0f; op == 0x9 || op == 0xA {
		return readFrame(r)
	}
	return buf, nil
}
