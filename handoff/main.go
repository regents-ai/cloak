// cloak-handoff exposes reviewed chats and explicitly shared screenshot collections.
// Administrative operations use the parent app's private stdin/stdout pipes; none is an HTTP route.
package main

import (
	"bufio"
	"crypto/tls"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"os"
	"strings"
	"time"
)

// The synthetic qualification build overrides only this port at link time.
var listenPort = "17654"
var listenHost = "0.0.0.0"

func newServer(store *storage, desktop string) *server {
	return &server{
		service:   &service{store: store, desktop: desktop},
		screens:   callBroker[screenRequest, screenResponse]{epoch: token()},
		companion: callBroker[companionRequest, companionResponse]{epoch: token()},
	}
}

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
	bindHost := listenHost
	if override := strings.TrimSpace(os.Getenv("CLOAK_HANDOFF_BIND")); override == "127.0.0.1" || override == "0.0.0.0" {
		bindHost = override
	}
	ln, err := net.Listen("tcp4", bindHost+":"+listenPort)
	if err != nil {
		fail("could not open local handoff port")
		return
	}
	tlsCfg, tlsPin, err := loadOptionalTLSConfig(os.Getenv("CLOAK_HANDOFF_TLS_CERT"), os.Getenv("CLOAK_HANDOFF_TLS_KEY"))
	if err != nil {
		fail("invalid handoff TLS configuration")
		return
	}
	if tlsCfg != nil {
		ln = tls.NewListener(ln, tlsCfg)
	}
	s := newServer(store, name)
	s.tlsSPKIPin = tlsPin
	httpd := &http.Server{Handler: s, TLSConfig: tlsCfg, ReadHeaderTimeout: 3 * time.Second, ReadTimeout: 12 * time.Second, WriteTimeout: 90 * time.Second, IdleTimeout: 30 * time.Second, MaxHeaderBytes: 8192}
	go httpd.Serve(ln)
	defer httpd.Close()
	_ = out.Encode(struct{}{})
	for lines.Scan() {
		var c command
		if strict(strings.NewReader(lines.Text()), &c) != nil {
			fail("invalid desktop command")
			continue
		}
		if res, e := s.control(c); e != nil {
			fail(e.Error())
		} else {
			_ = out.Encode(res)
		}
	}
}
