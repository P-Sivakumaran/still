package main

import (
	"bufio"
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"
)

// Talk starts simplex-chat and checks that one command comes back on its localhost socket.
// The server does not listen until a profile exists, or it waits on stdin for a name.
func Talk(bin, dir string) (string, error) {
	port, err := freePort()
	if err != nil {
		return "", err
	}
	logPath := filepath.Join(dir, "chat.log")
	logFile, err := os.Create(logPath)
	if err != nil {
		return "", err
	}
	defer logFile.Close()
	cmd := exec.Command(bin, chatArgs(dir, port)...)
	cmd.Dir = dir
	cmd.Env = []string{"HOME=" + dir, "TMPDIR=" + dir}
	stdin := empty()
	cmd.Stdin = stdin
	cmd.Stdout = logFile
	cmd.Stderr = logFile
	if err = cmd.Start(); err != nil {
		return "", err
	}
	if stdin != nil {
		stdin.Close()
	}
	exited := make(chan struct{})
	go func() {
		_ = cmd.Wait()
		close(exited)
	}()
	defer func() {
		if cmd.Process != nil {
			_ = cmd.Process.Kill()
		}
		<-exited
	}()
	deadline := time.Now().Add(45 * time.Second)
	var last error
	for time.Now().Before(deadline) {
		select {
		case <-exited:
			return "", fmt.Errorf("simplex-chat stopped before it answered")
		default:
		}
		typ, err := command(port, "1", "/user")
		if err == nil {
			return typ, nil
		}
		last = err
		time.Sleep(200 * time.Millisecond)
	}
	return "", fmt.Errorf("simplex-chat did not answer: %v", last)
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
	conn, err := net.DialTimeout("tcp", "127.0.0.1:"+port, 2*time.Second)
	if err != nil {
		return "", err
	}
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(8 * time.Second))
	key := make([]byte, 16)
	if _, err = rand.Read(key); err != nil {
		return "", err
	}
	req := fmt.Sprintf("GET / HTTP/1.1\r\nHost: 127.0.0.1:%s\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: %s\r\nSec-WebSocket-Version: 13\r\n\r\n", port, base64.StdEncoding.EncodeToString(key))
	if _, err = conn.Write([]byte(req)); err != nil {
		return "", err
	}
	br := bufio.NewReader(conn)
	status, err := br.ReadString('\n')
	if err != nil {
		return "", err
	}
	if !strings.Contains(status, " 101 ") {
		return "", fmt.Errorf("websocket: %s", strings.TrimSpace(status))
	}
	for {
		line, err := br.ReadString('\n')
		if err != nil {
			return "", err
		}
		if line == "\r\n" {
			break
		}
	}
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

func writeFrame(w io.Writer, payload []byte, mask bool) error {
	if len(payload) > 65535 {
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
	} else {
		header = append(header, 126|bit, byte(n>>8), byte(n))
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
		return nil, errors.New("frame too big")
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
