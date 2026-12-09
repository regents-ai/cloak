// cloak-handoff exposes reviewed chats and explicitly shared screenshot collections.
// Administrative operations use the parent app's private stdin/stdout pipes; none is an HTTP route.
package main

import (
	"bufio"
	"context"
	"crypto/tls"
	"encoding/base64"
	"encoding/json"
	"errors"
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
	override := strings.TrimSpace(os.Getenv("CLOAK_HANDOFF_BIND"))
	tailscaleOnly := os.Getenv("CLOAK_HANDOFF_TAILSCALE_ONLY") == "1" || os.Getenv("CLOAK_HANDOFF_TAILSCALE_PERSIST") == "1"
	var tlsCfg *tls.Config
	var tlsPin string
	if os.Getenv("CLOAK_HANDOFF_INSECURE_HTTP") != "1" {
		tlsCfg, tlsPin, err = loadOrCreateTLSConfig(os.Args[1], os.Getenv("CLOAK_HANDOFF_TLS_CERT"), os.Getenv("CLOAK_HANDOFF_TLS_KEY"))
		if err != nil {
			fail("invalid handoff TLS configuration")
			return
		}
	}
	s := newServer(store, name)
	s.tlsSPKIPin = tlsPin
	wrap := func(l net.Listener) net.Listener {
		if tlsCfg != nil {
			return tls.NewListener(l, tlsCfg)
		}
		return l
	}
	bindHost, watchTS := listenHost, false
	if override == "127.0.0.1" || override == "0.0.0.0" {
		bindHost = override
	} else if tailscaleOnly {
		initCtx, cancel := context.WithTimeout(context.Background(), 1500*time.Millisecond)
		origin, tsIP, tsErr := ResolveTailscaleOrigin(initCtx, store.data.TailscaleOrigin, nil, 250*time.Millisecond)
		cancel()
		if tsErr == nil && tsIP != "" {
			bindHost = tsIP
			_ = s.persistTailscaleOrigin(origin)
		} else {
			bindHost, watchTS = "127.0.0.1", true // never fall back to 0.0.0.0 while waiting for Tailscale
		}
	}
	ln, err := net.Listen("tcp", net.JoinHostPort(bindHost, listenPort))
	if err != nil {
		fail("could not open local handoff port")
		return
	}
	httpd := &http.Server{Handler: s, TLSConfig: tlsCfg, ReadHeaderTimeout: 3 * time.Second, ReadTimeout: 12 * time.Second, WriteTimeout: 90 * time.Second, IdleTimeout: 30 * time.Second, MaxHeaderBytes: 8192}
	go httpd.Serve(wrap(ln))
	defer httpd.Close()
	if watchTS {
		watchCtx, watchCancel := context.WithCancel(context.Background())
		defer watchCancel()
		go serveTailscaleWithBackoff(
			watchCtx,
			store.data.TailscaleOrigin,
			nil,
			s.persistTailscaleOrigin,
			func(tsIP string) (net.Listener, error) {
				return net.Listen("tcp", net.JoinHostPort(tsIP, listenPort))
			},
			func(tsLn net.Listener) error {
				return httpd.Serve(wrap(tsLn))
			},
			2*time.Second,
			30*time.Second,
		)
	}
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

func serveTailscaleWithBackoff(
	ctx context.Context,
	savedOrigin string,
	probe TailscaleProbe,
	persist func(string) error,
	listen func(string) (net.Listener, error),
	serve func(net.Listener) error,
	initialBackoff, maxBackoff time.Duration,
) {
	if initialBackoff <= 0 {
		initialBackoff = time.Second
	}
	if maxBackoff < initialBackoff {
		maxBackoff = 30 * time.Second
	}
	backoff := initialBackoff
	for ctx.Err() == nil {
		origin, tsIP, tsErr := ResolveTailscaleOrigin(ctx, savedOrigin, probe, backoff)
		if tsErr != nil || tsIP == "" {
			return
		}
		if persist != nil {
			_ = persist(origin)
		}
		tsLn, lErr := listen(tsIP)
		if lErr == nil {
			backoff = initialBackoff
			err := serve(tsLn)
			if ctx.Err() != nil || errors.Is(err, http.ErrServerClosed) {
				return
			}
		}
		timer := time.NewTimer(backoff)
		select {
		case <-ctx.Done():
			timer.Stop()
			return
		case <-timer.C:
		}
		backoff = min(backoff*2, maxBackoff)
	}
}
