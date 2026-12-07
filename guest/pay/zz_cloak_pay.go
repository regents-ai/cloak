// cloak-pay: guest-side payer overlaid onto zkapi-clientd.
// Serves host-only vsock frames (R request, H hold, C allowlisted call, V deposit view, A answer)
// over Tor-only routes with per-conversation Tor identities and serialized settlement holds.
package main

import (
	"bytes"
	"context"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net/http"
	"os/signal"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/ethereum/zkapi/zkapi-clientd/internal/config"
	"github.com/ethereum/zkapi/zkapi-clientd/internal/relay"
	"github.com/ethereum/zkapi/zkapi-clientd/internal/server"
	"github.com/ethereum/zkapi/zkapi-clientd/internal/zkapi"
)

const (
	payPort            = 8021
	payHostCID         = 2 // VMADDR_CID_HOST
	payTorRoute        = "tor://127.0.0.1:9050"
	payRequest         = 'R'
	payHeld            = 'H'
	payCall            = 'C'
	payView            = 'V'
	payAnswer          = 'A'
	payMaxFrame        = 16 << 20
	payCompanionBinary = "/opt/zkapi/bin/zkapi-walletd"
)

// payConfig sets Tor as the only route, a fresh provider key per request, the guest companion, and a management token.
func payConfig() (config.Config, error) {
	c, err := config.Default()
	if err != nil {
		return config.Config{}, err
	}
	c.RelayURL = payTorRoute
	c.KeyReuseWindowSeconds = 0
	c.ZKAPI.Binary = payCompanionBinary
	if c.ManagementToken, err = config.Secret(); err != nil {
		return config.Config{}, err
	}
	return c, config.Validate(c)
}

type pay struct {
	api        http.Handler
	key        string
	token      string
	wallet     *zkapi.Client
	funding    *zkapi.FundingHandler
	logger     *log.Logger
	turns      payTurns
	background sync.WaitGroup
}

type payInference struct{ zkInference }
type payHeldKey struct{}

func (p payInference) Complete(ctx context.Context, body json.RawMessage) (*http.Response, error) {
	if err := p.Client.WaitSettled(ctx, ctx.Value(payHeldKey{}).(func(bool) error)); err != nil {
		return nil, err
	}
	return p.zkInference.Complete(ctx, body)
}

func newPay(ctx context.Context, c config.Config, dir string, logger *log.Logger) (*pay, error) {
	client, err := relay.NewClient(c.RelayURL)
	if err != nil {
		return nil, err
	}
	wallet, err := zkapi.New(zkConfig(c, client))
	if err != nil {
		return nil, err
	}
	funding, err := zkapi.NewFundingHandler(wallet, "http://"+c.Listen, filepath.Join(dir, "funding"))
	if err != nil {
		return nil, err
	}
	api, err := server.New(payInference{zkInference{wallet}}, c.APIKey, c.Concurrency)
	if err != nil {
		return nil, err
	}
	api.RequireAPIKey = true
	api.ManagementToken = c.ManagementToken
	api.Admin = http.HandlerFunc(funding.ServeAdminHTTP)
	p := &pay{api: server.LogRequests(api, logger), key: c.APIKey, token: c.ManagementToken, wallet: wallet, funding: funding, logger: logger}
	p.background.Add(2)
	go func() { defer p.background.Done(); monitorSessions(ctx, logger, wallet, 5*time.Second) }()
	go func() { defer p.background.Done(); runAutomaticSettlement(ctx, logger, wallet) }()
	return p, nil
}

func payLife() (context.Context, context.CancelFunc) {
	return signal.NotifyContext(context.Background(), syscall.SIGTERM)
}

type payListener interface {
	Accept() (io.ReadWriteCloser, error)
	Close() error
}

func (p *pay) run(ctx context.Context, listener payListener) error {
	stop := context.AfterFunc(ctx, func() { listener.Close() })
	defer stop()
	var conns sync.WaitGroup
	for {
		conn, err := listener.Accept()
		if err != nil {
			if ctx.Err() == nil {
				return err
			}
			conns.Wait()
			p.background.Wait()
			return nil
		}
		conns.Add(1)
		go func() {
			defer conns.Done()
			defer conn.Close()
			if err := p.serve(ctx, conn); err != nil {
				p.logger.Printf("connection ended with no answer: %s", err)
			}
		}()
	}
}

func payFromHost(cid uint32) bool { return cid == payHostCID }

func payIdentity(identity string) bool {
	decoded, err := hex.DecodeString(identity)
	return err == nil && len(decoded) == 32
}

type payAnswerFrame struct {
	Status int    `json:"status"`
	Body   string `json:"body"`
}

var payRefused = payAnswerFrame{
	Status: http.StatusBadRequest,
	Body:   `{"error":{"message":"The frame needs the request body and the conversation's identity, 64 hex characters.","type":"invalid_frame","code":"invalid_frame","param":null}}`,
}

func payError(status int, message string) payAnswerFrame {
	data, _ := json.Marshal(map[string]string{"error": message})
	return payAnswerFrame{Status: status, Body: string(data)}
}

func jsonAnswer(v any, err error) (payAnswerFrame, error) {
	if err != nil {
		return payError(http.StatusBadGateway, err.Error()), nil
	}
	data, err := json.Marshal(v)
	if err != nil {
		return payAnswerFrame{}, err
	}
	return payAnswerFrame{Status: http.StatusOK, Body: string(data)}, nil
}

type payRoute struct{ method, path string }

var payRoutes = map[payRoute]bool{
	{http.MethodGet, "/admin/funding/address"}:     true,
	{http.MethodPost, "/admin/funding/quote"}:      true,
	{http.MethodPost, "/admin/funding/approve"}:    true,
	{http.MethodPost, "/admin/funding/deposit"}:    true,
	{http.MethodGet, "/admin/withdrawal"}:          true,
	{http.MethodPost, "/admin/withdrawal/quote"}:   true,
	{http.MethodPost, "/admin/withdrawal/approve"}: true,
	{http.MethodPost, "/admin/withdrawal"}:         true,
	{http.MethodGet, "/admin/return"}:              true,
	{http.MethodPost, "/admin/return/quote"}:       true,
	{http.MethodPost, "/admin/return/approve"}:     true,
	{http.MethodPost, "/admin/return"}:             true,
	{http.MethodGet, "/admin/funding/quote"}:       true,
	{http.MethodGet, "/admin/withdrawal/quote"}:    true,
	{http.MethodGet, "/admin/return/quote"}:        true,
	{http.MethodGet, "/v1/models"}:                 true,
}

var (
	payPrices        = payRoute{http.MethodGet, "/cloak/prices"}
	payWithdrawalFee = payRoute{http.MethodGet, "/cloak/withdrawal/fee"}
)

func (p *pay) prices(ctx context.Context) (payAnswerFrame, error) {
	prices, err := p.wallet.ModelPrices(ctx)
	return jsonAnswer(map[string]any{"data": prices}, err)
}

func (p *pay) withdrawalFee(ctx context.Context) (payAnswerFrame, error) {
	estimate, err := p.funding.EstimateWithdrawalFee(ctx)
	return jsonAnswer(estimate, err)
}

func (p *pay) serve(ctx context.Context, conn io.ReadWriter) error {
	kind, payload, err := readPayFrame(conn)
	if err != nil {
		return err
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	go func() { _, _ = conn.Read(make([]byte, 1)); cancel() }()
	var answer payAnswerFrame
	switch kind {
	case payRequest:
		answer, err = p.request(ctx, conn, payload)
	case payCall:
		answer, err = p.call(ctx, payload)
	case payView:
		answer, err = p.view(ctx, payload)
	default:
		return errors.New("the first frame is not a request, a call or a read")
	}
	if err != nil {
		return err
	}
	data, err := json.Marshal(answer)
	if err != nil {
		return err
	}
	return writePayFrame(conn, payAnswer, data)
}

func payDecode(payload []byte, v any) error {
	decoder := json.NewDecoder(bytes.NewReader(payload))
	decoder.DisallowUnknownFields()
	return decoder.Decode(v)
}

func (p *pay) request(ctx context.Context, conn io.Writer, payload []byte) (payAnswerFrame, error) {
	var request struct {
		Identity string `json:"identity"`
		Body     string `json:"body"`
	}
	if payDecode(payload, &request) != nil || !payIdentity(request.Identity) {
		return payRefused, nil
	}
	end, err := p.turns.take(ctx)
	if err != nil {
		return payAnswerFrame{}, err
	}
	defer end()
	held := func(h bool) error { return writePayFrame(conn, payHeld, fmt.Appendf(nil, `{"held":%t}`, h)) }
	ctx = context.WithValue(zkapi.WithConversation(ctx, request.Identity), payHeldKey{}, held)
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, "/v1/chat/completions", strings.NewReader(request.Body))
	if err != nil {
		return payAnswerFrame{}, err
	}
	req.Header.Set("Content-Type", "application/json")
	return p.serveAPI(req)
}

func (p *pay) call(ctx context.Context, payload []byte) (payAnswerFrame, error) {
	var call struct {
		Method string `json:"method"`
		Path   string `json:"path"`
		Body   string `json:"body"`
	}
	if payDecode(payload, &call) != nil {
		return payError(http.StatusBadRequest, "the call does not read"), nil
	}
	route := payRoute{call.Method, call.Path}
	if route == payPrices {
		return p.prices(ctx)
	}
	if route == payWithdrawalFee {
		return p.withdrawalFee(ctx)
	}
	if !payRoutes[route] {
		return payError(http.StatusNotFound, "unknown route"), nil
	}
	req, err := http.NewRequestWithContext(ctx, call.Method, call.Path, strings.NewReader(call.Body))
	if err != nil {
		return payAnswerFrame{}, err
	}
	req.Header.Set("X-OA-Management-Token", p.token)
	if call.Method == http.MethodPost {
		req.Header.Set("Content-Type", "application/json")
	}
	return p.serveAPI(req)
}

type payWallet struct {
	HasNote        bool           `json:"has_note"`
	PendingRequest bool           `json:"pending_request"`
	Note           *payWalletNote `json:"note,omitempty"`
}

type payWalletNote struct {
	NoteID   uint32 `json:"note_id"`
	ExpiryTs uint64 `json:"expiry_ts"`
}

type payDeposit struct {
	Wallet payWallet        `json:"wallet"`
	Chain  *zkapi.ChainView `json:"chain,omitempty"`
}

func (p *pay) view(ctx context.Context, payload []byte) (payAnswerFrame, error) {
	var view struct {
		Chain bool `json:"chain"`
	}
	if payDecode(payload, &view) != nil {
		return payError(http.StatusBadRequest, "the read does not read"), nil
	}
	dep, err := p.deposit(ctx, view.Chain)
	return jsonAnswer(dep, err)
}

func (p *pay) deposit(ctx context.Context, chain bool) (payDeposit, error) {
	status, err := p.wallet.WalletStatus(ctx)
	if err != nil {
		return payDeposit{}, err
	}
	var deposit payDeposit
	if err := json.Unmarshal(status, &deposit.Wallet); err != nil {
		return payDeposit{}, err
	}
	if chain {
		var note *uint32
		if deposit.Wallet.Note != nil {
			note = &deposit.Wallet.Note.NoteID
		}
		view, err := p.funding.ReadChain(ctx, note)
		if err != nil {
			return payDeposit{}, err
		}
		deposit.Chain = &view
	}
	return deposit, nil
}

type payTurns struct {
	mu    sync.Mutex
	queue []chan struct{}
}

func (t *payTurns) take(ctx context.Context) (func(), error) {
	mine := make(chan struct{})
	t.mu.Lock()
	t.queue = append(t.queue, mine)
	if len(t.queue) == 1 {
		close(mine)
	}
	t.mu.Unlock()
	leave := func() {
		t.mu.Lock()
		defer t.mu.Unlock()
		i := slices.Index(t.queue, mine)
		t.queue = slices.Delete(t.queue, i, i+1)
		if i == 0 && len(t.queue) > 0 {
			close(t.queue[0])
		}
	}
	select {
	case <-mine:
		return leave, nil
	case <-ctx.Done():
		leave()
		return nil, ctx.Err()
	}
}

func (p *pay) serveAPI(req *http.Request) (answer payAnswerFrame, err error) {
	req.Header.Set("Authorization", "Bearer "+p.key)
	w := &payWriter{header: http.Header{}}
	defer func() {
		if r := recover(); r != nil {
			if r != http.ErrAbortHandler {
				panic(r)
			}
			err = errors.New("the answer broke off")
		}
	}()
	p.api.ServeHTTP(w, req)
	if w.over {
		return payAnswerFrame{}, errors.New("the answer is larger than a frame")
	}
	return payAnswerFrame{Status: w.status, Body: w.body.String()}, nil
}

type payWriter struct {
	header http.Header
	status int
	body   bytes.Buffer
	over   bool
}

func (w *payWriter) Header() http.Header { return w.header }
func (w *payWriter) Flush()              {}
func (w *payWriter) WriteHeader(status int) {
	if w.status == 0 {
		w.status = status
	}
}
func (w *payWriter) Write(data []byte) (int, error) {
	w.WriteHeader(http.StatusOK)
	if w.body.Len()+len(data) > payMaxFrame {
		w.over = true
		return 0, errors.New("the answer is larger than a frame")
	}
	return w.body.Write(data)
}

func readPayFrame(r io.Reader) (byte, []byte, error) {
	var head [5]byte
	if _, err := io.ReadFull(r, head[:]); err != nil {
		return 0, nil, err
	}
	length := binary.BigEndian.Uint32(head[1:])
	if length > payMaxFrame {
		return 0, nil, errors.New("frame too large")
	}
	payload := make([]byte, length)
	if _, err := io.ReadFull(r, payload); err != nil {
		return 0, nil, err
	}
	return head[0], payload, nil
}

func writePayFrame(w io.Writer, kind byte, payload []byte) error {
	if len(payload) > payMaxFrame {
		return errors.New("frame too large")
	}
	frame := make([]byte, 5, 5+len(payload))
	frame[0] = kind
	binary.BigEndian.PutUint32(frame[1:], uint32(len(payload)))
	_, err := w.Write(append(frame, payload...))
	return err
}
