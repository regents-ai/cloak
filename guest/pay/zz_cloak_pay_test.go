//go:debug x509usefallbackroots=1

// Offline tests for cloak-pay run in Linux container via guest/pay/check.sh.
package main

import (
	"bytes"
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"log"
	"maps"
	"math/big"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"sort"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"

	"github.com/ethereum/go-ethereum/crypto"
	"github.com/ethereum/zkapi/zkapi-clientd/internal/config"
	"github.com/ethereum/zkapi/zkapi-clientd/internal/relay"
	"github.com/ethereum/zkapi/zkapi-clientd/internal/zkapi"
)

const (
	standInModel      = "stand-in/model"
	standInAnswer     = `{"id":"stand-in","object":"chat.completion","created":0,"model":"stand-in/model","choices":[{"index":0,"message":{"role":"assistant","content":"A canned answer."},"finish_reason":"stop"}]}`
	standInFirstBlock = 23_000_000
	standInPaused     = "0x5c975abb"
)

var (
	standInNotes      = "0x" + hex.EncodeToString(crypto.Keccak256([]byte("notes(uint32)"))[:4])
	standInNoteStates = []string{"uninitialized", "active", "pending_withdrawal", "closed"}
	trustOnce         sync.Once
	trustLeaf         tls.Certificate
	trustErr          error
)

func must[T any](t *testing.T, v T, err error) T {
	t.Helper()
	if err != nil {
		t.Fatal(err)
	}
	return v
}

func testCtx(t *testing.T) context.Context {
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	return ctx
}

type standInDeployment struct {
	ID       string `json:"deployment_id"`
	ChainID  uint64 `json:"chain_id"`
	Contract string `json:"contract_address"`
	Asset    string `json:"billing_asset"`
	Unit     string `json:"billing_unit"`
	Wei      string `json:"native_asset_wei_per_unit"`
	RPC      string `json:"rpc_url"`
	Proof    struct {
		Circuit string `json:"circuit_id"`
	} `json:"proof_setup"`
	Privacy struct {
		IssuerURL string `json:"issuer_url"`
	} `json:"privacy_mode"`
}

func pinnedMainnet(t *testing.T) (d standInDeployment) {
	raw := must(t, os.ReadFile("../../internal/zkapi/deployments/mainnet.json"))
	if err := json.Unmarshal(raw, &d); err != nil {
		t.Fatal(err)
	}
	return d
}

func hostOf(t *testing.T, raw string) string { return must(t, url.Parse(raw)).Hostname() }

type torSeen struct {
	methods     []byte
	user        string
	destination string
}

type standInTor struct {
	listener net.Listener
	rpc      string
	tls      chan net.Conn
	mu       sync.Mutex
	answered map[string]bool
	chain    *standInChain
	seen     []torSeen
	keys     []string
	bodies   []string
}

type chanListener struct {
	conns  chan net.Conn
	closed chan struct{}
	addr   net.Addr
}

func (l chanListener) Accept() (net.Conn, error) {
	select {
	case conn := <-l.conns:
		return conn, nil
	case <-l.closed:
		return nil, net.ErrClosed
	}
}
func (l chanListener) Close() error   { close(l.closed); return nil }
func (l chanListener) Addr() net.Addr { return l.addr }

func standInCertificate(t *testing.T, hosts ...string) tls.Certificate {
	trustOnce.Do(func() {
		var authority *x509.Certificate
		if authority, trustLeaf, trustErr = testCertificates(hosts...); trustErr == nil {
			pool := x509.NewCertPool()
			pool.AddCert(authority)
			x509.SetFallbackRoots(pool)
		}
	})
	if trustErr != nil {
		t.Fatal(trustErr)
	}
	return trustLeaf
}

func startTor(t *testing.T, issuer, inference, rpc string) *standInTor {
	leaf := standInCertificate(t, issuer, inference, rpc)
	listener := must(t, net.Listen("tcp", "127.0.0.1:0"))
	s := &standInTor{
		listener: listener, rpc: net.JoinHostPort(rpc, "443"), tls: make(chan net.Conn),
		answered: map[string]bool{net.JoinHostPort(issuer, "443"): true, net.JoinHostPort(inference, "443"): true},
	}
	mux := http.NewServeMux()
	mux.HandleFunc("GET "+issuer+"/chat/model-tickets", func(w http.ResponseWriter, r *http.Request) { fmt.Fprintf(w, `{%q: 1}`, standInModel) })
	mux.HandleFunc("GET "+issuer+"/chat/pinned-models", func(w http.ResponseWriter, r *http.Request) { fmt.Fprint(w, `{"disabled_models": []}`) })
	mux.HandleFunc("POST "+inference+"/api/v1/chat/completions", func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		s.mu.Lock()
		s.keys, s.bodies = append(s.keys, r.Header.Get("Authorization")), append(s.bodies, string(body))
		s.mu.Unlock()
		w.Header().Set("Content-Type", "application/json")
		fmt.Fprint(w, standInAnswer)
	})
	mux.HandleFunc("POST "+rpc+"/", func(w http.ResponseWriter, r *http.Request) {
		s.mu.Lock()
		chain := s.chain
		s.mu.Unlock()
		chain.serve(w, r)
	})
	srv := &http.Server{Handler: mux, ErrorLog: log.New(io.Discard, "", 0)}
	go func() {
		_ = srv.Serve(tls.NewListener(chanListener{s.tls, make(chan struct{}), listener.Addr()}, &tls.Config{Certificates: []tls.Certificate{leaf}}))
	}()
	go func() {
		for {
			conn, err := listener.Accept()
			if err != nil {
				return
			}
			go s.handle(conn)
		}
	}()
	t.Cleanup(func() { listener.Close(); srv.Close() })
	return s
}

func (s *standInTor) handle(conn net.Conn) {
	var seen torSeen
	read := func(n int) []byte {
		b := make([]byte, n)
		if _, err := io.ReadFull(conn, b); err != nil {
			panic(err)
		}
		return b
	}
	defer func() {
		if recover() != nil {
			conn.Close()
		}
	}()
	seen.methods = read(int(read(2)[1]))
	if !slices.Contains(seen.methods, 2) {
		s.note(seen)
		conn.Write([]byte{5, 0xff})
		conn.Close()
		return
	}
	conn.Write([]byte{5, 2})
	read(1)
	seen.user = string(read(int(read(1)[0])))
	read(int(read(1)[0]))
	conn.Write([]byte{1, 0})
	var host string
	switch read(4)[3] {
	case 1:
		host = net.IP(read(4)).String()
	case 3:
		host = string(read(int(read(1)[0])))
	case 4:
		host = net.IP(read(16)).String()
	}
	seen.destination = net.JoinHostPort(host, strconv.Itoa(int(binary.BigEndian.Uint16(read(2)))))
	s.note(seen)
	s.mu.Lock()
	served := s.answered[seen.destination]
	s.mu.Unlock()
	if !served {
		conn.Write([]byte{5, 1, 0, 1, 0, 0, 0, 0, 0, 0})
		conn.Close()
		return
	}
	conn.Write([]byte{5, 0, 0, 1, 0, 0, 0, 0, 0, 0})
	s.tls <- conn
}

func (s *standInTor) note(seen torSeen) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.seen = append(s.seen, seen)
}
func (s *standInTor) connections() []torSeen {
	s.mu.Lock()
	defer s.mu.Unlock()
	return slices.Clone(s.seen)
}
func (s *standInTor) inferred() []string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return slices.Clone(s.keys)
}
func (s *standInTor) serveChain() *standInChain {
	chain := &standInChain{head: standInFirstBlock}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.chain, s.answered[s.rpc] = chain, true
	return chain
}

type standInChain struct {
	mu             sync.Mutex
	head           uint64
	fail           string
	calls          []chainCall
	liveFees       bool
	pendingBalance *big.Int
}

type chainCall struct{ read, block, of string }

func chainAt(block uint64, note bool) zkapi.ChainView {
	view := zkapi.ChainView{
		Block: block, Time: 1_794_000_000 + 12*(block-standInFirstBlock),
		Paused: block%2 == 1, BalanceWei: strconv.FormatUint(block*1_000_000_007, 10),
	}
	if note {
		view.Note = &zkapi.ChainNote{Status: standInNoteStates[block%4], ExpiryTs: 1_795_000_000 + block}
	}
	return view
}

func standInWord(n uint64) string { return fmt.Sprintf("%064x", n) }

func (c *standInChain) serve(w http.ResponseWriter, r *http.Request) {
	var call struct {
		Method string            `json:"method"`
		Params []json.RawMessage `json:"params"`
	}
	if json.NewDecoder(r.Body).Decode(&call) != nil {
		http.Error(w, "{}", http.StatusBadRequest)
		return
	}
	param := func(i int) (v string) {
		if i < len(call.Params) {
			_ = json.Unmarshal(call.Params[i], &v)
		}
		return v
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	head := c.head
	c.head++
	seen := chainCall{read: call.Method}
	at := func(i int) uint64 {
		seen.block = param(i)
		if seen.block == "latest" {
			return head
		}
		block, _ := strconv.ParseUint(strings.TrimPrefix(seen.block, "0x"), 16, 64)
		return block
	}
	var result any
	switch call.Method {
	case "eth_chainId":
		result = "0x1"
	case "eth_getBlockByNumber":
		block := at(0)
		resp := map[string]string{
			"number":    "0x" + strconv.FormatUint(block, 16),
			"timestamp": "0x" + strconv.FormatUint(chainAt(block, false).Time, 16),
		}
		if c.liveFees {
			resp["timestamp"] = "0x" + strconv.FormatUint(uint64(time.Now().Unix()), 16)
			resp["baseFeePerGas"] = "0x3b9aca00" // 1 gwei
		}
		result = resp
	case "eth_feeHistory":
		if c.liveFees {
			oldest := at(1) - 19
			baseFees, gasUsed, rewards := make([]string, 21), make([]float64, 20), make([][]string, 20)
			for i := range baseFees {
				baseFees[i] = "0x3b9aca00"
			}
			for i := range gasUsed {
				gasUsed[i], rewards[i] = 0.5, []string{"0x3b9aca00"}
			}
			result = map[string]any{"oldestBlock": "0x" + strconv.FormatUint(oldest, 16), "baseFeePerGas": baseFees, "gasUsedRatio": gasUsed, "reward": rewards}
		}
	case "eth_getBalance":
		seen.of = param(0)
		if c.liveFees && param(1) == "pending" && c.pendingBalance != nil {
			seen.block, result = "pending", "0x"+c.pendingBalance.Text(16)
		} else {
			balance, _ := new(big.Int).SetString(chainAt(at(1), false).BalanceWei, 10)
			result = "0x" + balance.Text(16)
		}
	case "eth_call":
		var tx struct{ To, Data string }
		_ = json.Unmarshal(call.Params[0], &tx)
		seen.of = tx.To
		block := chainAt(at(1), true)
		switch tx.Data {
		case standInPaused:
			seen.read, result = "paused", "0x"+standInWord(block.Block%2)
		case standInNotes + standInWord(1):
			seen.read = "notes"
			status := slices.Index(standInNoteStates, block.Note.Status)
			result = "0x" + strings.Repeat("ab", 32) + standInWord(1_000_000) + standInWord(block.Note.ExpiryTs) + standInWord(uint64(status))
		}
	}
	c.calls = append(c.calls, seen)
	w.Header().Set("Content-Type", "application/json")
	if result == nil || seen.read == c.fail {
		fmt.Fprint(w, `{"jsonrpc": "2.0", "id": 1, "error": {"code": -32000, "message": "stand-in"}}`)
		return
	}
	json.NewEncoder(w).Encode(map[string]any{"jsonrpc": "2.0", "id": 1, "result": result})
}

func (c *standInChain) failing(read string) { c.mu.Lock(); defer c.mu.Unlock(); c.fail = read }
func (c *standInChain) seen() []chainCall {
	c.mu.Lock()
	defer c.mu.Unlock()
	return slices.Clone(c.calls)
}

func testCertificates(hosts ...string) (*x509.Certificate, tls.Certificate, error) {
	now := time.Now()
	makeKey := func() (*ecdsa.PrivateKey, error) { return ecdsa.GenerateKey(elliptic.P256(), rand.Reader) }
	caKey, err := makeKey()
	if err != nil {
		return nil, tls.Certificate{}, err
	}
	caTmpl := &x509.Certificate{
		SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: "cloak-pay test authority"},
		NotBefore: now.Add(-time.Hour), NotAfter: now.Add(time.Hour), IsCA: true, BasicConstraintsValid: true, KeyUsage: x509.KeyUsageCertSign,
	}
	caDER, err := x509.CreateCertificate(rand.Reader, caTmpl, caTmpl, &caKey.PublicKey, caKey)
	if err != nil {
		return nil, tls.Certificate{}, err
	}
	ca, err := x509.ParseCertificate(caDER)
	if err != nil {
		return nil, tls.Certificate{}, err
	}
	leafKey, err := makeKey()
	if err != nil {
		return nil, tls.Certificate{}, err
	}
	leafTmpl := &x509.Certificate{
		SerialNumber: big.NewInt(2), Subject: pkix.Name{CommonName: hosts[0]}, DNSNames: hosts,
		NotBefore: now.Add(-time.Hour), NotAfter: now.Add(time.Hour),
		KeyUsage: x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
	}
	leafDER, err := x509.CreateCertificate(rand.Reader, leafTmpl, ca, &leafKey.PublicKey, caKey)
	if err != nil {
		return nil, tls.Certificate{}, err
	}
	return ca, tls.Certificate{Certificate: [][]byte{leafDER}, PrivateKey: leafKey}, nil
}

type standInCompanion struct {
	*httptest.Server
	mu                sync.Mutex
	options           companionOptions
	pending, leases   int
	attempts, settled map[int]int
	calls             []string
}

type companionOptions struct {
	restarted, unfinished, noNote bool
	gate                          chan struct{}
	settling                      chan int
}

type companionState struct {
	pending, leases   int
	attempts, settled map[int]int
	calls             []string
}

func startCompanion(t *testing.T, bridge string, d standInDeployment) *standInCompanion {
	s := &standInCompanion{attempts: map[int]int{}, settled: map[int]int{}}
	s.Server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer "+bridge {
			http.Error(w, "{}", http.StatusUnauthorized)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		switch route := r.Method + " " + r.URL.Path; route {
		case "GET /oa/v1/status":
			s.note("status")
			json.NewEncoder(w).Encode(map[string]any{
				"chain_id": d.ChainID, "mode": "direct_openrouter", "require_oa_org_key_source": true,
				"bridge_version": 4, "deployment_id": d.ID, "contract_address": d.Contract,
				"billing_asset": d.Asset, "billing_unit": d.Unit, "circuit_id": d.Proof.Circuit,
			})
		case "GET /wallet/status":
			s.mu.Lock()
			s.calls = append(s.calls, "wallet")
			pending, noNote := s.pending != 0, s.options.noNote
			s.mu.Unlock()
			resp := map[string]any{"has_note": !noNote, "pending_request": pending, "funding_url": "/funding"}
			if !noNote {
				resp["note"] = map[string]any{
					"note_id": 1, "deposit_amount": 2000000, "current_balance": 1000000, "expiry_ts": 1795000000,
					"is_genesis": false, "current_anchor": "0x01", "current_commitment_x": "0x02", "current_commitment_y": "0x03",
				}
			}
			json.NewEncoder(w).Encode(resp)
		case "GET /funding/config":
			s.note("funding config")
			json.NewEncoder(w).Encode(map[string]any{
				"deployment_id": d.ID, "billing_asset": d.Asset, "billing_unit": d.Unit,
				"native_asset_wei_per_unit": d.Wei, "chain_id": d.ChainID, "contract_address": d.Contract,
				"demo_billing_token_address": "", "demo_rpc_url": d.RPC, "demo_mint_enabled": false,
			})
		case "GET /oa/v1/withdraw/status":
			s.note("withdrawal")
			fmt.Fprint(w, `{"phase": "none"}`)
		case "POST /oa/v1/lease":
			s.lease(w)
		case "POST /wallet/settle":
			s.settle(w, r)
		case "GET /oa/v1/session-events":
			s.note("session-events")
			http.Error(w, "{}", http.StatusNotFound)
		default:
			s.note(route)
			http.Error(w, "{}", http.StatusNotFound)
		}
	}))
	t.Cleanup(s.Close)
	return s
}

func (s *standInCompanion) note(call string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.calls = append(s.calls, call)
}
func (s *standInCompanion) configure(o companionOptions) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.options = o
}
func (s *standInCompanion) leftPending(lease int) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.leases, s.pending = lease, lease
}
func (s *standInCompanion) state() companionState {
	s.mu.Lock()
	defer s.mu.Unlock()
	return companionState{s.pending, s.leases, maps.Clone(s.attempts), maps.Clone(s.settled), slices.Clone(s.calls)}
}

func (s *standInCompanion) lease(w http.ResponseWriter) {
	s.mu.Lock()
	defer s.mu.Unlock()
	switch {
	case s.pending != 0 && s.options.restarted:
		s.calls = append(s.calls, "lease failed")
		w.WriteHeader(http.StatusBadGateway)
		fmt.Fprint(w, `{"error": {"code": "wallet_error"}}`)
	case s.pending != 0:
		s.calls = append(s.calls, "lease withheld")
		w.WriteHeader(http.StatusConflict)
		fmt.Fprint(w, `{"error": {"code": "lease_pending"}}`)
	default:
		s.leases++
		s.pending = s.leases
		s.calls = append(s.calls, fmt.Sprintf("lease %d", s.leases))
		json.NewEncoder(w).Encode(map[string]any{
			"api_key": fmt.Sprintf("stand-in-key-%d", s.leases), "base_url": zkapi.DefaultInferenceBaseURL,
			"expires_at": time.Now().Unix() + 300, "verified": true, "verification_status": "verified",
		})
	}
}

func (s *standInCompanion) settle(w http.ResponseWriter, r *http.Request) {
	s.mu.Lock()
	lease, gate, settling := s.pending, s.options.gate, s.options.settling
	s.mu.Unlock()
	if lease != 0 && gate != nil {
		settling <- lease
		select {
		case <-gate:
		case <-r.Context().Done():
			s.note(fmt.Sprintf("settle %d cut", lease))
			return
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if lease = s.pending; lease == 0 {
		s.calls = append(s.calls, "settle none")
		fmt.Fprint(w, `{"pending_request": false}`)
		return
	}
	s.attempts[lease]++
	if s.options.unfinished && s.attempts[lease] == 1 {
		s.calls = append(s.calls, fmt.Sprintf("settle %d unfinished", lease))
		w.WriteHeader(http.StatusConflict)
		fmt.Fprint(w, `{"error": {"code": "lease_pending"}}`)
		return
	}
	s.settled[lease]++
	s.pending = 0
	s.calls = append(s.calls, fmt.Sprintf("settle %d", lease))
	fmt.Fprint(w, `{"pending_request": false}`)
}

func paid(calls []string) (kept []string) {
	for _, call := range calls {
		if strings.HasPrefix(call, "lease") || (strings.HasPrefix(call, "settle") && call != "settle none") {
			kept = append(kept, call)
		}
	}
	return kept
}

func (s companionState) asked() map[string]int {
	counts := map[string]int{}
	for _, call := range s.calls {
		counts[call]++
	}
	counts["status"] -= counts["session-events"]
	delete(counts, "session-events")
	if counts["status"] == 0 {
		delete(counts, "status")
	}
	return counts
}

func waitAsked(t *testing.T, companion *standInCompanion, want map[string]int) {
	t.Helper()
	waitFor(t, fmt.Sprintf("asked %v", want), func() bool { return maps.Equal(companion.state().asked(), want) })
}

func standIns(t *testing.T) (*standInTor, *standInCompanion, config.Config) {
	d := pinnedMainnet(t)
	tor := startTor(t, hostOf(t, d.Privacy.IssuerURL), hostOf(t, zkapi.DefaultInferenceBaseURL), hostOf(t, d.RPC))
	bridge := strings.Repeat("b", 64)
	companion := startCompanion(t, bridge, d)
	c := must(t, payConfig())
	c.RelayURL, c.ZKAPI.ClientURL, c.ZKAPI.BridgeToken = "tor://"+tor.listener.Addr().String(), companion.URL, bridge
	return tor, companion, c
}

func startPay(t *testing.T, ctx context.Context, c config.Config) *pay {
	return startPayIn(t, ctx, c, t.TempDir())
}

func startPayIn(t *testing.T, ctx context.Context, c config.Config, dir string) *pay {
	return must(t, newPay(ctx, c, dir, log.New(io.Discard, "", 0)))
}

type sentFrame struct {
	host   net.Conn
	served chan error
}

func send(t *testing.T, ctx context.Context, p *pay, request any) sentFrame {
	return sendFrame(t, ctx, p, payRequest, request)
}

func sendFrame(t *testing.T, ctx context.Context, p *pay, kind byte, payload any) sentFrame {
	host, guest := net.Pipe()
	served := make(chan error, 1)
	go func() { served <- p.serve(ctx, guest); guest.Close() }()
	writeFrame(t, host, kind, payload)
	return sentFrame{host, served}
}

func writeFrame(t *testing.T, host net.Conn, kind byte, payload any) {
	if err := writePayFrame(host, kind, must(t, json.Marshal(payload))); err != nil {
		t.Fatal(err)
	}
}

func (f sentFrame) next(t *testing.T) (held, done bool, answer payAnswerFrame) {
	t.Helper()
	kind, data, err := readPayFrame(f.host)
	switch {
	case err == nil && kind == payHeld && string(data) == `{"held":true}`:
		return true, false, answer
	case err == nil && kind == payHeld && string(data) == `{"held":false}`:
		return false, false, answer
	case err != nil || kind != payAnswer:
		t.Fatalf("frame %q %s %v", kind, data, err)
	}
	f.host.Close()
	if f.served != nil {
		if err := <-f.served; err != nil {
			t.Fatal(err)
		}
	}
	if err := json.Unmarshal(data, &answer); err != nil {
		t.Fatal(err)
	}
	return false, true, answer
}

func (f sentFrame) heard(t *testing.T) (payAnswerFrame, []bool) {
	t.Helper()
	var heard []bool
	for {
		held, done, answer := f.next(t)
		if done {
			return answer, heard
		}
		heard = append(heard, held)
	}
}

func (f sentFrame) answer(t *testing.T) payAnswerFrame { t.Helper(); a, _ := f.heard(t); return a }

func (f sentFrame) hangUp(t *testing.T) {
	t.Helper()
	f.host.Close()
	select {
	case <-f.served:
	case <-time.After(10 * time.Second):
		t.Fatal("a request was still being served after its host hung up")
	}
}

func exchange(t *testing.T, ctx context.Context, p *pay, request any) payAnswerFrame {
	t.Helper()
	return send(t, ctx, p, request).answer(t)
}

func ask(id, text string) map[string]string {
	return map[string]string{"identity": id, "body": chat(text)}
}
func identity(t *testing.T) string { return must(t, relay.NewTorIdentity()) }

type pipeListener struct {
	conns  chan net.Conn
	closed chan struct{}
	once   sync.Once
}

func newPipeListener() *pipeListener {
	return &pipeListener{conns: make(chan net.Conn), closed: make(chan struct{})}
}
func (l *pipeListener) Accept() (io.ReadWriteCloser, error) {
	select {
	case conn := <-l.conns:
		return conn, nil
	case <-l.closed:
		return nil, net.ErrClosed
	}
}
func (l *pipeListener) Close() error { l.once.Do(func() { close(l.closed) }); return nil }
func (l *pipeListener) send(t *testing.T, request any) sentFrame {
	host, guest := net.Pipe()
	l.conns <- guest
	writeFrame(t, host, payRequest, request)
	return sentFrame{host: host}
}

func callFrame(t *testing.T, ctx context.Context, p *pay, method, path, body string) payAnswerFrame {
	t.Helper()
	answer, held := sendFrame(t, ctx, p, payCall, map[string]string{"method": method, "path": path, "body": body}).heard(t)
	if len(held) != 0 {
		t.Fatalf("%s %s: H frames %v", method, path, held)
	}
	return answer
}

func viewFrame(t *testing.T, ctx context.Context, p *pay, chain bool) payAnswerFrame {
	t.Helper()
	answer, held := sendFrame(t, ctx, p, payView, map[string]bool{"chain": chain}).heard(t)
	if len(held) != 0 {
		t.Fatalf("V: H frames %v", held)
	}
	return answer
}

func decoded(t *testing.T, text string) (v any) {
	t.Helper()
	if err := json.Unmarshal([]byte(text), &v); err != nil {
		t.Fatalf("%v: %s", err, text)
	}
	return v
}

func waitFor(t *testing.T, what string, done func() bool) {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for !done() {
		if time.Now().After(deadline) {
			t.Fatalf("still waiting for %s", what)
		}
		time.Sleep(2 * time.Millisecond)
	}
}

func turnsTaken(p *pay) int { p.turns.mu.Lock(); defer p.turns.mu.Unlock(); return len(p.turns.queue) }

func listening(t *testing.T) (addresses []string) {
	for _, table := range []string{"/proc/net/tcp", "/proc/net/tcp6"} {
		for _, line := range strings.Split(string(must(t, os.ReadFile(table))), "\n")[1:] {
			if fields := strings.Fields(line); len(fields) > 3 && fields[3] == "0A" {
				addresses = append(addresses, procAddress(t, fields[1]))
			}
		}
	}
	sort.Strings(addresses)
	return addresses
}

func procAddress(t *testing.T, field string) string {
	hexIP, hexPort, _ := strings.Cut(field, ":")
	ip, err := hex.DecodeString(hexIP)
	port, portErr := strconv.ParseUint(hexPort, 16, 16)
	if err != nil || portErr != nil || len(ip)%4 != 0 {
		t.Fatalf("address %q", field)
	}
	for word := 0; word < len(ip); word += 4 {
		slices.Reverse(ip[word : word+4])
	}
	return net.JoinHostPort(net.IP(ip).String(), strconv.Itoa(int(port)))
}

func chat(text string) string {
	return fmt.Sprintf(`{"model":%q,"messages":[{"role":"user","content":%q}],"user":"dropped by the daemon"}`, standInModel, text)
}

func settlingLease(t *testing.T, settling chan int) int {
	t.Helper()
	select {
	case lease := <-settling:
		return lease
	case <-time.After(10 * time.Second):
		t.Fatal("no settlement started")
		return 0
	}
}

func begins(calls, want []string) bool {
	return len(calls) >= len(want) && slices.Equal(calls[:len(want)], want)
}

func expectInferred(t *testing.T, tor *standInTor, want ...string) {
	t.Helper()
	if keys := tor.inferred(); !slices.Equal(keys, want) {
		t.Fatalf("inferences under %v, want %v", keys, want)
	}
}

func expectOK(t *testing.T, a payAnswerFrame) payAnswerFrame {
	t.Helper()
	if a.Status != http.StatusOK {
		t.Fatalf("status %d: %s", a.Status, a.Body)
	}
	return a
}

func expectJSON(t *testing.T, a payAnswerFrame, wantJSON string) {
	t.Helper()
	if a.Status != http.StatusOK || !reflect.DeepEqual(decoded(t, a.Body), decoded(t, wantJSON)) {
		t.Fatalf("got %d %s, want %s", a.Status, a.Body, wantJSON)
	}
}

func startHeldPending7(t *testing.T, ctx context.Context, companion *standInCompanion, c config.Config, prompt string) (*pay, sentFrame, chan struct{}) {
	t.Helper()
	companion.leftPending(7)
	gate, settling := make(chan struct{}), make(chan int, 4)
	companion.configure(companionOptions{restarted: true, gate: gate, settling: settling})
	p := startPay(t, ctx, c)
	held := send(t, ctx, p, ask(identity(t), prompt))
	if began, done, answer := held.next(t); done || !began {
		t.Fatalf("first frame: held %t, answer %d %s", began, answer.Status, answer.Body)
	}
	if lease := settlingLease(t, settling); lease != 7 {
		t.Fatalf("settling lease %d", lease)
	}
	return p, held, gate
}

func TestCloakPayFramesAndTorIdentities(t *testing.T) {
	d := pinnedMainnet(t)
	issuer, inference := hostOf(t, d.Privacy.IssuerURL), hostOf(t, zkapi.DefaultInferenceBaseURL)
	tor, companion, c := standIns(t)
	before := listening(t)
	stands := []string{tor.listener.Addr().String(), companion.Listener.Addr().String()}
	sort.Strings(stands)
	if !reflect.DeepEqual(before, stands) {
		t.Fatalf("before cloak-pay, listening %v, want %v", before, stands)
	}

	ctx := testCtx(t)
	p := startPay(t, ctx, c)
	a, b := identity(t), identity(t)
	sent := []string{chat("First conversation."), chat("Second conversation.")}
	for i, id := range []string{a, b} {
		answer, heard := send(t, ctx, p, map[string]string{"identity": id, "body": sent[i]}).heard(t)
		if answer.Status != http.StatusOK || answer.Body != standInAnswer {
			t.Fatalf("answer %d: %d %s", i, answer.Status, answer.Body)
		}
		if !(len(heard) == 0 || (i == 1 && slices.Equal(heard, []bool{true, false}))) {
			t.Fatalf("answer %d came after H frames %v", i, heard)
		}
	}

	seenBefore, leasesBefore := len(tor.connections()), companion.state().leases
	for _, req := range []any{
		map[string]string{"identity": "not hex", "body": sent[0]},
		map[string]string{"identity": strings.ToUpper(a)[:62], "body": sent[0]},
		map[string]string{"body": sent[0]},
		map[string]string{"identity": a, "body": sent[0], "key": "a wallet key"},
	} {
		if answer := exchange(t, ctx, p, req); answer != payRefused {
			t.Fatalf("refused %v: %d %s", req, answer.Status, answer.Body)
		}
	}
	if len(tor.connections()) != seenBefore || companion.state().leases != leasesBefore {
		t.Fatal("a refused frame reached Tor or the companion")
	}
	if after := listening(t); !reflect.DeepEqual(after, before) {
		t.Fatalf("cloak-pay opened a listener: before %v, after %v", before, after)
	}

	proxy := must(t, relay.StartConnectProxy(ctx, c.RelayURL))
	proxyURL, _ := url.Parse(proxy.URL)
	client := &http.Client{Transport: &http.Transport{Proxy: http.ProxyURL(proxyURL)}}
	for _, target := range []string{"https://zkapi-mainnet.openanonymity.ai/health", "https://ethereum-rpc.publicnode.com/"} {
		if _, err := client.Get(target); err == nil {
			t.Fatalf("%s answered through the stand-in", target)
		}
	}
	client.CloseIdleConnections()
	proxy.Close()

	var inferences, others []torSeen
	for _, s := range tor.connections() {
		if !bytes.Equal(s.methods, []byte{2}) {
			t.Fatalf("a connection offered %v", s.methods)
		}
		if s.destination == net.JoinHostPort(inference, "443") {
			inferences = append(inferences, s)
		} else {
			others = append(others, s)
		}
	}
	if len(inferences) != 2 || inferences[0].user != a || inferences[1].user != b {
		t.Fatalf("inferences %v, want under %s then %s", inferences, a, b)
	}
	users, destinations := map[string]bool{a: true, b: true}, map[string]int{}
	for _, s := range others {
		if users[s.user] {
			t.Fatalf("%s reached Tor under an identity already used", s.destination)
		}
		users[s.user] = true
		destinations[s.destination]++
	}
	want := map[string]int{net.JoinHostPort(issuer, "443"): 4, "zkapi-mainnet.openanonymity.ai:443": 1, "ethereum-rpc.publicnode.com:443": 1}
	if !reflect.DeepEqual(destinations, want) {
		t.Fatalf("other connections %v, want %v", destinations, want)
	}
	if keys := tor.inferred(); len(keys) != 2 || keys[0] == keys[1] {
		t.Fatalf("provider keys %v", keys)
	}
	tor.mu.Lock()
	bodies := slices.Clone(tor.bodies)
	tor.mu.Unlock()
	for i, body := range bodies {
		var got, wantBody map[string]any
		_ = json.Unmarshal([]byte(body), &got)
		_ = json.Unmarshal([]byte(sent[i]), &wantBody)
		delete(wantBody, "user")
		if !reflect.DeepEqual(got, wantBody) {
			t.Fatalf("inference body %d: %s", i, body)
		}
	}
}

func TestCloakPayAcceptsTheHostOnly(t *testing.T) {
	for cid, want := range map[uint32]bool{0: false, 1: false, 2: true, 3: false, 0xFFFFFFFF: false} {
		if payFromHost(cid) != want {
			t.Errorf("CID %d: accepted %t", cid, !want)
		}
	}
}

func TestCloakPayStartsOnlyOnTor(t *testing.T) {
	c, ctx := must(t, payConfig()), testCtx(t)
	for _, route := range []string{"", "socks5://127.0.0.1:9050", "wss://relay.example/", "tor://203.0.113.1:9050", "tor://user@127.0.0.1:9050"} {
		c.RelayURL = route
		if _, err := newPay(ctx, c, t.TempDir(), log.New(io.Discard, "", 0)); err == nil {
			t.Errorf("started on %q", route)
		}
		if proxy, err := relay.StartConnectProxy(ctx, route); err == nil {
			proxy.Close()
			t.Errorf("proxy started on %q", route)
		}
	}
}

func TestCloakPayHoldsTheNextRequest(t *testing.T) {
	tor, companion, c := standIns(t)
	companion.configure(companionOptions{unfinished: true})
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	p := startPay(t, ctx, c)
	first := send(t, ctx, p, ask(identity(t), "First, sent with the second."))
	second := send(t, ctx, p, ask(identity(t), "Second, sent with the first."))
	var heard [][]bool
	for i, frame := range []sentFrame{first, second} {
		answer, held := frame.heard(t)
		if answer.Status != http.StatusOK || answer.Body != standInAnswer {
			t.Fatalf("answer %d: %d %s", i+1, answer.Status, answer.Body)
		}
		heard = append(heard, held)
	}
	slices.SortFunc(heard, func(a, b []bool) int { return len(a) - len(b) })
	if len(heard[0]) != 0 || !slices.Equal(heard[1], []bool{true, false}) {
		t.Fatalf("H frames %v, want none and [true false]", heard)
	}
	if want, calls := []string{"lease 1", "settle 1 unfinished", "settle 1", "lease 2"}, paid(companion.state().calls); !begins(calls, want) {
		t.Fatalf("paid calls %v, want first %v", calls, want)
	}
	expectInferred(t, tor, "Bearer stand-in-key-1", "Bearer stand-in-key-2")
}

func TestCloakPayHoldsForAnEarlierRun(t *testing.T) {
	tor, companion, c := standIns(t)
	_, first, gate := startHeldPending7(t, testCtx(t), companion, c, "First after a restart.")
	if s := companion.state(); s.leases != 7 || len(tor.connections()) != 0 {
		t.Fatalf("while held, %d leases and %d Tor conns", s.leases, len(tor.connections()))
	}
	close(gate)
	waitFor(t, "the settlement to be installed", func() bool { return companion.state().settled[7] == 1 })
	time.Sleep(100 * time.Millisecond)
	if s := companion.state(); s.leases != 7 || len(tor.connections()) != 0 {
		t.Fatalf("before hold end heard, %d leases and %d Tor conns", s.leases, len(tor.connections()))
	}
	if answer, heard := first.heard(t); answer.Status != http.StatusOK || answer.Body != standInAnswer || !slices.Equal(heard, []bool{false}) {
		t.Fatalf("answer: %d %s, after H frames %v", answer.Status, answer.Body, heard)
	}
	if s, want := companion.state(), []string{"settle 7", "lease 8"}; !begins(paid(s.calls), want) || s.settled[7] != 1 {
		t.Fatalf("paid calls %v, want first %v", paid(s.calls), want)
	}
	expectInferred(t, tor, "Bearer stand-in-key-8")
}

func TestCloakPayStopsOnSIGTERM(t *testing.T) {
	tor, companion, c := standIns(t)
	gate, settling := make(chan struct{}), make(chan int, 4)
	companion.configure(companionOptions{gate: gate, settling: settling})
	life, stop := payLife()
	defer stop()
	p, listener, ran := startPay(t, life, c), newPipeListener(), make(chan error, 1)
	go func() { ran <- p.run(life, listener) }()

	expectOK(t, listener.send(t, ask(identity(t), "Before the stop.")).answer(t))
	if lease := settlingLease(t, settling); lease != 1 {
		t.Fatalf("settling lease %d", lease)
	}
	held := listener.send(t, ask(identity(t), "Held at the stop."))
	waitFor(t, "the held request to take its turn", func() bool { return turnsTaken(p) == 1 })
	if err := syscall.Kill(os.Getpid(), syscall.SIGTERM); err != nil {
		t.Fatal(err)
	}
	if answer, heard := held.heard(t); answer.Status != http.StatusRequestTimeout || slices.Contains(heard, false) {
		t.Fatalf("held request: %d %s, after H frames %v", answer.Status, answer.Body, heard)
	}
	select {
	case err := <-ran:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("cloak-pay did not stop")
	}
	waitFor(t, "the settlement to be cut", func() bool { return slices.Contains(companion.state().calls, "settle 1 cut") })
	if s := companion.state(); s.pending != 1 || s.leases != 1 || s.attempts[1] != 0 {
		t.Fatalf("after stop: pending=%d leases=%d attempts=%d", s.pending, s.leases, s.attempts[1])
	}

	companion.configure(companionOptions{restarted: true})
	ctx := testCtx(t)
	if a := expectOK(t, exchange(t, ctx, startPay(t, ctx, c), ask(identity(t), "After the stop."))); a.Body != standInAnswer {
		t.Fatalf("next run's answer: %s", a.Body)
	}
	if s, want := companion.state(), []string{"lease 1", "settle 1 cut", "settle 1", "lease 2"}; !begins(paid(s.calls), want) || s.attempts[1] != 1 || s.settled[1] != 1 {
		t.Fatalf("paid calls %v, want first %v", paid(s.calls), want)
	}
	expectInferred(t, tor, "Bearer stand-in-key-1", "Bearer stand-in-key-2")
}

func TestCloakPayDropsAHeldRequest(t *testing.T) {
	t.Run("behind automatic settlement, and waiting for its turn", func(t *testing.T) {
		tor, companion, c := standIns(t)
		gate, settling := make(chan struct{}), make(chan int, 4)
		companion.configure(companionOptions{gate: gate, settling: settling})
		ctx := testCtx(t)
		p := startPay(t, ctx, c)
		expectOK(t, exchange(t, ctx, p, ask(identity(t), "Answered.")))
		if lease := settlingLease(t, settling); lease != 1 {
			t.Fatalf("settling lease %d", lease)
		}
		answered := map[string]int{"status": 2, "wallet": 1, "withdrawal": 1, "lease 1": 1}
		waitAsked(t, companion, answered)
		held := send(t, ctx, p, ask(identity(t), "Held."))
		waitFor(t, "held request turn", func() bool { return turnsTaken(p) == 1 })
		waiting := send(t, ctx, p, ask(identity(t), "Waiting for its turn."))
		waitFor(t, "waiting request turn", func() bool { return turnsTaken(p) == 2 })
		seen := len(tor.connections())
		held.hangUp(t)
		waiting.hangUp(t)
		close(gate)
		answered["settle 1"] = 1
		waitAsked(t, companion, answered)
		if len(tor.connections()) != seen || turnsTaken(p) != 0 {
			t.Fatalf("after hang-ups: %d Tor conns (was %d), %d turns", len(tor.connections()), seen, turnsTaken(p))
		}
		expectOK(t, exchange(t, ctx, p, ask(identity(t), "Sent after.")))
		expectInferred(t, tor, "Bearer stand-in-key-1", "Bearer stand-in-key-2")
	})
	t.Run("in the settlement of a request an earlier run left", func(t *testing.T) {
		tor, companion, c := standIns(t)
		ctx := testCtx(t)
		p, held, gate := startHeldPending7(t, ctx, companion, c, "Held.")
		held.hangUp(t)
		waitAsked(t, companion, map[string]int{"status": 1, "wallet": 1, "withdrawal": 1, "settle 7 cut": 1})
		if len(tor.connections()) != 0 {
			t.Fatalf("after hang-up, %d connections to Tor", len(tor.connections()))
		}
		close(gate)
		expectOK(t, exchange(t, ctx, p, ask(identity(t), "Sent after.")))
		if s := companion.state(); s.settled[7] != 1 {
			t.Fatalf("settlements of earlier request %d", s.settled[7])
		}
		expectInferred(t, tor, "Bearer stand-in-key-8")
	})
}

var macRoutes = []payRoute{
	{"GET", "/admin/funding/address"}, {"POST", "/admin/funding/quote"}, {"POST", "/admin/funding/approve"},
	{"POST", "/admin/funding/deposit"}, {"GET", "/admin/withdrawal"}, {"POST", "/admin/withdrawal/quote"},
	{"POST", "/admin/withdrawal/approve"}, {"POST", "/admin/withdrawal"}, {"GET", "/admin/return"},
	{"POST", "/admin/return/quote"}, {"POST", "/admin/return/approve"}, {"POST", "/admin/return"},
	{"GET", "/admin/funding/quote"}, {"GET", "/admin/withdrawal/quote"}, {"GET", "/admin/return/quote"},
	{"GET", "/v1/models"},
}

func TestCloakPayCallsTheAllowlistOnly(t *testing.T) {
	_, _, c := standIns(t)
	ctx := testCtx(t)
	p := startPay(t, ctx, c)
	type reached struct{ method, uri, key, token, contentType, body string }
	var (
		mu  sync.Mutex
		got []reached
	)
	p.api = http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		mu.Lock()
		got = append(got, reached{r.Method, r.URL.RequestURI(), r.Header.Get("Authorization"), r.Header.Get("X-OA-Management-Token"), r.Header.Get("Content-Type"), string(body)})
		mu.Unlock()
		fmt.Fprint(w, `{"reached": true}`)
	})
	taken := func() []reached { mu.Lock(); defer mu.Unlock(); out := got; got = nil; return out }
	allowed := map[payRoute]bool{}
	for _, route := range macRoutes {
		allowed[route] = true
		body, ct := "", ""
		if route.method == http.MethodPost {
			body, ct = `{"quote_id": "q"}`, "application/json"
		}
		answer := callFrame(t, ctx, p, route.method, route.path, body)
		want := []reached{{route.method, route.path, "Bearer " + c.APIKey, c.ManagementToken, ct, body}}
		if r := taken(); answer.Status != http.StatusOK || answer.Body != `{"reached": true}` || !slices.Equal(r, want) {
			t.Fatalf("%s %s: %d %s, reached %v", route.method, route.path, answer.Status, answer.Body, r)
		}
	}
	if len(payRoutes) != len(allowed) {
		t.Fatalf("cloak-pay allows %d routes, Mac calls %d", len(payRoutes), len(allowed))
	}

	var refused []payRoute
	refuse := func(method, path string) {
		if !allowed[payRoute{method, path}] {
			refused = append(refused, payRoute{method, path})
		}
	}
	for _, route := range macRoutes {
		refuse(map[string]string{"GET": "POST", "POST": "GET"}[route.method], route.path)
		refuse(strings.ToLower(route.method), route.path)
		refuse(http.MethodPut, route.path)
		for _, bad := range []string{route.path + "?a=1", route.path + "/", route.path + "x", route.path[:len(route.path)-1], strings.ToUpper(route.path), " " + route.path, "/" + route.path} {
			refuse(route.method, bad)
		}
	}
	for _, extra := range []payRoute{
		{http.MethodPost, "/v1/chat/completions"}, {http.MethodGet, "/admin/status"},
		{http.MethodGet, "/admin/withdrawal/../return"}, {http.MethodGet, "http://127.0.0.1:8787/admin/withdrawal"},
		{http.MethodGet, ""}, {"", ""},
	} {
		refuse(extra.method, extra.path)
	}
	if !slices.Contains(refused, payRoute{http.MethodGet, "/admin/funding/approve"}) {
		t.Fatal("GET /admin/funding/approve is not among the refused")
	}
	for _, route := range refused {
		if answer := callFrame(t, ctx, p, route.method, route.path, ""); answer.Status != http.StatusNotFound {
			t.Fatalf("%q %q: %d %s", route.method, route.path, answer.Status, answer.Body)
		}
	}
	for _, frame := range []any{
		map[string]string{"method": "GET", "path": "/admin/withdrawal", "body": "", "token": "the host's"},
		map[string]any{"method": "GET", "path": 1, "body": ""},
		[]string{"GET", "/admin/withdrawal"},
		"GET /admin/withdrawal",
	} {
		if answer, heard := sendFrame(t, ctx, p, payCall, frame).heard(t); answer.Status != http.StatusBadRequest || len(heard) != 0 {
			t.Fatalf("%v: %d %s, after H frames %v", frame, answer.Status, answer.Body, heard)
		}
	}
	if r := taken(); len(r) != 0 {
		t.Fatalf("refused calls reached the API: %v", r)
	}
}

func fundingKey(t *testing.T, dir string) (string, string) {
	t.Helper()
	var rec struct {
		Address    string `json:"address"`
		PrivateKey string `json:"private_key"`
	}
	if err := json.Unmarshal(must(t, os.ReadFile(filepath.Join(dir, "funding", "mainnet", "address-funding.json"))), &rec); err != nil {
		t.Fatal(err)
	}
	return rec.Address, rec.PrivateKey
}

func TestCloakPayCallsKeepTheSecrets(t *testing.T) {
	tor, _, c := standIns(t)
	chain, ctx, dir := tor.serveChain(), testCtx(t), t.TempDir()
	p := startPayIn(t, ctx, c, dir)
	dest := "0x" + strings.Repeat("11", 20)
	bodies := map[payRoute]string{
		{"POST", "/admin/funding/quote"}:      `{"micro_usd": 1000000}`,
		{"POST", "/admin/funding/approve"}:    `{"quote_id": "not a quote"}`,
		{"POST", "/admin/funding/deposit"}:    `{"amount": 1}`,
		{"POST", "/admin/withdrawal/quote"}:   fmt.Sprintf(`{"destination": %q, "note_id": 1}`, dest),
		{"POST", "/admin/withdrawal/approve"}: `{"quote_id": "not a quote"}`,
		{"POST", "/admin/withdrawal"}:         fmt.Sprintf(`{"destination": %q, "note_id": 1}`, dest),
		{"POST", "/admin/return/quote"}:       fmt.Sprintf(`{"destination": %q, "amount_wei": ""}`, dest),
		{"POST", "/admin/return/approve"}:     `{"quote_id": "not a quote"}`,
	}
	var answers []string
	for _, route := range macRoutes {
		answer := callFrame(t, ctx, p, route.method, route.path, bodies[route])
		if answer.Status == http.StatusNotFound {
			t.Fatalf("%s %s: the daemon has no such route: %s", route.method, route.path, answer.Body)
		}
		answers = append(answers, fmt.Sprintf("%s %s: %d %s", route.method, route.path, answer.Status, answer.Body))
	}
	_, key := fundingKey(t, dir)
	secrets := []string{c.APIKey, c.ManagementToken, c.ZKAPI.BridgeToken, strings.TrimPrefix(key, "0x")}
	for _, secret := range secrets {
		if len(secret) < 32 {
			t.Fatalf("a secret of %d characters", len(secret))
		}
	}
	for _, answer := range answers {
		for _, secret := range secrets {
			if strings.Contains(strings.ToLower(answer), strings.ToLower(secret)) {
				t.Fatalf("an answer carries a secret: %s", answer)
			}
		}
	}
	for _, call := range chain.seen() {
		if strings.HasPrefix(call.read, "eth_send") {
			t.Fatalf("a call sent a transaction: %v", call)
		}
	}
}

func TestCloakPayViewsTheDeposit(t *testing.T) {
	tor, companion, c := standIns(t)
	chain, ctx := tor.serveChain(), testCtx(t)
	p := startPay(t, ctx, c)
	wallet := `{"has_note": true, "pending_request": false, "note": {"note_id": 1, "expiry_ts": 1795000000}}`
	expectJSON(t, viewFrame(t, ctx, p, false), `{"wallet": `+wallet+`}`)
	if calls := chain.seen(); len(calls) != 0 {
		t.Fatalf("V without chain read chain: %v", calls)
	}
	blockOf := func(body string) uint64 {
		var read struct{ Chain struct{ Block uint64 } }
		_ = json.Unmarshal([]byte(body), &read)
		return read.Chain.Block
	}

	answer := viewFrame(t, ctx, p, true)
	at := chainAt(blockOf(answer.Body), true)
	expectJSON(t, answer, fmt.Sprintf(`{"wallet": %s, "chain": {"block": %d, "time": %d, "paused": %t, "balance_wei": %q, "note": {"status": %q, "expiry_ts": %d}}}`,
		wallet, at.Block, at.Time, at.Paused, at.BalanceWei, at.Note.Status, at.Note.ExpiryTs))

	companion.configure(companionOptions{noNote: true})
	read := len(chain.seen())
	answer = viewFrame(t, ctx, p, true)
	at = chainAt(blockOf(answer.Body), false)
	expectJSON(t, answer, fmt.Sprintf(`{"wallet": {"has_note": false, "pending_request": false}, "chain": {"block": %d, "time": %d, "paused": %t, "balance_wei": %q}}`,
		at.Block, at.Time, at.Paused, at.BalanceWei))
	for _, call := range chain.seen()[read:] {
		if call.read == "notes" {
			t.Fatal("a V without a note read the vault's notes")
		}
	}
	for _, frame := range []any{map[string]any{"chain": true, "note": 1}, map[string]any{"chain": "yes"}, []bool{true}} {
		if answer, heard := sendFrame(t, ctx, p, payView, frame).heard(t); answer.Status != http.StatusBadRequest || len(heard) != 0 {
			t.Fatalf("%v: %d %s, after H frames %v", frame, answer.Status, answer.Body, heard)
		}
	}
}

func TestCloakPayReadsTheChainAtOneBlock(t *testing.T) {
	tor, _, c := standIns(t)
	chain, ctx, dir := tor.serveChain(), testCtx(t), t.TempDir()
	answer := expectOK(t, viewFrame(t, ctx, startPayIn(t, ctx, c, dir), true))
	var view struct{ Chain zkapi.ChainView }
	if err := json.Unmarshal([]byte(answer.Body), &view); err != nil {
		t.Fatalf("%s: %v", answer.Body, err)
	}
	if want := chainAt(view.Chain.Block, true); !reflect.DeepEqual(view.Chain, want) {
		t.Fatalf("read %+v %+v, want %+v %+v", view.Chain, view.Chain.Note, want, want.Note)
	}
	address, _ := fundingKey(t, dir)
	vault, block := strings.ToLower(pinnedMainnet(t).Contract), "0x"+strconv.FormatUint(view.Chain.Block, 16)
	want := []chainCall{
		{"eth_chainId", "", ""}, {"eth_getBlockByNumber", "latest", ""},
		{"paused", block, vault}, {"eth_getBalance", block, strings.ToLower(address)}, {"notes", block, vault},
	}
	calls := chain.seen()
	for i := range calls {
		calls[i].of = strings.ToLower(calls[i].of)
	}
	if !slices.Equal(calls, want) {
		t.Fatalf("reads %v, want %v", calls, want)
	}
	chain.mu.Lock()
	head := chain.head
	chain.mu.Unlock()
	if head != view.Chain.Block+uint64(len(want))-1 {
		t.Fatalf("head %d after reading block %d", head, view.Chain.Block)
	}
}

func TestCloakPayFailsAChainReadWhole(t *testing.T) {
	tor, _, c := standIns(t)
	chain, ctx := tor.serveChain(), testCtx(t)
	p := startPay(t, ctx, c)
	for _, read := range []string{"eth_chainId", "eth_getBlockByNumber", "paused", "eth_getBalance", "notes"} {
		chain.failing(read)
		answer := viewFrame(t, ctx, p, true)
		var body map[string]any
		if err := json.Unmarshal([]byte(answer.Body), &body); err != nil || answer.Status != http.StatusBadGateway || len(body) != 1 || body["error"] == nil {
			t.Fatalf("%s failing: %d %s", read, answer.Status, answer.Body)
		}
	}
	chain.failing("")
	expectOK(t, viewFrame(t, ctx, p, true))
}

func TestCloakPayAnswersCallsWhileHeld(t *testing.T) {
	tor, companion, c := standIns(t)
	tor.serveChain()
	ctx := testCtx(t)
	p, held, gate := startHeldPending7(t, ctx, companion, c, "Held.")
	calls, stop := context.WithTimeout(ctx, 10*time.Second)
	defer stop()
	wallet := `{"has_note": true, "pending_request": true, "note": {"note_id": 1, "expiry_ts": 1795000000}}`
	expectJSON(t, viewFrame(t, calls, p, false), `{"wallet": `+wallet+`}`)
	expectOK(t, viewFrame(t, calls, p, true))
	if answer := expectOK(t, callFrame(t, calls, p, "GET", "/admin/funding/quote", "")); decoded(t, answer.Body) != nil {
		t.Fatalf("C: %s", answer.Body)
	}
	if s := companion.state(); s.leases != 7 || turnsTaken(p) != 1 {
		t.Fatalf("while held, %d leases and %d turns taken", s.leases, turnsTaken(p))
	}
	close(gate)
	if answer, heard := held.heard(t); answer.Status != http.StatusOK || !slices.Equal(heard, []bool{false}) {
		t.Fatalf("answer: %d %s, after H frames %v", answer.Status, answer.Body, heard)
	}
}

func TestCloakPayTurnsInOrder(t *testing.T) {
	var turns payTurns
	queued := func() int { turns.mu.Lock(); defer turns.mu.Unlock(); return len(turns.queue) }
	end := must(t, turns.take(context.Background()))
	served := make(chan string, 3)
	goes, leave := context.WithCancel(context.Background())
	defer leave()
	for i, name := range []string{"B", "C", "D"} {
		ctx := context.Background()
		if name == "B" {
			ctx = goes
		}
		go func() {
			end, err := turns.take(ctx)
			if err != nil {
				served <- name + " left"
				return
			}
			served <- name
			end()
		}()
		waitFor(t, name+" turn", func() bool { return queued() == i+2 })
	}
	next := func() string {
		select {
		case name := <-served:
			return name
		case <-time.After(10 * time.Second):
			return "nobody"
		}
	}
	leave()
	if got := next(); got != "B left" {
		t.Fatalf("first %s, want B left", got)
	}
	end()
	for _, want := range []string{"C", "D"} {
		if got := next(); got != want {
			t.Fatalf("served %s, want %s", got, want)
		}
	}
	waitFor(t, "queue empty", func() bool { return queued() == 0 })
}

func TestCloakPayWithdrawalFeePreviewDoesNotLock(t *testing.T) {
	tor, _, c := standIns(t)
	chain, ctx, dir := tor.serveChain(), testCtx(t), t.TempDir()
	chain.mu.Lock()
	chain.liveFees, chain.pendingBalance = true, big.NewInt(150_000_000_000_000)
	chain.mu.Unlock()
	answer := expectOK(t, callFrame(t, ctx, startPayIn(t, ctx, c, dir), http.MethodGet, "/cloak/withdrawal/fee", ""))
	var est zkapi.WithdrawalFeeEstimate
	if err := json.Unmarshal([]byte(answer.Body), &est); err != nil {
		t.Fatalf("decode estimate: %v (%s)", err, answer.Body)
	}
	if est.GasLimit != 600_000 || est.BalanceWei != "150000000000000" ||
		est.FeeReserveWei != "1350000000000000" || est.ShortfallWei != "1200000000000000" {
		t.Fatalf("unexpected estimate: %+v", est)
	}
	var saved struct {
		Phase      string          `json:"phase"`
		Withdrawal json.RawMessage `json:"withdrawal"`
	}
	if err := json.Unmarshal(must(t, os.ReadFile(filepath.Join(dir, "funding", "mainnet", "address-funding.json"))), &saved); err != nil {
		t.Fatalf("decode address-funding.json: %v", err)
	}
	if saved.Phase == "withdrawal_pending" || (len(saved.Withdrawal) > 0 && string(saved.Withdrawal) != "null") {
		t.Fatalf("preview mutated withdrawal state: phase=%q withdrawal=%s", saved.Phase, string(saved.Withdrawal))
	}
}
