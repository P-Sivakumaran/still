package main

import (
	"bufio"
	"encoding/json"
	"io"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
)

func TestFlagsLeaveReceiptsAlone(t *testing.T) {
	joined := strings.Join(chatArgs("/tmp/d", "9"), " ")
	for _, banned := range []string{"mark-read", "reactions"} {
		if strings.Contains(joined, banned) {
			t.Fatal(joined)
		}
	}
	if !strings.Contains(joined, "--mute") || !strings.Contains(joined, "--database /tmp/d/chat") {
		t.Fatal(joined)
	}
}

func TestCommandRoundTrip(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	port := ln.Addr().(*net.TCPAddr).Port
	go func() {
		conn, err := ln.Accept()
		if err != nil {
			return
		}
		defer conn.Close()
		br := bufio.NewReader(conn)
		for {
			line, err := br.ReadString('\n')
			if err != nil || line == "\r\n" {
				break
			}
		}
		_, _ = io.WriteString(conn, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
		payload, err := readFrame(br)
		if err != nil {
			return
		}
		var req struct {
			Corr string `json:"corrId"`
		}
		if json.Unmarshal(payload, &req) != nil || req.Corr == "" {
			return
		}
		msg, _ := json.Marshal(map[string]any{"corrId": req.Corr, "resp": map[string]string{"type": "activeUser"}})
		_ = writeFrame(conn, msg, false)
	}()
	typ, err := command(strconv.Itoa(port), "7", "/user")
	if err != nil || typ != "activeUser" {
		t.Fatal(typ, err)
	}
}

func TestLiveChatAnswers(t *testing.T) {
	bin, err := filepath.Abs(filepath.Join("..", "..", "client", "target", "simplex", "bin", "simplex-chat"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err = os.Stat(bin); err != nil {
		t.Fatal("run scripts/build-simplex.sh")
	}
	dir := t.TempDir()
	typ, err := Talk(bin, dir)
	if err != nil {
		tail, _ := os.ReadFile(filepath.Join(dir, "chat.log"))
		if len(tail) > 800 {
			tail = tail[len(tail)-800:]
		}
		t.Fatalf("%v\n%s", err, tail)
	}
	if typ != "activeUser" {
		t.Fatal(typ)
	}
}
