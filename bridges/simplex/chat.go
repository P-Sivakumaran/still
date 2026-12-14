package main

import (
	"bufio"
	"crypto/rand"
	"encoding/base64"
	"encoding/binary"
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
)

// Talk starts simplex-chat and checks that /user comes back on its localhost socket.
// The server does not listen until a profile exists, or it waits on stdin for a name.
func Talk(bin, dir string) (string, error) {
	chat, err := openChat(bin, dir)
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
	log    *os.File
	conn   net.Conn
	br     *bufio.Reader
	mu     sync.Mutex
	write  sync.Mutex
	n      int
	wait   map[string]chan []byte
	events chan []byte
	stop   sync.Once
}

func openChat(bin, dir string) (*live, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	port, err := freePort()
	if err != nil {
		return nil, err
	}
	logFile, err := os.Create(filepath.Join(dir, "chat.log"))
	if err != nil {
		return nil, err
	}
	cmd := exec.Command(bin, chatArgs(dir, port)...)
	cmd.Dir = dir
	cmd.Env = []string{"HOME=" + dir, "TMPDIR=" + dir}
	stdin := empty()
	cmd.Stdin = stdin
	cmd.Stdout = logFile
	cmd.Stderr = logFile
	if err = cmd.Start(); err != nil {
		logFile.Close()
		return nil, err
	}
	if stdin != nil {
		stdin.Close()
	}
	chat := &live{
		cmd:    cmd,
		exited: make(chan struct{}),
		log:    logFile,
		wait:   map[string]chan []byte{},
		events: make(chan []byte, 256),
	}
	go func() {
		_ = cmd.Wait()
		close(chat.exited)
	}()
	deadline := time.Now().Add(45 * time.Second)
	var last error
	for time.Now().Before(deadline) {
		select {
		case <-chat.exited:
			chat.Close()
			return nil, errors.New("simplex-chat stopped before it answered")
		default:
		}
		conn, br, err := dialWS(port)
		if err == nil {
			chat.conn = conn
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
	if c.log != nil {
		_ = c.log.Close()
		c.log = nil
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

func empty() *os.File {
	f, err := os.Open(os.DevNull)
	if err != nil {
		return nil
	}
	return f
}

func command(port, corr, cmd string) (string, error) {
	conn, br, err := dialWS(port)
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

func dialWS(port string) (net.Conn, *bufio.Reader, error) {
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
	req := fmt.Sprintf("GET / HTTP/1.1\r\nHost: 127.0.0.1:%s\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: %s\r\nSec-WebSocket-Version: 13\r\n\r\n", port, base64.StdEncoding.EncodeToString(key))
	if _, err = conn.Write([]byte(req)); err != nil {
		return fail(err)
	}
	br := bufio.NewReader(conn)
	status, err := br.ReadString('\n')
	if err != nil {
		return fail(err)
	}
	if !strings.Contains(status, " 101 ") {
		return fail(fmt.Errorf("websocket: %s", strings.TrimSpace(status)))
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
