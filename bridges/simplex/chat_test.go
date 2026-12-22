package main

import (
	"bufio"
	"encoding/json"
	"errors"
	"io"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
)

var testKey = strings.Repeat("ab", 32)

// The test program stands in for simplex-chat when it is started like one. The name of its folder
// says how it behaves.
func TestMain(m *testing.M) {
	for i, arg := range os.Args {
		if arg == "--chat-server-port" {
			pretend(os.Args[i+1])
			return
		}
	}
	os.Exit(m.Run())
}

func pretend(port string) {
	dir, _ := os.Getwd()
	kind := filepath.Base(dir)
	in := bufio.NewReader(os.Stdin)
	key, _ := in.ReadString('\n')
	password, _ := in.ReadString('\n')
	key, password = strings.TrimSpace(key), strings.TrimSpace(password)
	if key != testKey || len(password) != 64 || strings.Contains(strings.Join(os.Args, " "), key) || strings.Contains(strings.Join(os.Environ(), " "), password) {
		os.Exit(3)
	}
	os.Stdout.WriteString("received command 1 : a secret message\n")
	head := "not a plain database"
	if kind == "nokey" {
		head = "SQLite format 3\x00 and more"
	}
	if os.WriteFile("chat_chat.db", []byte(head), 0o600) != nil {
		os.Exit(4)
	}
	ln, err := net.Listen("tcp", "127.0.0.1:"+port)
	if err != nil {
		os.Exit(5)
	}
	for {
		conn, err := ln.Accept()
		if err != nil {
			return
		}
		go func() {
			defer conn.Close()
			br := bufio.NewReader(conn)
			first, _ := br.ReadString('\n')
			for {
				if line, err := br.ReadString('\n'); err != nil || line == "\r\n" {
					break
				}
			}
			if kind != "nolock" && first != "GET /"+password+" HTTP/1.1\r\n" {
				io.WriteString(conn, "HTTP/1.1 400 Bad Request\r\n\r\nwrong password")
				return
			}
			io.WriteString(conn, "HTTP/1.1 101 Switching Protocols\r\n\r\n")
			for {
				payload, err := readFrame(br)
				if err != nil {
					return
				}
				var req struct {
					Corr string `json:"corrId"`
				}
				_ = json.Unmarshal(payload, &req)
				msg, _ := json.Marshal(map[string]any{"corrId": req.Corr, "resp": map[string]string{"type": "activeUser"}})
				_ = writeFrame(conn, msg, false)
			}
		}()
	}
}

func TestOnlyALockedChatIsUsed(t *testing.T) {
	bin, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	for kind, want := range map[string]error{"good": nil, "nolock": errOpen, "nokey": errOpen} {
		dir := filepath.Join(t.TempDir(), kind)
		if err := os.MkdirAll(dir, 0o700); err != nil {
			t.Fatal(err)
		}
		// What an older build left behind.
		if err := os.WriteFile(filepath.Join(dir, "chat.log"), []byte("received command"), 0o600); err != nil {
			t.Fatal(err)
		}
		typ, err := Talk(bin, dir, testKey)
		if !errors.Is(err, want) || (want == nil && typ != "activeUser") {
			t.Fatal(kind, typ, err)
		}
		if _, err := os.Stat(filepath.Join(dir, "chat.log")); !errors.Is(err, os.ErrNotExist) {
			t.Fatal(kind, "what it prints was kept")
		}
	}
}

func TestAPlainDatabaseIsNotOpened(t *testing.T) {
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "chat_agent.db"), []byte("SQLite format 3\x00 and more"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := Talk("/nothing/here", dir, testKey); !errors.Is(err, errPlain) {
		t.Fatal(err)
	}
	forget(dir)
	if plain(dir) {
		t.Fatal("unlinking leaves the database")
	}
}

func TestFlagsLeaveReceiptsAlone(t *testing.T) {
	joined := strings.Join(chatArgs("/tmp/d", "9"), " ")
	for _, banned := range []string{"mark-read", "reactions"} {
		if strings.Contains(joined, banned) {
			t.Fatal(joined)
		}
	}
	if !strings.Contains(joined, "--mute") || !strings.Contains(joined, "--database "+filepath.Join("/tmp/d", "chat")) {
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
	bin, err := filepath.Abs(filepath.Join("..", "..", "client", "target", "simplex", "bin", "simplex-chat"+suffix))
	if err != nil {
		t.Fatal(err)
	}
	if _, err = os.Stat(bin); err != nil {
		t.Fatal("run scripts/build-simplex.sh")
	}
	dir := t.TempDir()
	typ, err := Talk(bin, dir, testKey)
	if err != nil {
		t.Fatal(err)
	}
	if typ != "activeUser" {
		t.Fatal(typ)
	}
	// The real program made these, with the real key.
	for _, name := range []string{"chat_chat.db", "chat_agent.db"} {
		if _, err := os.Stat(filepath.Join(dir, name)); err != nil {
			t.Fatal(err)
		}
	}
	if plain(dir) {
		t.Fatal("simplex-chat's files are not encrypted")
	}
	if _, err := Talk(bin, dir, testKey); err != nil {
		t.Fatal("the same key opens them again", err)
	}
	if _, err := Talk(bin, dir, strings.Repeat("cd", 32)); err == nil {
		t.Fatal("another key opened them")
	}
}
