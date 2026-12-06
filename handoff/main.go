// cloak-handoff exposes reviewed chats and explicitly shared screenshot collections.
// Administrative operations use
// the parent app's private stdin/stdout pipes; none is an HTTP route.
package main

import (
	"bufio"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"os"
	"strings"
	"time"
)

// The synthetic qualification build overrides only this loopback port at link time.
var listenPort = "17654"

func main() {
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "expected storage file and desktop name")
		os.Exit(2)
	}
	lines := bufio.NewScanner(os.Stdin)
	lines.Buffer(make([]byte, 64*1024), 2*maxBody)
	out := json.NewEncoder(os.Stdout)
	fail := func(msg string) { _ = out.Encode(map[string]string{"error": msg}) }
	var init command
	if !lines.Scan() || strict(strings.NewReader(lines.Text()), &init) != nil || init.Command != "open" {
		fail("expected initial storage key")
		return
	}
	key, err := base64.StdEncoding.DecodeString(init.Key)
	if err != nil {
		fail("invalid storage key")
		return
	}
	store, err := openStorage(os.Args[1], key)
	if err != nil {
		fail("could not open encrypted handoff data")
		return
	}
	name := os.Args[2]
	if !validName(name) {
		name = "Cloak"
	}
	ln, err := net.Listen("tcp4", "127.0.0.1:"+listenPort)
	if err != nil {
		fail("could not open local handoff port")
		return
	}
	s := &server{service: &service{store: store, desktop: name}, screens: screenshotBroker{epoch: token()}}
	httpd := &http.Server{Handler: s, ReadHeaderTimeout: 3 * time.Second, ReadTimeout: 12 * time.Second, WriteTimeout: 12 * time.Second, IdleTimeout: 30 * time.Second, MaxHeaderBytes: 8192}
	go httpd.Serve(ln)
	defer httpd.Close()
	_ = out.Encode(struct{}{})
	for lines.Scan() {
		var c command
		if e := strict(strings.NewReader(lines.Text()), &c); e != nil {
			fail("invalid desktop command")
			continue
		}
		res, e := s.control(c)
		if e != nil {
			fail(e.Error())
		} else {
			_ = out.Encode(res)
		}
	}
}
