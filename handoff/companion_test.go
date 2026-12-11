package main

import (
	"bufio"
	"bytes"
	"context"
	"crypto/ecdsa"
	"crypto/ed25519"
	"crypto/elliptic"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"crypto/x509"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func strPtr(s string) *string { return &s }

func doReq(srv *server, bearer, method, path string, body any) *httptest.ResponseRecorder {
	var r io.Reader
	if body != nil {
		b, ok := body.([]byte)
		if !ok {
			b, _ = json.Marshal(body)
		}
		r = bytes.NewReader(b)
	}
	req := httptest.NewRequest(method, path, r)
	if bearer != "" {
		req.Header.Set("Authorization", "Bearer "+bearer)
	}
	rec := httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	return rec
}

func wantStatus(t *testing.T, rec *httptest.ResponseRecorder, want int) *httptest.ResponseRecorder {
	t.Helper()
	if rec.Code != want {
		t.Fatalf("expected %d, got %d: %s", want, rec.Code, rec.Body.String())
	}
	return rec
}

func asyncReq(srv *server, bearer, method, path string, body any) <-chan *httptest.ResponseRecorder {
	ch := make(chan *httptest.ResponseRecorder, 1)
	go func() { ch <- doReq(srv, bearer, method, path, body) }()
	return ch
}

func mustControl(t *testing.T, srv *server, c command) any {
	t.Helper()
	res, err := srv.control(c)
	if err != nil {
		t.Fatalf("%s failed: %v", c.Command, err)
	}
	return res
}

func pollCompanionNext(t *testing.T, srv *server, wantOp string) string {
	t.Helper()
	for range 50 {
		b, _ := json.Marshal(mustControl(t, srv, command{Command: "companion-next"}))
		var d struct {
			Request *companionRequest `json:"request"`
		}
		_ = json.Unmarshal(b, &d)
		if d.Request != nil && (wantOp == "" || d.Request.Operation == wantOp) {
			return d.Request.Ticket
		}
		time.Sleep(5 * time.Millisecond)
	}
	t.Fatalf("desktop host never received %q request", wantOp)
	return ""
}

func replyCompanion(t *testing.T, srv *server, ticket string, code int, payload any) {
	t.Helper()
	b, _ := json.Marshal(payload)
	mustControl(t, srv, command{Command: "companion-reply", ID: ticket, CompanionResponse: &companionResponse{Code: code, Body: b}})
}

func newTestServer(t *testing.T, name string) (*server, string) {
	t.Helper()
	key := make([]byte, 32)
	_, _ = rand.Read(key)
	storePath := filepath.Join(t.TempDir(), "handoff.sealed")
	st, err := openStorage(storePath, key)
	if err != nil {
		t.Fatal(err)
	}
	return newServer(st, name), storePath
}

func newTestPairedSignedServer(t *testing.T) (*server, string, ed25519.PrivateKey, string) {
	t.Helper()
	srv, storePath := newTestServer(t, "Studio MacBook Pro")
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	inv := mustControl(t, srv, command{
		Command: "invite", LAN: "http://192.168.1.42:17654", Server: "https://studio-mbp.tailnet.ts.net:8443",
		Bonjour: "Studio MacBook Pro", Fingerprint: "0123456789abcdef",
	}).(map[string]string)["invite"]
	deviceToken := token()
	wantStatus(t, doReq(srv, inv, "POST", "/v1/pair", map[string]string{
		"name": "Companion iPhone", "token": deviceToken, "publicKey": base64.StdEncoding.EncodeToString(pub),
	}), 202)
	mustControl(t, srv, command{Command: "approve", ID: mustControl(t, srv, command{Command: "status"}).(status).RequestID})
	return srv, deviceToken, priv, storePath
}

func newTestPairedServer(t *testing.T) (*server, string, string) {
	t.Helper()
	srv, tok, _, storePath := newTestPairedSignedServer(t)
	return srv, tok, storePath
}

func verifySignature(t *testing.T, bearerToken string, body []byte, header string) {
	t.Helper()
	key := sha256.Sum256([]byte("cloak-companion-sig-v1:" + digest(bearerToken)))
	mac := hmac.New(sha256.New, key[:])
	_, _ = mac.Write(body)
	if want := "hmac-sha256=" + hex.EncodeToString(mac.Sum(nil)); header != want {
		t.Fatalf("signature mismatch: got %q, want %q", header, want)
	}
}

func sampleWalletSummary(profile string) *walletSummary {
	w := &walletSummary{
		Version: 1, GeneratedAt: "2026-12-06T23:30:00Z", DeviceName: "Studio MacBook Pro",
		SecurityProfile: profile, FormattedTotalUSD: "$0.00",
		Boundless: boundlessWalletSummary{Status: "disabled", ChainID: 4217, Network: "Tempo", Asset: "USDC.e"},
		Surplus:   surplusWalletSummary{Status: "disabled", BillingMode: "wallet", ChainID: 8453, Network: "Base", Asset: "USDC"},
		Venice:    veniceWalletSummary{Status: "disabled", BillingMode: "wallet", ChainID: 8453, Network: "Base", Asset: "USDC"},
		Arc:       arcBridgeSummary{Status: "disabled", ChainID: 5042, Network: "Arc", Asset: "USDC"},
		Shielded:  shieldedWalletSummary{Status: "locked", Network: "Ethereum", ChainID: 1, TorPosture: "offline"},
	}
	if profile == "localOnly" || profile == "anonCloud" {
		return w
	}
	w.TotalSpendableMicroUSD, w.FormattedTotalUSD = 16_000_000, "$16.00"
	w.Boundless = boundlessWalletSummary{Status: "ready", ChainID: 4217, Network: "Tempo", Asset: "USDC.e", DepositAddress: strPtr("0x1111111111111111111111111111111111111111"), WalletBalanceMicroUSD: 1_000_000, ActiveDepositMicroUSD: 4_250_000, TotalMicroUSD: 5_250_000, CanRefill: true}
	w.Surplus = surplusWalletSummary{Status: "ready", BillingMode: "wallet", ChainID: 8453, Network: "Base", Asset: "USDC", DepositAddress: strPtr("0x2222222222222222222222222222222222222222"), WalletBalanceMicroUSD: 2_500_000, TotalMicroUSD: 2_500_000, CanRefill: true}
	w.Venice = veniceWalletSummary{Status: "ready", BillingMode: "wallet", ChainID: 8453, Network: "Base", Asset: "USDC", DepositAddress: strPtr("0x3333333333333333333333333333333333333333"), WalletBalanceMicroUSD: 2_250_000, USDCreditMicroUSD: 3_500_000, TotalMicroUSD: 5_750_000, CanRefill: true}
	w.Arc = arcBridgeSummary{Status: "idle", ChainID: 5042, Network: "Arc", Asset: "USDC", DepositAddress: strPtr("0x4444444444444444444444444444444444444444"), ERC20BalanceMicroUSD: 2_500_000, TotalMicroUSD: 2_500_000, BridgeAvailable: true, CanRefill: true}
	w.Shielded = shieldedWalletSummary{Status: "ready", Network: "Ethereum", ChainID: 1, TorPosture: "connected", NoteCount: 2, ShieldedBalanceText: strPtr("0.25 ETH"), IsAvailable: true}
	return w
}

func sampleGuardianBundle() *guardianBundle {
	env := vaultEnvelope{
		Format: vaultFormatName, Version: 1, KDF: vaultKDFName, Rounds: 600_000,
		SaltBase64:       base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{0x42}, 32)),
		CiphertextBase64: base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{0xab}, 64)),
	}
	return &guardianBundle{
		SchemaVersion: 1, BundleID: "550e8400-e29b-41d4-a716-446655440000",
		DeviceName: "Studio MacBook Pro", CreatedAt: "2026-12-06T23:30:00Z",
		WalletKinds: []string{"venice", "surplus", "tempo", "arc"},
		WalletAddresses: map[string]string{
			"venice": "0x3333333333333333333333333333333333333333", "surplus": "0x2222222222222222222222222222222222222222",
			"tempo": "0x1111111111111111111111111111111111111111", "arc": "0x4444444444444444444444444444444444444444",
		},
		EnvelopeSHA256: computeVaultEnvelopeSHA256(env), Envelope: env,
	}
}

func TestPairingPayloadLANAndTailscale(t *testing.T) {
	srv, _ := newTestServer(t, "Studio Mac")
	m := mustControl(t, srv, command{
		Command: "invite", LAN: "http://192.168.10.5:17654", Server: "https://studio.tail1234.ts.net:8443",
		Bonjour: "Studio Mac", Fingerprint: "abcdef0123456789",
	}).(map[string]string)
	parsed, err := url.Parse(m["url"])
	if err != nil || parsed.Scheme != "regentsmobile" || parsed.Host != "cloak-pair" {
		t.Fatalf("unexpected pairing url %q: %v", m["url"], err)
	}
	q := parsed.Query()
	if q.Get("v") != "2" || q.Get("lan") != "http://192.168.10.5:17654" ||
		q.Get("server") != "https://studio.tail1234.ts.net:8443" ||
		q.Get("bonjour") != "Studio Mac" || q.Get("fp") != "abcdef0123456789" || q.Get("invite") == "" || m["qrPNG"] == "" {
		t.Fatalf("missing expected pairing params/qr: %v", q)
	}
	mustControl(t, srv, command{Command: "invite", LAN: "http://studio-mac.local:17654"})
	for _, bad := range []command{
		{Command: "invite", LAN: "http://8.8.8.8:17654"},
		{Command: "invite", Server: "https://evil.example.com:8443"},
		{Command: "invite", LAN: "http://10.0.0.5:17654", Fingerprint: "not-hex"},
	} {
		if _, err := srv.control(bad); err == nil {
			t.Fatalf("expected rejection for %+v", bad)
		}
	}
}

func TestWalletsSummarySignedAndRedacted(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)
	wantStatus(t, doReq(srv, "", "GET", "/v1/wallets/summary", nil), 401)
	req := httptest.NewRequest("GET", "/v1/wallets/summary", nil)
	req.Header.Set("Origin", "https://evil.example")
	req.Header.Set("Authorization", "Bearer "+tok)
	rec := httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	wantStatus(t, rec, 403)

	for i, mutate := range []func(*walletSummary){
		func(w *walletSummary) {
			w.Shielded.ShieldedBalanceText = strPtr("0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
		},
		func(w *walletSummary) { w.DeviceName = "/Users/alice/secret" },
		func(w *walletSummary) { w.SecurityProfile = "localOnly" },
		func(w *walletSummary) { w.Venice.DepositAddress = strPtr("not-an-evm-address") },
	} {
		bad := sampleWalletSummary("privateCloud")
		mutate(bad)
		if _, err := srv.control(command{Command: "wallets-summary-set", WalletSummary: bad}); err == nil {
			t.Fatalf("expected redaction/validation failure for case %d", i)
		}
	}

	mustControl(t, srv, command{Command: "wallets-summary-set", WalletSummary: sampleWalletSummary("privateCloud")})
	for _, path := range []string{"/v1/wallets/summary", "/wallets/summary"} {
		rec := wantStatus(t, doReq(srv, tok, "GET", path, nil), 200)
		verifySignature(t, tok, rec.Body.Bytes(), rec.Header().Get("X-Cloak-Signature"))
		var got walletSummary
		if err := strict(bytes.NewReader(rec.Body.Bytes()), &got); err != nil || got.TotalSpendableMicroUSD != 16_000_000 || got.Venice.DepositAddress == nil {
			t.Fatalf("unexpected summary (%v): %+v", err, got)
		}
	}
	mustControl(t, srv, command{Command: "wallets-summary-set", WalletSummary: sampleWalletSummary("localOnly")})
}

func TestApprovalsStateMachine(t *testing.T) {
	srv, tok, priv, _ := newTestPairedSignedServer(t)
	now := time.Date(2026, 12, 6, 23, 30, 0, 0, time.UTC)
	srv.clock = func() time.Time { return now }

	if _, err := srv.control(command{Command: "approval-create", Approval: &approvalCreateInput{
		ID: "11111111-1111-1111-1111-111111111111", Kind: "arc_bridge", Title: "Bridge $150 USDC",
		Summary: "Arc to Base", AmountMicroUSD: 150_000_000, FormattedAmount: "$150.00 USDC",
		SourceRail: "arc", DestinationRail: "base", Reason: "Loaded from /Users/alice/vault",
	}}); err == nil {
		t.Fatal("expected local path leak in approval to be rejected")
	}

	created := mustControl(t, srv, command{Command: "approval-create", Approval: &approvalCreateInput{
		ID: "11111111-1111-1111-1111-111111111111", Kind: "arc_bridge", Title: "Bridge $150.00 USDC via Arc",
		Summary: "Move $150.00 USDC from Arc Mainnet to Base.", AmountMicroUSD: 150_000_000, FormattedAmount: "$150.00 USDC",
		SourceRail: "arc", DestinationRail: "base", DestinationAddress: strPtr("0x3333333333333333333333333333333333333333"),
		Reason: "Exceeds daily auto-approve cap ($50.00)", TTLSeconds: 300,
	}}).(*approvalRecord)
	if created.Status != "pending" || !validToken(created.ChallengeNonce) {
		t.Fatalf("unexpected created approval: %+v", created)
	}
	if rec := wantStatus(t, doReq(srv, tok, "GET", "/v1/approvals/pending", nil), 200); !strings.Contains(rec.Body.String(), created.ID) {
		t.Fatalf("missing pending approval: %s", rec.Body.String())
	}

	sig := base64.StdEncoding.EncodeToString(ed25519.Sign(priv, []byte(created.ID+"|"+created.ChallengeNonce+"|approved")))
	good := approvalDecisionRequest{Decision: "approved", ChallengeNonce: created.ChallengeNonce, BiometricVerified: true, DecidedByDevice: "Companion iPhone", Signature: &sig}
	wantStatus(t, doReq(srv, tok, "POST", "/v1/approvals/"+created.ID+"/decision", approvalDecisionRequest{Decision: "approved", ChallengeNonce: created.ChallengeNonce, DecidedByDevice: "Companion iPhone"}), 400)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/approvals/"+created.ID+"/decision", approvalDecisionRequest{Decision: "approved", ChallengeNonce: token(), BiometricVerified: true, DecidedByDevice: "Companion iPhone", Signature: &sig}), 403)
	wantStatus(t, doReq(srv, tok, "POST", "/approvals/"+created.ID+"/decision", good), 200)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/approvals/"+created.ID+"/decision", good), 409)

	expRec := mustControl(t, srv, command{Command: "approval-create", Approval: &approvalCreateInput{
		ID: "22222222-2222-2222-2222-222222222222", Kind: "shielded_withdrawal", Title: "Withdraw 0.5 ETH",
		Summary: "Shielded pool withdrawal", AmountMicroUSD: 1_200_000_000, FormattedAmount: "0.50 ETH",
		SourceRail: "shielded", DestinationRail: "ethereum", Reason: "Shielded withdrawal always requires Face ID co-sign", TTLSeconds: 60,
	}}).(*approvalRecord)
	now = now.Add(61 * time.Second)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/approvals/"+expRec.ID+"/decision", approvalDecisionRequest{Decision: "approved", ChallengeNonce: expRec.ChallengeNonce, BiometricVerified: true, DecidedByDevice: "Companion iPhone"}), 410)
}

func TestGuardianBundleIntegrityAndSignature(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)
	if rec := wantStatus(t, doReq(srv, tok, "GET", "/v1/vault/guardian-bundle", nil), 404); !strings.Contains(rec.Body.String(), "no_guardian_bundle") {
		t.Fatalf("unexpected 404 body: %s", rec.Body.String())
	}
	tampered, weak := sampleGuardianBundle(), sampleGuardianBundle()
	tampered.EnvelopeSHA256 = strings.Repeat("0", 64)
	weak.Envelope.Rounds = 1000
	weak.EnvelopeSHA256 = computeVaultEnvelopeSHA256(weak.Envelope)
	for _, bad := range []*guardianBundle{tampered, weak} {
		if _, err := srv.control(command{Command: "vault-guardian-set", GuardianBundle: bad}); err == nil {
			t.Fatal("expected invalid guardian bundle to be rejected")
		}
	}
	mustControl(t, srv, command{Command: "vault-guardian-set", GuardianBundle: sampleGuardianBundle()})
	for _, path := range []string{"/v1/vault/guardian-bundle", "/vault/guardian-bundle"} {
		rec := wantStatus(t, doReq(srv, tok, "GET", path, nil), 200)
		if strings.Contains(rec.Body.String(), "privateKey") {
			t.Fatal("guardian bundle must never contain plaintext private keys")
		}
		verifySignature(t, tok, rec.Body.Bytes(), rec.Header().Get("X-Cloak-Signature"))
	}
	mustControl(t, srv, command{Command: "revoke"})
	if srv.store.data.GuardianBundle != nil {
		t.Fatal("expected revoke to clear guardian bundle")
	}
}

func TestChatTurnBrokerAndFolderAuthorization(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)
	sharedFolder, unsharedFolder := strings.Repeat("a", 64), strings.Repeat("b", 64)
	mustControl(t, srv, command{Command: "share-folder", ID: srv.store.data.Device.Hash, FolderID: sharedFolder, Shared: true})
	wantStatus(t, doReq(srv, tok, "POST", "/v1/chat/turn", chatTurnRequest{
		TurnID: "33333333-3333-3333-3333-333333333333", Prompt: "Read unshared folder", SharedFolderIDs: []string{unsharedFolder},
	}), 403)

	turnID := "44444444-4444-4444-4444-444444444444"
	done := asyncReq(srv, tok, "POST", "/chat/turn", chatTurnRequest{TurnID: turnID, Prompt: "Summarize notes", SharedFolderIDs: []string{sharedFolder}})
	replyCompanion(t, srv, pollCompanionNext(t, srv, ""), 200, chatTurnResponse{
		TurnID: turnID, ThreadID: turnID, Answer: "Architecture summary from local Gemma.",
		Model: "gemma-4-e4b-it (Local)", Route: "cloak_mac_local", SecurityProfile: "localOnly",
		GroundedFolderNames: []string{"Architecture"}, LatencyMs: 410, CompletedAt: "2026-12-06T23:31:00Z",
	})
	w := wantStatus(t, <-done, 200)
	var resp chatTurnResponse
	if strict(bytes.NewReader(w.Body.Bytes()), &resp) != nil || resp.Route != "cloak_mac_local" || resp.Answer != "Architecture summary from local Gemma." {
		t.Fatalf("unexpected chat/turn response: %s", w.Body.String())
	}
}

func TestWalletsSummaryLiveBrokerFallbackAndChatPathLeakRejection(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)

	summaryDone := asyncReq(srv, tok, "GET", "/v1/wallets/summary", nil)
	replyCompanion(t, srv, pollCompanionNext(t, srv, "wallets-summary"), 200, sampleWalletSummary("privateCloud"))
	sw := wantStatus(t, <-summaryDone, 200)
	verifySignature(t, tok, sw.Body.Bytes(), sw.Header().Get("X-Cloak-Signature"))

	turnID := "55555555-5555-5555-5555-555555555555"
	chatDone := asyncReq(srv, tok, "POST", "/v1/chat/turn", chatTurnRequest{TurnID: turnID, Prompt: "Hello"})
	replyCompanion(t, srv, pollCompanionNext(t, srv, "chat-turn"), 200, chatTurnResponse{
		TurnID: turnID, ThreadID: turnID, Answer: "Answer", Model: "gemma-4", Route: "cloak_mac_local",
		SecurityProfile: "localOnly", GroundedFolderNames: []string{"/Users/alice/Documents"}, LatencyMs: 100, CompletedAt: "2026-12-06T23:31:00Z",
	})
	wantStatus(t, <-chatDone, 500)

	cancelID := "66666666-6666-6666-6666-666666666666"
	created := mustControl(t, srv, command{Command: "approval-create", Approval: &approvalCreateInput{
		ID: cancelID, Kind: "spend_cap_override", Title: "Spend $60", Summary: "Top-up above cap",
		AmountMicroUSD: 60_000_000, FormattedAmount: "$60.00", SourceRail: "base", DestinationRail: "venice", Reason: "Above daily cap",
	}}).(*approvalRecord)
	mustControl(t, srv, command{Command: "approval-cancel", ID: cancelID})
	wantStatus(t, doReq(srv, tok, "POST", "/v1/approvals/"+cancelID+"/decision", approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: created.ChallengeNonce, BiometricVerified: true, DecidedByDevice: "iPhone",
	}), 409)
}

func TestCompanionRejectsWindowsAndLinuxPathLeaks(t *testing.T) {
	for _, sample := range []string{
		`C:\Users\alice\AppData\Local\RegentsCloak\wallet.json`,
		`{"deviceName":"C:\\Users\\alice\\Desktop"}`,
		`{"deviceName":"C:/ProgramData/RegentsCloak"}`,
		`{"deviceName":"/home/alice/.config/regents-cloak"}`,
		`{"deviceName":"/root/.local/share/regents-cloak"}`,
	} {
		if !containsForbiddenLeak(sample) {
			t.Fatalf("expected leak guard to reject %q", sample)
		}
	}
	for _, badName := range []string{`C:\Users\alice\PC`, `/home/alice/workstation`} {
		s := sampleWalletSummary("privateCloud")
		s.DeviceName = badName
		if _, err := validateWalletSummary(s); err == nil {
			t.Fatalf("expected validateWalletSummary to reject deviceName %q", badName)
		}
	}
	turnID := "77777777-7777-7777-7777-777777777777"
	for _, badModel := range []string{`C:\Users\alice\models\qwen.gguf`, `/home/alice/models/qwen.gguf`} {
		body, _ := json.Marshal(chatTurnResponse{
			TurnID: turnID, ThreadID: turnID, Answer: "Answer", Model: badModel, Route: "cloak_mac_local",
			SecurityProfile: "localOnly", GroundedFolderNames: []string{}, LatencyMs: 42, CompletedAt: "2026-12-06T23:45:00Z",
		})
		if _, err := validateChatTurnResponse(body, turnID); err == nil {
			t.Fatalf("expected validateChatTurnResponse to reject model %q", badModel)
		}
	}
}

func sampleControlStatus(profile string, appsPaused bool, darkbloomStatus string) remoteControlStatus {
	model := "Qwen 3.8 27B"
	earned := "$3.40"
	return remoteControlStatus{
		Version: 1, Platform: desktopPlatform(), DeviceName: "Sean Studio",
		SecurityProfile: profile, AppsPaused: appsPaused, ConnectedAppCount: 2,
		Earn: earnStatus{Providers: []earnProviderStatus{
			{
				ID: "darkbloom", Name: "Darkbloom", Status: darkbloomStatus, CanControl: true,
				ActiveModel: &model, PausedByQoS: false, RequestsServed: 48, FormattedEarnedUSD: &earned,
				Settlement: "0% Regents cut · EigenLayer", Detail: "Serving idle compute",
			},
			{
				ID: "antseed", Name: "Antseed", Status: "coming_soon", CanControl: false,
				Settlement: "P2P USDC on Base", Detail: "Peer-to-peer inference marketplace",
			},
		}},
		UpdatedAt: "2026-12-07T19:00:00Z",
	}
}

func TestControlStatusAppsEarnAndFailClosedEmergencyLock(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)

	// GET /v1/device includes cross-platform field
	devW := wantStatus(t, doReq(srv, tok, "GET", "/v1/device", nil), 200)
	var dev map[string]string
	if err := json.Unmarshal(devW.Body.Bytes(), &dev); err != nil || dev["platform"] != desktopPlatform() {
		t.Fatalf("expected platform %q in /v1/device, got %s", desktopPlatform(), devW.Body.String())
	}

	// GET /v1/control/status returns HMAC-signed redacted status
	stDone := asyncReq(srv, tok, "GET", "/v1/control/status", nil)
	replyCompanion(t, srv, pollCompanionNext(t, srv, "control-status"), 200, sampleControlStatus("privateCloud", false, "serving"))
	stW := wantStatus(t, <-stDone, 200)
	verifySignature(t, tok, stW.Body.Bytes(), stW.Header().Get("X-Cloak-Signature"))

	// POST /v1/control/apps toggles Cloak Incognito pause
	pauseDone := asyncReq(srv, tok, "POST", "/v1/control/apps", controlAppsRequest{Paused: true})
	replyCompanion(t, srv, pollCompanionNext(t, srv, "control-apps"), 200, sampleControlStatus("privateCloud", true, "serving"))
	pauseW := wantStatus(t, <-pauseDone, 200)
	verifySignature(t, tok, pauseW.Body.Bytes(), pauseW.Header().Get("X-Cloak-Signature"))

	// POST /v1/control/earn validates provider & action and proxies Darkbloom/Antseed control
	wantStatus(t, doReq(srv, tok, "POST", "/v1/control/earn", controlEarnRequest{Provider: "unknown", Action: "start"}), 400)
	earnDone := asyncReq(srv, tok, "POST", "/v1/control/earn", controlEarnRequest{Provider: "darkbloom", Action: "stop"})
	replyCompanion(t, srv, pollCompanionNext(t, srv, "control-earn"), 200, sampleControlStatus("privateCloud", true, "stopped"))
	earnW := wantStatus(t, <-earnDone, 200)
	verifySignature(t, tok, earnW.Body.Bytes(), earnW.Header().Get("X-Cloak-Signature"))

	// POST /v1/control/security-profile strictly rejects weakening profiles (fail-closed)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/control/security-profile", controlSecurityProfileRequest{SecurityProfile: "privateCloud"}), 403)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/control/security-profile", controlSecurityProfileRequest{SecurityProfile: "anonCloud"}), 403)
	lockDone := asyncReq(srv, tok, "POST", "/v1/control/security-profile", controlSecurityProfileRequest{SecurityProfile: "localOnly"})
	replyCompanion(t, srv, pollCompanionNext(t, srv, "control-security-profile"), 200, sampleControlStatus("localOnly", true, "stopped"))
	lockW := wantStatus(t, <-lockDone, 200)
	verifySignature(t, tok, lockW.Body.Bytes(), lockW.Header().Get("X-Cloak-Signature"))

	// Redaction check rejects local filesystem leaks in control status
	bad := sampleControlStatus("privateCloud", false, "serving")
	bad.DeviceName = "/Users/alice/MacStudio"
	badBytes, _ := json.Marshal(bad)
	if _, err := validateControlStatus(badBytes); err == nil {
		t.Fatalf("expected validateControlStatus to reject leaked filesystem path")
	}
}

func TestControlAuthOrderingApprovalSignaturePinningAndPlatformRoutes(t *testing.T) {
	// 1. Unauthenticated /v1/control/* returns 401 BEFORE payload/profile checks
	srv, _ := newTestServer(t, "Workstation")
	wantStatus(t, doReq(srv, "", "POST", "/v1/control/security-profile", controlSecurityProfileRequest{SecurityProfile: "privateCloud"}), 401)
	wantStatus(t, doReq(srv, "", "POST", "/v1/control/earn", controlEarnRequest{Provider: "bad", Action: "bad"}), 401)
	wantStatus(t, doReq(srv, "", "POST", "/v1/control/apps", []byte("{invalid")), 401)

	// 2. SPKI pin validation and pairing URL embedding
	pinBytes := sha256.Sum256([]byte("test-spki"))
	pinStr := "sha256/" + base64.StdEncoding.EncodeToString(pinBytes[:])
	if _, err := srv.control(command{Command: "invite", LAN: "http://192.168.1.9:17654", SPKIPin: "bad-pin"}); err == nil {
		t.Fatal("expected invalid SPKI pin to be rejected")
	}
	invRes := mustControl(t, srv, command{
		Command: "invite", LAN: "http://192.168.1.9:17654", SPKIPin: pinStr,
	}).(map[string]string)
	parsedURL, err := url.Parse(invRes["url"])
	if err != nil || parsedURL.Query().Get("spki") != pinStr {
		t.Fatalf("expected spki pin in pairing URL, got %q", invRes["url"])
	}

	// 3. Pair with Ed25519 device public key & enforce cryptographic approval signatures
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	devToken := token()
	wantStatus(t, doReq(srv, invRes["invite"], "POST", "/v1/pair", map[string]string{
		"name": "Signed iPhone", "token": devToken, "publicKey": base64.StdEncoding.EncodeToString(pub),
	}), 202)
	mustControl(t, srv, command{Command: "approve", ID: mustControl(t, srv, command{Command: "status"}).(status).RequestID})

	created := mustControl(t, srv, command{Command: "approval-create", Approval: &approvalCreateInput{
		ID: "88888888-8888-8888-8888-888888888888", Kind: "shielded_withdrawal", Title: "Withdraw 1 ETH",
		Summary: "Private withdrawal", AmountMicroUSD: 2_500_000_000, FormattedAmount: "1.00 ETH",
		SourceRail: "shielded", DestinationRail: "base", Reason: "Biometric co-sign", TTLSeconds: 300,
	}}).(*approvalRecord)

	// Unsigned decision rejected when device key is registered
	wantStatus(t, doReq(srv, devToken, "POST", "/v1/approvals/"+created.ID+"/decision", approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: created.ChallengeNonce, BiometricVerified: true, DecidedByDevice: "Signed iPhone",
	}), 403)
	// Forged signature rejected
	forged := base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{0x42}, ed25519.SignatureSize))
	wantStatus(t, doReq(srv, devToken, "POST", "/v1/approvals/"+created.ID+"/decision", approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: created.ChallengeNonce, BiometricVerified: true, DecidedByDevice: "Signed iPhone", Signature: &forged,
	}), 403)
	// Valid Ed25519 signature over approvalId|challengeNonce|decision accepted
	sig := base64.StdEncoding.EncodeToString(ed25519.Sign(priv, []byte(created.ID+"|"+created.ChallengeNonce+"|approved")))
	wantStatus(t, doReq(srv, devToken, "POST", "/v1/approvals/"+created.ID+"/decision", approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: created.ChallengeNonce, BiometricVerified: true, DecidedByDevice: "Signed iPhone", Signature: &sig,
	}), 200)

	// 4. Platform-aware local chat route labels accepted (backwards compatible)
	turnID := "99999999-9999-9999-9999-999999999999"
	for _, route := range []string{"cloak_mac_local", "cloak_windows_local", "cloak_linux_local", "cloak_desktop_local"} {
		body, _ := json.Marshal(chatTurnResponse{
			TurnID: turnID, ThreadID: turnID, Answer: "ok", Model: "qwen", Route: route,
			SecurityProfile: "localOnly", GroundedFolderNames: []string{}, LatencyMs: 10, CompletedAt: "2026-12-07T19:00:00Z",
		})
		if _, err := validateChatTurnResponse(body, turnID); err != nil {
			t.Fatalf("expected local route %q to be accepted: %v", route, err)
		}
	}
	cloudBody, _ := json.Marshal(chatTurnResponse{
		TurnID: turnID, ThreadID: turnID, Answer: "ok", Model: "qwen", Route: "venice_cloud",
		SecurityProfile: "privateCloud", GroundedFolderNames: []string{}, LatencyMs: 10, CompletedAt: "2026-12-07T19:00:00Z",
	})
	if _, err := validateChatTurnResponse(cloudBody, turnID); err == nil {
		t.Fatal("expected cloud route to be rejected")
	}
}

type sseEvent struct{ Event, Data string }

func parseSSEEvents(raw string) []sseEvent {
	var events []sseEvent
	var cur sseEvent
	for sc := bufio.NewScanner(strings.NewReader(raw)); sc.Scan(); {
		switch line := sc.Text(); {
		case line == "":
			if cur.Event != "" || cur.Data != "" {
				events, cur = append(events, cur), sseEvent{}
			}
		case strings.HasPrefix(line, "event: "):
			cur.Event = strings.TrimPrefix(line, "event: ")
		case strings.HasPrefix(line, "data: "):
			cur.Data = strings.TrimPrefix(line, "data: ")
		}
	}
	if cur.Event != "" || cur.Data != "" {
		events = append(events, cur)
	}
	return events
}

func TestChatStreamSSEFlowSignatureAndDarkbloomYield(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)
	sharedFolder := strings.Repeat("a", 64)
	mustControl(t, srv, command{Command: "share-folder", ID: srv.store.data.Device.Hash, FolderID: sharedFolder, Shared: true})

	wantStatus(t, doReq(srv, "", "POST", "/v1/chat/stream", chatTurnRequest{Prompt: "hi"}), 401)
	badOrigin := httptest.NewRequest("POST", "/v1/chat/stream", strings.NewReader(`{"prompt":"hi"}`))
	badOrigin.Header.Set("Authorization", "Bearer "+tok)
	badOrigin.Header.Set("Origin", "https://evil.example")
	recOrigin := httptest.NewRecorder()
	srv.ServeHTTP(recOrigin, badOrigin)
	wantStatus(t, recOrigin, 403)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/chat/stream", chatTurnRequest{Prompt: "hi", SharedFolderIDs: []string{strings.Repeat("b", 64)}}), 403)

	var yieldCalled, releaseCalled atomic.Bool
	srv.YieldDarkbloomForMeshTurn = func(_ context.Context, op string) (bool, func()) {
		yieldCalled.Store(op == "chat-stream")
		return true, func() { releaseCalled.Store(true) }
	}
	srv.ChatStreamCallback = func(_ context.Context, req *chatTurnRequest, emit func(string) error) (*ChatStreamMeta, error) {
		for _, c := range []string{"Hello ", "from ", "Cloak Mesh!"} {
			if err := emit(c); err != nil {
				return nil, err
			}
		}
		return &ChatStreamMeta{Route: desktopLocalRoute(), Model: *req.Model, UsedFolderIDs: req.SharedFolderIDs}, nil
	}

	modelName := "qwen-3.8-27b-q4"
	rec := wantStatus(t, doReq(srv, tok, "POST", "/v1/chat/stream", chatTurnRequest{
		Prompt: "Stream test", Model: &modelName, SharedFolderIDs: []string{sharedFolder},
	}), 200)
	if !yieldCalled.Load() || !releaseCalled.Load() || rec.Header().Get("Content-Type") != "text/event-stream" ||
		rec.Header().Get("Cache-Control") != "no-cache" || rec.Header().Get("X-Accel-Buffering") != "no" ||
		rec.Header().Get("X-Cloak-Darkbloom-Yielded") != "true" {
		t.Fatalf("unexpected yield/headers: yield=%v release=%v hdr=%v", yieldCalled.Load(), releaseCalled.Load(), rec.Header())
	}

	events := parseSSEEvents(rec.Body.String())
	if len(events) != 5 || events[0].Event != "meta" || events[4].Event != "done" {
		t.Fatalf("unexpected SSE events: %+v", events)
	}
	var meta chatStreamMetaEvent
	if json.Unmarshal([]byte(events[0].Data), &meta) != nil || !meta.DarkbloomYielded || meta.Model != modelName || meta.Route != desktopLocalRoute() {
		t.Fatalf("unexpected meta event: %+v", meta)
	}
	var assembled strings.Builder
	for _, ev := range events[1:4] {
		var d struct{ Text string }
		if ev.Event != "delta" || json.Unmarshal([]byte(ev.Data), &d) != nil {
			t.Fatalf("unexpected delta event: %+v", ev)
		}
		assembled.WriteString(d.Text)
	}
	var doneEv chatStreamDoneEvent
	if json.Unmarshal([]byte(events[4].Data), &doneEv) != nil || assembled.String() != "Hello from Cloak Mesh!" ||
		doneEv.Reply != "Hello from Cloak Mesh!" || doneEv.Model != modelName || len(doneEv.UsedFolderIDs) != 1 || doneEv.UsedFolderIDs[0] != sharedFolder {
		t.Fatalf("unexpected done event: assembled=%q done=%+v", assembled.String(), doneEv)
	}
	unsigned := doneEv
	unsigned.Signature = ""
	unsignedBytes, _ := json.Marshal(unsigned)
	if wantSig := companionSignatureHex(digest(tok), unsignedBytes); doneEv.Signature != wantSig {
		t.Fatalf("done signature mismatch: got %q want %q", doneEv.Signature, wantSig)
	}

	// Broker fallback streams cleanly over SSE (buffered compatibility when host sends no incremental chunks)
	srv.ChatStreamCallback = nil
	turnID := "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
	brokerDone := asyncReq(srv, tok, "POST", "/v1/chat/stream", chatTurnRequest{TurnID: turnID, Prompt: "Broker SSE"})
	replyCompanion(t, srv, pollCompanionNext(t, srv, "chat-stream"), 200, chatTurnResponse{
		TurnID: turnID, ThreadID: turnID, Answer: "Chunked broker reply", Model: "gemma-4",
		Route: desktopLocalRoute(), SecurityProfile: "localOnly", GroundedFolderNames: []string{}, LatencyMs: 25, CompletedAt: "2026-12-07T20:00:00Z",
	})
	bRec := wantStatus(t, <-brokerDone, 200)
	if bEv := parseSSEEvents(bRec.Body.String()); len(bEv) < 3 || bEv[len(bEv)-1].Event != "done" || !strings.Contains(bRec.Body.String(), "Chunked broker reply") {
		t.Fatalf("unexpected broker SSE events: %+v", bEv)
	}
}

func TestChatStreamBrokerIncrementalChunksAndLeakGuard(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)
	srv.ChatStreamCallback = nil
	turnID := "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"

	// Real HTTP test server so SSE chunks flush live over the wire before companion-reply arrives!
	ts := httptest.NewServer(srv)
	defer ts.Close()

	reqBody, _ := json.Marshal(chatTurnRequest{TurnID: turnID, Prompt: "Live token stream"})
	httpReq, _ := http.NewRequest("POST", ts.URL+"/v1/chat/stream", bytes.NewReader(reqBody))
	httpReq.Header.Set("Authorization", "Bearer "+tok)
	httpReq.Header.Set("Content-Type", "application/json")

	respCh := make(chan *http.Response, 1)
	go func() {
		resp, err := http.DefaultClient.Do(httpReq)
		if err != nil {
			t.Errorf("SSE request failed: %v", err)
			return
		}
		respCh <- resp
	}()

	ticket := pollCompanionNext(t, srv, "chat-stream")
	resp := <-respCh
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		t.Fatalf("expected 200 SSE, got %d", resp.StatusCode)
	}

	// Push incremental chunks BEFORE sending companion-reply; client must receive them live.
	for _, piece := range []string{"Live ", "token ", "stream!"} {
		res := mustControl(t, srv, command{Command: "companion-stream-chunk", ID: ticket, Text: piece})
		if m, _ := res.(map[string]bool); !m["ok"] {
			t.Fatalf("expected companion-stream-chunk ok=true, got %#v", res)
		}
	}

	// Read live SSE lines up through the third delta BEFORE finishing companion-reply!
	reader := bufio.NewReader(resp.Body)
	var liveBuf strings.Builder
	deltaCount := 0
	for deltaCount < 3 {
		line, err := reader.ReadString('\n')
		if err != nil {
			t.Fatalf("failed reading live SSE before companion-reply: %v (so far: %q)", err, liveBuf.String())
		}
		liveBuf.WriteString(line)
		if strings.HasPrefix(line, "event: delta") {
			deltaCount++
		}
	}
	if !strings.Contains(liveBuf.String(), "Live ") || !strings.Contains(liveBuf.String(), "token ") {
		t.Fatalf("missing live streamed deltas: %q", liveBuf.String())
	}

	// Now finish the turn and read the remaining signed done event.
	replyCompanion(t, srv, ticket, 200, chatTurnResponse{
		TurnID: turnID, ThreadID: turnID, Answer: "Live token stream!", Model: "qwen3-4b",
		Route: desktopLocalRoute(), SecurityProfile: "localOnly", GroundedFolderNames: []string{}, LatencyMs: 42, CompletedAt: "2026-12-08T10:00:00Z",
	})
	rest, _ := io.ReadAll(reader)
	fullSSE := liveBuf.String() + string(rest)
	events := parseSSEEvents(fullSSE)
	if len(events) != 5 || events[0].Event != "meta" || events[4].Event != "done" {
		t.Fatalf("expected meta + 3 deltas + done, got %+v", events)
	}
	var doneEv chatStreamDoneEvent
	if json.Unmarshal([]byte(events[4].Data), &doneEv) != nil || doneEv.Reply != "Live token stream!" || doneEv.Model != "qwen3-4b" {
		t.Fatalf("unexpected done event: %+v", doneEv)
	}

	// Mid-stream leak guard must block forbidden fragments over companion-stream-chunk
	leakTurn := "cccccccc-cccc-cccc-cccc-cccccccccccc"
	leakDone := asyncReq(srv, tok, "POST", "/v1/chat/stream", chatTurnRequest{TurnID: leakTurn, Prompt: "Leak probe"})
	leakTicket := pollCompanionNext(t, srv, "chat-stream")
	_ = mustControl(t, srv, command{Command: "companion-stream-chunk", ID: leakTicket, Text: "Safe "})
	_ = mustControl(t, srv, command{Command: "companion-stream-chunk", ID: leakTicket, Text: "/Users/alice/secret.key"})
	leakRec := wantStatus(t, <-leakDone, 200)
	if !strings.Contains(leakRec.Body.String(), "event: error") || strings.Contains(leakRec.Body.String(), "/Users/alice") {
		t.Fatalf("expected broker stream leak guard error, got: %s", leakRec.Body.String())
	}
}

func TestBrokerChatStreamReconcilesDroppedTailAndRejectsDivergence(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)

	// 1. Fake host drops the final chunk ("stream!") before sending the full companion-reply:
	// helper must repair the missing tail so both streamed deltas and signed done carry the full answer.
	tailTurn := "dddddddd-dddd-dddd-dddd-dddddddddddd"
	tailDone := asyncReq(srv, tok, "POST", "/v1/chat/stream", chatTurnRequest{TurnID: tailTurn, Prompt: "Dropped tail"})
	tailTicket := pollCompanionNext(t, srv, "chat-stream")
	for _, piece := range []string{"Live ", "token "} {
		_ = mustControl(t, srv, command{Command: "companion-stream-chunk", ID: tailTicket, Text: piece})
	}
	replyCompanion(t, srv, tailTicket, 200, chatTurnResponse{
		TurnID: tailTurn, ThreadID: tailTurn, Answer: "Live token stream!", Model: "qwen3-4b",
		Route: desktopLocalRoute(), SecurityProfile: "localOnly", GroundedFolderNames: []string{}, LatencyMs: 30, CompletedAt: "2026-12-08T10:00:00Z",
	})
	tailRec := wantStatus(t, <-tailDone, 200)
	tailEvents := parseSSEEvents(tailRec.Body.String())
	var streamed strings.Builder
	var doneEv *chatStreamDoneEvent
	for _, ev := range tailEvents {
		switch ev.Event {
		case "delta":
			var d map[string]string
			if json.Unmarshal([]byte(ev.Data), &d) == nil {
				streamed.WriteString(d["text"])
			}
		case "done":
			var d chatStreamDoneEvent
			if json.Unmarshal([]byte(ev.Data), &d) == nil {
				doneEv = &d
			}
		case "error":
			t.Fatalf("unexpected error event on tail repair: %s", ev.Data)
		}
	}
	if streamed.String() != "Live token stream!" || doneEv == nil || doneEv.Reply != "Live token stream!" {
		t.Fatalf("expected full repaired answer, streamed=%q done=%+v", streamed.String(), doneEv)
	}

	// 2. Fake host drops a middle chunk or sends divergent chunks: helper must fail closed with error and NO done event.
	for _, tc := range []struct {
		id     string
		chunks []string
		answer string
	}{
		{"eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee", []string{"Live ", "stream!"}, "Live token stream!"},
		{"ffffffff-ffff-ffff-ffff-ffffffffffff", []string{"Live token stream! extra"}, "Live token stream!"},
	} {
		doneCh := asyncReq(srv, tok, "POST", "/v1/chat/stream", chatTurnRequest{TurnID: tc.id, Prompt: "Divergent stream"})
		ticket := pollCompanionNext(t, srv, "chat-stream")
		for _, piece := range tc.chunks {
			_ = mustControl(t, srv, command{Command: "companion-stream-chunk", ID: ticket, Text: piece})
		}
		replyCompanion(t, srv, ticket, 200, chatTurnResponse{
			TurnID: tc.id, ThreadID: tc.id, Answer: tc.answer, Model: "qwen3-4b",
			Route: desktopLocalRoute(), SecurityProfile: "localOnly", GroundedFolderNames: []string{}, LatencyMs: 30, CompletedAt: "2026-12-08T10:00:00Z",
		})
		rec := wantStatus(t, <-doneCh, 200)
		evs := parseSSEEvents(rec.Body.String())
		hasErr, hasDone := false, false
		for _, ev := range evs {
			hasErr = hasErr || ev.Event == "error"
			hasDone = hasDone || ev.Event == "done"
		}
		if !hasErr || hasDone {
			t.Fatalf("expected error without done for divergent stream %v vs %q, got %+v", tc.chunks, tc.answer, evs)
		}
	}
}

func TestChatStreamLeakGuardClientCancelAndEmergencyLock(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)
	for _, chunks := range [][]string{
		{"Safe prefix ", "/Users/alice/secret.key"},
		{"key=0x0123456789abcdef0123456789abcdef", "0123456789abcdef0123456789abcdef"},
	} {
		srv.ChatStreamCallback = func(_ context.Context, _ *chatTurnRequest, emit func(string) error) (*ChatStreamMeta, error) {
			for _, c := range chunks {
				if err := emit(c); err != nil {
					return nil, err
				}
			}
			return nil, nil
		}
		rec := wantStatus(t, doReq(srv, tok, "POST", "/v1/chat/stream", chatTurnRequest{Prompt: "leak"}), 200)
		ev := parseSSEEvents(rec.Body.String())
		if strings.Contains(rec.Body.String(), "/Users/alice") ||
			strings.Contains(rec.Body.String(), "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef") ||
			ev[len(ev)-1].Event != "error" {
			t.Fatalf("leak guard failed: %s", rec.Body.String())
		}
	}

	// Client disconnect cancels generation promptly
	started, cancelled := make(chan struct{}), make(chan struct{})
	srv.ChatStreamCallback = func(ctx context.Context, _ *chatTurnRequest, emit func(string) error) (*ChatStreamMeta, error) {
		_ = emit("partial ")
		close(started)
		<-ctx.Done()
		close(cancelled)
		return nil, ctx.Err()
	}
	reqCtx, cancelReq := context.WithCancel(context.Background())
	req := httptest.NewRequest("POST", "/v1/chat/stream", strings.NewReader(`{"prompt":"slow"}`)).WithContext(reqCtx)
	req.Header.Set("Authorization", "Bearer "+tok)
	doneCh := make(chan struct{})
	go func() { srv.ServeHTTP(httptest.NewRecorder(), req); close(doneCh) }()
	<-started
	cancelReq()
	select {
	case <-cancelled:
	case <-time.After(2 * time.Second):
		t.Fatal("client disconnect did not cancel stream callback")
	}
	<-doneCh

	// Emergency Local Lock cancels active stream & blocks mesh endpoints (escalation remains 403)
	started2, cancelled2 := make(chan struct{}), make(chan struct{})
	srv.ChatStreamCallback = func(ctx context.Context, _ *chatTurnRequest, emit func(string) error) (*ChatStreamMeta, error) {
		_ = emit("working ")
		close(started2)
		<-ctx.Done()
		close(cancelled2)
		return nil, ctx.Err()
	}
	streamDone := asyncReq(srv, tok, "POST", "/v1/chat/stream", chatTurnRequest{Prompt: "lock me"})
	<-started2
	lockDone := asyncReq(srv, tok, "POST", "/v1/control/security-profile", controlSecurityProfileRequest{SecurityProfile: "localOnly"})
	select {
	case <-cancelled2:
	case <-time.After(2 * time.Second):
		t.Fatal("Emergency Local Lock did not cancel active stream")
	}
	replyCompanion(t, srv, pollCompanionNext(t, srv, "control-security-profile"), 200, sampleControlStatus("localOnly", true, "stopped"))
	wantStatus(t, <-lockDone, 200)
	<-streamDone

	for _, tc := range []struct {
		method, path string
		body         any
	}{
		{"POST", "/v1/chat/stream", chatTurnRequest{Prompt: "after lock"}},
		{"GET", "/v1/models", nil},
		{"POST", "/v1/embeddings", map[string]any{"input": "hi"}},
		{"POST", "/v1/decisions", map[string]any{"input": "hi"}},
		{"POST", "/v1/control/security-profile", controlSecurityProfileRequest{SecurityProfile: "privateCloud"}},
	} {
		wantStatus(t, doReq(srv, tok, tc.method, tc.path, tc.body), 403)
	}
	mustControl(t, srv, command{Command: "mesh-unlock"})
	srv.ModelsCallback = func(context.Context) ([]meshModelInfo, error) { return []meshModelInfo{}, nil }
	wantStatus(t, doReq(srv, tok, "GET", "/v1/models", nil), 200)
}

func TestMeshModelsEmbeddingsDecisionsAndLoopbackProxy(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)
	for _, tc := range []struct {
		method, path string
		body         any
	}{
		{"GET", "/v1/models", nil}, {"POST", "/v1/embeddings", map[string]any{"input": "hi"}},
		{"POST", "/v1/decisions", map[string]any{"input": "hi"}}, {"POST", "/v1/systemone", map[string]any{"input": "hi"}},
	} {
		wantStatus(t, doReq(srv, "", tc.method, tc.path, tc.body), 401)
	}
	if validLoopbackDoorURL("http://192.168.1.10:8742") != "" || validLoopbackDoorURL("https://evil.example") != "" {
		t.Fatal("expected non-loopback door URLs to be rejected")
	}

	srv.ModelsCallback = func(context.Context) ([]meshModelInfo, error) {
		return []meshModelInfo{{
			ID: "qwen-3.8-27b", Name: "Qwen 3.8 27B", Family: "qwen", SizeBytes: 16_000_000_000,
			Loaded: true, Pinned: true, Capabilities: []string{"chat", "vision"}, Quant: "Q4_K_M",
		}}, nil
	}
	mRec := wantStatus(t, doReq(srv, tok, "GET", "/v1/models", nil), 200)
	verifySignature(t, tok, mRec.Body.Bytes(), mRec.Header().Get("X-Cloak-Signature"))
	var mResp meshModelsResponse
	if json.Unmarshal(mRec.Body.Bytes(), &mResp) != nil || len(mResp.Models) != 1 || !mResp.Models[0].Pinned || mResp.Models[0].Quant != "Q4_K_M" {
		t.Fatalf("unexpected /v1/models response: %s", mRec.Body.String())
	}
	srv.ModelsCallback = func(context.Context) ([]meshModelInfo, error) {
		return []meshModelInfo{{ID: "/Users/alice/models/qwen.gguf", Name: "leaked"}}, nil
	}
	wantStatus(t, doReq(srv, tok, "GET", "/v1/models", nil), 500)
	srv.ModelsCallback = nil

	mockDoor := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/v1/models":
			_, _ = w.Write([]byte(`{"data":[{"id":"nomic-embed","family":"nomic","loaded":true,"capabilities":["embeddings"],"quant":"F16"}]}`))
		case "/v1/embeddings":
			_, _ = w.Write([]byte(`{"object":"list","data":[{"embedding":[0.1,0.2,0.3],"index":0}]}`))
		case "/v1/decisions":
			_, _ = w.Write([]byte(`{"decision":"local_fast","confidence":0.94}`))
		case "/v1/systemone":
			_, _ = w.Write([]byte(`{"choice":"local_heavy","score":0.91}`))
		default:
			http.NotFound(w, r)
		}
	}))
	defer mockDoor.Close()
	srv.doorURL = mockDoor.URL

	var yieldCount, releaseCount int
	srv.YieldDarkbloomForMeshTurn = func(context.Context, string) (bool, func()) {
		yieldCount++
		return true, func() { releaseCount++ }
	}
	dmRec := wantStatus(t, doReq(srv, tok, "GET", "/v1/models", nil), 200)
	verifySignature(t, tok, dmRec.Body.Bytes(), dmRec.Header().Get("X-Cloak-Signature"))
	if !strings.Contains(dmRec.Body.String(), `"nomic-embed"`) {
		t.Fatalf("expected normalized door models, got %s", dmRec.Body.String())
	}
	for _, tc := range []struct{ path, want string }{
		{"/v1/embeddings", `"embedding":[0.1,0.2,0.3]`},
		{"/v1/decisions", `"decision":"local_fast"`},
		{"/v1/systemone", `"choice":"local_heavy"`},
	} {
		rec := wantStatus(t, doReq(srv, tok, "POST", tc.path, map[string]any{"input": "test"}), 200)
		verifySignature(t, tok, rec.Body.Bytes(), rec.Header().Get("X-Cloak-Signature"))
		if rec.Header().Get("X-Cloak-Darkbloom-Yielded") != "true" || !strings.Contains(rec.Body.String(), tc.want) {
			t.Fatalf("unexpected %s response: %s", tc.path, rec.Body.String())
		}
	}
	if yieldCount != 3 || releaseCount != 3 {
		t.Fatalf("expected 3 Darkbloom yield+release cycles, got %d/%d", yieldCount, releaseCount)
	}
	srv.ModelBridgeCallback = func(context.Context, string, []byte) (int, []byte, error) {
		return 200, []byte(`{"note":"loaded from /home/alice/.config/secret"}`), nil
	}
	wantStatus(t, doReq(srv, tok, "POST", "/v1/decisions", map[string]any{"input": "x"}), 500)
}

func TestMultiDevicePhoneAndDesktopPairingNoClobber(t *testing.T) {
	srv, _ := newTestServer(t, "GPU Rig")
	phonePub, phonePriv, _ := ed25519.GenerateKey(rand.Reader)
	phoneTok := token()
	inv1 := mustControl(t, srv, command{Command: "invite", LAN: "http://192.168.1.50:17654"}).(map[string]string)["invite"]
	wantStatus(t, doReq(srv, inv1, "POST", "/v1/pair", map[string]any{
		"name": "Companion iPhone", "token": phoneTok, "publicKey": base64.StdEncoding.EncodeToString(phonePub),
	}), 202)
	mustControl(t, srv, command{Command: "approve", ID: mustControl(t, srv, command{Command: "status"}).(status).RequestID})

	inv2 := mustControl(t, srv, command{Command: "invite", LAN: "http://192.168.1.50:17654"}).(map[string]string)["invite"]
	wantStatus(t, doReq(srv, inv2, "POST", "/v1/pair", map[string]any{"name": "Bad", "token": token(), "deviceKind": "toaster"}), 400)

	laptopPub, laptopPriv, _ := ed25519.GenerateKey(rand.Reader)
	laptopTok := token()
	wantStatus(t, doReq(srv, inv2, "POST", "/v1/pair", map[string]any{
		"name": "Thin MacBook Air", "token": laptopTok, "publicKey": base64.StdEncoding.EncodeToString(laptopPub),
		"deviceKind": "desktop", "capabilities": []string{"chat", "stream", "models", "embeddings", "decisions"},
	}), 202)
	mustControl(t, srv, command{Command: "approve", ID: mustControl(t, srv, command{Command: "status"}).(status).RequestID})

	st := mustControl(t, srv, command{Command: "status"}).(status)
	if st.Name != "Companion iPhone" || len(st.Devices) != 2 || st.Devices[0].DeviceKind != "phone" || st.Devices[1].DeviceKind != "desktop" {
		t.Fatalf("unexpected multi-device status: %+v", st)
	}
	srv.ModelsCallback = func(context.Context) ([]meshModelInfo, error) { return []meshModelInfo{}, nil }
	for _, tc := range []struct{ tok, kind string }{{phoneTok, "phone"}, {laptopTok, "desktop"}} {
		var dm map[string]string
		devRec := wantStatus(t, doReq(srv, tc.tok, "GET", "/v1/device", nil), 200)
		if json.Unmarshal(devRec.Body.Bytes(), &dm) != nil || dm["deviceKind"] != tc.kind {
			t.Fatalf("expected deviceKind %q, got %s", tc.kind, devRec.Body.String())
		}
		mRec := wantStatus(t, doReq(srv, tc.tok, "GET", "/v1/models", nil), 200)
		verifySignature(t, tc.tok, mRec.Body.Bytes(), mRec.Header().Get("X-Cloak-Signature"))
	}

	ap := mustControl(t, srv, command{Command: "approval-create", Approval: &approvalCreateInput{
		ID: "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb", Kind: "arc_bridge", Title: "Bridge",
		Summary: "Arc bridge", AmountMicroUSD: 1_000_000, FormattedAmount: "$1.00",
		SourceRail: "arc", DestinationRail: "base", Reason: "Co-sign", TTLSeconds: 300,
	}}).(*approvalRecord)
	phoneSig := base64.StdEncoding.EncodeToString(ed25519.Sign(phonePriv, []byte(ap.ID+"|"+ap.ChallengeNonce+"|approved")))
	laptopSig := base64.StdEncoding.EncodeToString(ed25519.Sign(laptopPriv, []byte(ap.ID+"|"+ap.ChallengeNonce+"|approved")))
	wantStatus(t, doReq(srv, laptopTok, "POST", "/v1/approvals/"+ap.ID+"/decision", approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: ap.ChallengeNonce, BiometricVerified: true, Signature: &phoneSig,
	}), 403)
	wantStatus(t, doReq(srv, laptopTok, "POST", "/v1/approvals/"+ap.ID+"/decision", approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: ap.ChallengeNonce, BiometricVerified: true, Signature: &laptopSig,
	}), 200)

	wantStatus(t, doReq(srv, laptopTok, "DELETE", "/v1/device", nil), 204)
	wantStatus(t, doReq(srv, laptopTok, "GET", "/v1/device", nil), 401)
	wantStatus(t, doReq(srv, phoneTok, "GET", "/v1/device", nil), 200)
}

func TestTailscaleOriginResolutionAndPersistenceRoundTrip(t *testing.T) {
	var attempts int
	origin, bindIP, err := ResolveTailscaleOrigin(context.Background(), "https://saved-rig.tailnet.ts.net:8443", func(context.Context) (string, string, error) {
		attempts++
		switch attempts {
		case 1:
			return "", "", errors.New("tailscaled starting")
		case 2:
			return "https://saved-rig.tailnet.ts.net:8443", "0.0.0.0", nil
		default:
			return "", "100.88.12.34", nil
		}
	}, 5*time.Millisecond)
	if err != nil || attempts != 3 || bindIP != "100.88.12.34" || origin != "https://saved-rig.tailnet.ts.net:8443" {
		t.Fatalf("unexpected ResolveTailscaleOrigin: attempts=%d origin=%q bindIP=%q err=%v", attempts, origin, bindIP, err)
	}

	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Millisecond)
	defer cancel()
	if _, ip, err := ResolveTailscaleOrigin(ctx, "", func(context.Context) (string, string, error) { return "", "0.0.0.0", nil }, 5*time.Millisecond); err == nil || ip != "" {
		t.Fatalf("expected timeout without 0.0.0.0 fallback, got ip=%q err=%v", ip, err)
	}

	key := make([]byte, 32)
	_, _ = rand.Read(key)
	storePath := filepath.Join(t.TempDir(), "handoff.sealed")
	st1, err := openStorage(storePath, key)
	if err != nil {
		t.Fatal(err)
	}
	srv1 := newServer(st1, "Home GPU Rig")
	wantOrigin := "https://gpu-rig.tail9999.ts.net:8443"
	mustControl(t, srv1, command{Command: "tailscale-origin-set", Server: wantOrigin})
	inv := mustControl(t, srv1, command{Command: "invite", Server: wantOrigin}).(map[string]string)["invite"]
	devTok := token()
	wantStatus(t, doReq(srv1, inv, "POST", "/v1/pair", map[string]any{"name": "Travel Laptop", "token": devTok, "deviceKind": "desktop"}), 202)
	mustControl(t, srv1, command{Command: "approve", ID: mustControl(t, srv1, command{Command: "status"}).(status).RequestID})

	st2, err := openStorage(storePath, key)
	if err != nil {
		t.Fatal(err)
	}
	srv2 := newServer(st2, "Home GPU Rig")
	statusAfter := mustControl(t, srv2, command{Command: "status"}).(status)
	if statusAfter.TailscaleOrigin != wantOrigin || len(statusAfter.Devices) != 1 || statusAfter.Devices[0].DeviceKind != "desktop" {
		t.Fatalf("unexpected restored state after reboot: %+v", statusAfter)
	}
	wantStatus(t, doReq(srv2, devTok, "GET", "/v1/device", nil), 200)
}

func TestPillar3PrivateMoneyApprovalsAndFailClosedGuards(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)

	strPtr := func(s string) *string { return &s }
	u64Ptr := func(v uint64) *uint64 { return &v }
	boolPtr := func(v bool) *bool { return &v }

	// 1. All 4 Pillar 3 Private Money kinds succeed when valid
	validCases := []approvalCreateInput{
		{
			ID: "11111111-1111-1111-1111-111111111101", Kind: "railgun_shielded",
			Title: "RAILGUN Shielded Transfer", Summary: "Unshield 25.00 USDC via relayer",
			AmountMicroUSD: 25_000_000, FormattedAmount: "$25.00 USDC",
			SourceRail: "railgun", DestinationRail: "base", Reason: "RAILGUN shielded operation requires biometric co-sign.",
			PrivacyMetadata: &approvalPrivacyMetadata{
				ProtocolBadge: strPtr("RAILGUN v3"), ProofCommitment: strPtr("0xabc1234567890def"),
				RelayerFeeFormatted: strPtr("$0.12 USDC"), TorRouted: boolPtr(true), SpendGuardrailCap: strPtr("$50.00 / day"),
			},
		},
		{
			ID: "11111111-1111-1111-1111-111111111102", Kind: "privacy_pools_v2",
			Title: "Privacy Pools v2 Withdraw", Summary: "Base ppUSDC -> x402 handoff",
			AmountMicroUSD: 15_000_000, FormattedAmount: "$15.00 ppUSDC",
			SourceRail: "privacy_pools_v2", DestinationRail: "x402", Reason: "ASP-verified withdrawal requires Face ID.",
			PrivacyMetadata: &approvalPrivacyMetadata{
				ProtocolBadge: strPtr("Privacy Pools v2 · Base"), ASPStatus: strPtr("verified"),
				ASPRoot: strPtr("0x99887766554433221100aabbccddeeff"), TorRouted: boolPtr(true),
				FormalModelRef: strPtr("PrivacyPoolsV2Lifecycle.tla"),
			},
		},
		{
			ID: "11111111-1111-1111-1111-111111111103", Kind: "zkapi_credential",
			Title: "Mint zkAPI Anon Credential", Summary: "One-time blinded inference credit over Tor",
			AmountMicroUSD: 5_000_000, FormattedAmount: "$5.00 ETH",
			SourceRail: "zkapi", DestinationRail: "tor_anon", Reason: "Anonymous credential issuance requires Face ID.",
			PrivacyMetadata: &approvalPrivacyMetadata{
				ProtocolBadge: strPtr("zkAPI Blinded"), ProofCommitment: strPtr("0xfeedface00112233"),
				TorRouted: boolPtr(true),
			},
		},
		{
			ID: "11111111-1111-1111-1111-111111111104", Kind: "pq_frame_tx",
			Title: "Post-Quantum Frame Tx", Summary: "Authorize EIP-8141 LeanSPHINCS frame",
			AmountMicroUSD: 10_000_000, FormattedAmount: "$10.00 USDC",
			SourceRail: "pq_frames", DestinationRail: "base", Reason: "Post-quantum frame requires biometric co-sign.",
			PrivacyMetadata: &approvalPrivacyMetadata{
				ProtocolBadge: strPtr("EIP-8141 · LeanSPHINCS-128s"), PQScheme: strPtr("LeanSPHINCS-128s"),
				FrameNonce: u64Ptr(7), TorRouted: boolPtr(true), FormalModelRef: strPtr("PqFramesAccountLifecycle.tla"),
			},
		},
	}

	for i := range validCases {
		in := validCases[i]
		rec := mustControl(t, srv, command{Command: "approval-create", Approval: &in}).(*approvalRecord)
		if rec.Kind != in.Kind || rec.PrivacyMetadata == nil {
			t.Fatalf("expected %s approval with privacyMetadata, got %+v", in.Kind, rec)
		}
	}

	// Verify /v1/approvals/pending exposes privacyMetadata cleanly
	rec := wantStatus(t, doReq(srv, tok, "GET", "/v1/approvals/pending", nil), 200)
	if !strings.Contains(rec.Body.String(), `"railgun_shielded"`) ||
		!strings.Contains(rec.Body.String(), `"privacy_pools_v2"`) ||
		!strings.Contains(rec.Body.String(), `"zkapi_credential"`) ||
		!strings.Contains(rec.Body.String(), `"pq_frame_tx"`) ||
		!strings.Contains(rec.Body.String(), `"LeanSPHINCS-128s"`) {
		t.Fatalf("expected Pillar 3 approvals in pending response, got %s", rec.Body.String())
	}

	// 2. Fail-closed: Privacy Pools v2 with pending ASP root MUST be rejected
	if _, err := srv.control(command{Command: "approval-create", Approval: &approvalCreateInput{
		ID: "11111111-1111-1111-1111-111111111198", Kind: "privacy_pools_v2",
		Title: "Unsafe Pending ASP", Summary: "Blocked withdrawal", AmountMicroUSD: 1_000_000,
		FormattedAmount: "$1.00", SourceRail: "privacy_pools_v2", DestinationRail: "x402",
		Reason: "Test ASP guard", PrivacyMetadata: &approvalPrivacyMetadata{ASPStatus: strPtr("pending")},
	}}); err == nil {
		t.Fatal("expected privacy_pools_v2 with pending ASP status to fail closed")
	}

	// 3. Fail-closed: PQ Frame with torRouted=false (clearnet bypass) MUST be rejected
	if _, err := srv.control(command{Command: "approval-create", Approval: &approvalCreateInput{
		ID: "11111111-1111-1111-1111-111111111199", Kind: "pq_frame_tx",
		Title: "Unsafe Clearnet PQ Frame", Summary: "Blocked frame", AmountMicroUSD: 1_000_000,
		FormattedAmount: "$1.00", SourceRail: "pq_frames", DestinationRail: "base",
		Reason: "Test clearnet guard", PrivacyMetadata: &approvalPrivacyMetadata{TorRouted: boolPtr(false)},
	}}); err == nil {
		t.Fatal("expected pq_frame_tx with torRouted=false to fail closed")
	}
}

func TestApprovalDecisionRejectsDeviceWithoutPublicKey(t *testing.T) {
	srv, _ := newTestServer(t, "Studio MacBook Pro")
	inv := mustControl(t, srv, command{Command: "invite", LAN: "http://192.168.1.42:17654"}).(map[string]string)["invite"]
	devTok := token()
	wantStatus(t, doReq(srv, inv, "POST", "/v1/pair", map[string]string{"name": "Unsigned iPhone", "token": devTok}), 202)
	mustControl(t, srv, command{Command: "approve", ID: mustControl(t, srv, command{Command: "status"}).(status).RequestID})

	ap := mustControl(t, srv, command{Command: "approval-create", Approval: &approvalCreateInput{
		ID: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa1", Kind: "arc_bridge", Title: "Bridge",
		Summary: "Move USDC", AmountMicroUSD: 1_000_000, FormattedAmount: "$1.00",
		SourceRail: "arc", DestinationRail: "base", Reason: "Co-sign required", TTLSeconds: 300,
	}}).(*approvalRecord)
	// Device without a registered public key must fail closed with 403.
	wantStatus(t, doReq(srv, devTok, "POST", "/v1/approvals/"+ap.ID+"/decision", approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: ap.ChallengeNonce, BiometricVerified: true, DecidedByDevice: "Unsigned iPhone",
	}), 403)
}

func TestEmergencyLockPersistsAcrossUnpairAndSurfacesNonLocalAck(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)

	// If desktop replies 200 without localOnly profile, bridge fails closed (502) and keeps meshLocked=true.
	badLock := asyncReq(srv, tok, "POST", "/v1/control/security-profile", controlSecurityProfileRequest{SecurityProfile: "localOnly"})
	replyCompanion(t, srv, pollCompanionNext(t, srv, "control-security-profile"), 200, sampleControlStatus("privateCloud", false, "serving"))
	wantStatus(t, <-badLock, 502)
	if !srv.isMeshLocked() {
		t.Fatal("expected meshLocked to remain true even when desktop failed to confirm localOnly")
	}

	// Unpairing / revoking must NEVER clear an active emergency lockdown.
	wantStatus(t, doReq(srv, tok, "DELETE", "/v1/device", nil), 204)
	if !srv.isMeshLocked() {
		t.Fatal("unpairing a phone must never clear meshLocked")
	}
	// Re-pairing a new phone must still see meshLocked=true until explicit desktop mesh-unlock.
	inv := mustControl(t, srv, command{Command: "invite", LAN: "http://192.168.1.42:17654"}).(map[string]string)["invite"]
	tok2 := token()
	wantStatus(t, doReq(srv, inv, "POST", "/v1/pair", map[string]string{"name": "Re-paired Phone", "token": tok2}), 202)
	mustControl(t, srv, command{Command: "approve", ID: mustControl(t, srv, command{Command: "status"}).(status).RequestID})
	wantStatus(t, doReq(srv, tok2, "GET", "/v1/models", nil), 403)

	// Only explicit local desktop mesh-unlock lifts emergency lockdown.
	mustControl(t, srv, command{Command: "mesh-unlock"})
	if srv.isMeshLocked() {
		t.Fatal("expected explicit mesh-unlock to clear meshLocked")
	}
}

func TestApprovalCapPreservesPendingAndSweepRollbacksOnSaveError(t *testing.T) {
	if err := validateApprovalTransition("approved", "rejected"); err == nil {
		t.Fatal("expected terminal->terminal transition to fail")
	}
	if err := validateApprovalTransition("pending", "bogus"); err == nil {
		t.Fatal("expected invalid target state to fail")
	}

	srv, _, storePath := newTestPairedServer(t)
	now := time.Date(2026, 12, 6, 23, 30, 0, 0, time.UTC)
	srv.clock = func() time.Time { return now }

	makeID := func(n int) string { return fmt.Sprintf("11111111-1111-1111-1111-%012d", n) }
	for i := 1; i <= 64; i++ {
		mustControl(t, srv, command{Command: "approval-create", Approval: &approvalCreateInput{
			ID: makeID(i), Kind: "arc_bridge", Title: "Bridge", Summary: "Test",
			AmountMicroUSD: 1_000_000, FormattedAmount: "$1.00", SourceRail: "arc", DestinationRail: "base", Reason: "Cap test", TTLSeconds: 300,
		}})
	}
	// With all 64 pending, a 65th must fail rather than evict an active pending approval.
	if _, err := srv.control(command{Command: "approval-create", Approval: &approvalCreateInput{
		ID: makeID(65), Kind: "arc_bridge", Title: "Bridge", Summary: "Test",
		AmountMicroUSD: 1_000_000, FormattedAmount: "$1.00", SourceRail: "arc", DestinationRail: "base", Reason: "Cap test", TTLSeconds: 300,
	}}); err == nil {
		t.Fatal("expected 65th active pending approval to be rejected instead of evicting pending")
	}
	// Cancelling one finalized slot frees space and evicts only that finalized slot, preserving all 63 pending.
	mustControl(t, srv, command{Command: "approval-cancel", ID: makeID(10)})
	mustControl(t, srv, command{Command: "approval-create", Approval: &approvalCreateInput{
		ID: makeID(65), Kind: "arc_bridge", Title: "Bridge", Summary: "Test",
		AmountMicroUSD: 1_000_000, FormattedAmount: "$1.00", SourceRail: "arc", DestinationRail: "base", Reason: "Cap test", TTLSeconds: 300,
	}})
	if findApproval(srv.store.data.Approvals, makeID(10)) >= 0 {
		t.Fatal("expected cancelled approval to be evicted under cap")
	}
	if findApproval(srv.store.data.Approvals, makeID(1)) < 0 {
		t.Fatal("expected active pending approval #1 to be preserved")
	}

	// Simulate store.save failure during sweep: RAM must NOT diverge from disk.
	srv.store.path = filepath.Join(storePath, "not-a-dir", "fail.sealed")
	now = now.Add(400 * time.Second)
	srv.mu.Lock()
	err := srv.sweepAndSaveApprovalsLocked(now)
	stillPending := srv.store.data.Approvals[0].Status
	srv.mu.Unlock()
	if err == nil {
		t.Fatal("expected sweep save error on unwritable path")
	}
	if stillPending != "pending" {
		t.Fatalf("expected RAM approval status rolled back to pending on save failure, got %q", stillPending)
	}
}

func TestMultiDeviceRevokeCancelsStreamClosedChunkRaceWalletCacheTTLAndTailscaleBackoff(t *testing.T) {
	srv, tok1, _ := newTestPairedServer(t)
	now := time.Date(2026, 12, 6, 23, 30, 0, 0, time.UTC)
	srv.clock = func() time.Time { return now }

	// Wallet cache expires after walletCacheTTL via s.clock.
	mustControl(t, srv, command{Command: "wallets-summary-set", WalletSummary: sampleWalletSummary("privateCloud")})
	wantStatus(t, doReq(srv, tok1, "GET", "/v1/wallets/summary", nil), 200)
	now = now.Add(walletCacheTTL + time.Second)
	summaryDone := asyncReq(srv, tok1, "GET", "/v1/wallets/summary", nil)
	replyCompanion(t, srv, pollCompanionNext(t, srv, "wallets-summary"), 200, sampleWalletSummary("privateCloud"))
	wantStatus(t, <-summaryDone, 200)

	// Pair a second device, open streams for both, and revoke device 2 -> only device 2's stream cancels.
	inv2 := mustControl(t, srv, command{Command: "invite", LAN: "http://192.168.1.42:17654"}).(map[string]string)["invite"]
	tok2 := token()
	wantStatus(t, doReq(srv, inv2, "POST", "/v1/pair", map[string]string{"name": "Second Phone", "token": tok2}), 202)
	mustControl(t, srv, command{Command: "approve", ID: mustControl(t, srv, command{Command: "status"}).(status).RequestID})

	srv.mu.Lock()
	ctx1, end1 := srv.registerStreamLocked(context.Background(), digest(tok1))
	ctx2, end2 := srv.registerStreamLocked(context.Background(), digest(tok2))
	srv.mu.Unlock()
	defer end1()
	defer end2()

	mustControl(t, srv, command{Command: "revoke", ID: digest(tok2)})
	if ctx2.Err() == nil {
		t.Fatal("expected revoked device's active stream to be cancelled")
	}
	if ctx1.Err() != nil {
		t.Fatal("expected remaining paired device's stream to stay active")
	}

	// Closed stream must deterministically return ok=false for companion-stream-chunk (even with buffered chunks).
	closedCh := make(chan struct{})
	close(closedCh)
	srv.mu.Lock()
	srv.companion.calls = append(srv.companion.calls, &pendingCall[companionRequest, companionResponse]{
		ticket: "closed-ticket",
		sent:   true,
		chunks: make(chan string, 16),
		closed: closedCh,
	})
	srv.mu.Unlock()
	for i := 0; i < 20; i++ {
		res := mustControl(t, srv, command{Command: "companion-stream-chunk", ID: "closed-ticket", Text: "delta"}).(map[string]bool)
		if res["ok"] {
			t.Fatal("expected companion-stream-chunk to return ok=false on closed stream")
		}
	}

	// Tailscale listener retries transient listen failures with bounded backoff.
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	var listenAttempts int
	serveTailscaleWithBackoff(
		ctx,
		"https://rig.tailnet.ts.net:8443",
		func(context.Context) (string, string, error) { return "https://rig.tailnet.ts.net:8443", "100.88.12.34", nil },
		nil,
		func(string) (net.Listener, error) {
			listenAttempts++
			if listenAttempts < 3 {
				return nil, errors.New("address not yet ready")
			}
			cancel()
			return nil, errors.New("stop")
		},
		func(net.Listener) error { return nil },
		2*time.Millisecond,
		4*time.Millisecond,
	)
	if listenAttempts != 3 {
		t.Fatalf("expected 3 Tailscale listen retry attempts, got %d", listenAttempts)
	}
}

func TestTaskmarketCompanionControlTasksAndP256Approval(t *testing.T) {
	srv, _ := newTestServer(t, "Sean's Mac Studio")
	priv, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	pubDER, _ := x509.MarshalPKIXPublicKey(&priv.PublicKey)
	inv := mustControl(t, srv, command{Command: "invite", LAN: "http://192.168.1.42:17654"}).(map[string]string)["invite"]
	tok := token()
	wantStatus(t, doReq(srv, inv, "POST", "/v1/pair", map[string]string{
		"name": "Companion iPhone", "token": tok, "publicKey": "p256-spki-base64:" + base64.StdEncoding.EncodeToString(pubDER),
	}), 202)
	mustControl(t, srv, command{Command: "approve", ID: mustControl(t, srv, command{Command: "status"}).(status).RequestID})

	// 1. Golden JSON status with earnedMicroUSD, taskmarket, pendingApprovalId, opKind, and valid txHash
	earned, pendingID, opKind, txHash := uint64(3_400_000), "6f9619ff-8b86-d011-b42d-00cf4fc964fe", "claimTask", "0x"+strings.Repeat("ab", 32)
	golden := remoteControlStatus{
		Version: 1, Platform: "macos", DeviceName: "Sean's Mac Studio", SecurityProfile: "privateCloud", ConnectedAppCount: 2, UpdatedAt: "2026-12-09T19:55:00Z",
		Earn: earnStatus{Providers: []earnProviderStatus{
			{ID: "darkbloom", Name: "Darkbloom", Status: "serving", CanControl: true, ActiveModel: strPtr("Qwen 3.8 27B"), RequestsServed: 42, EarnedMicroUSD: &earned, Settlement: "0% Regents cut · EigenLayer", Detail: "Serving idle compute"},
			{ID: "antseed", Name: "Antseed", Status: "coming_soon", Settlement: "P2P USDC on Base", Detail: "Peer-to-peer AI inference marketplace"},
		}},
		Taskmarket: &taskmarketStatus{
			Status: "running", CanControl: true, WorkerEnabled: true, ActiveTaskCount: 1, QueuedTaskCount: 1, CompletedTaskCount: 14,
			TotalEarnedMicroUSD: 42_500_000, FormattedEarnedUSD: "$42.50", PendingEscrowMicroUSD: 12_000_000, FormattedPendingUSD: "$12.00",
			Settlement: "Base USDC · x402", ActiveModel: strPtr("Qwen 3.8 27B"), Detail: "1 active · 1 awaiting approval · Base USDC",
			ActiveTasks: []taskmarketTask{{
				ID: "6f9619ff-8b86-d011-b42d-00cf4fc964ff", Title: "Claim task TM-8942", Requester: strPtr("daydreams-ops"), Status: "offered",
				RewardMicroUSD: 4_500_000, FormattedRewardUSD: "$4.50", CanCancel: true, CanAccept: true, CreatedAt: "2026-12-09T19:40:00Z",
				ExpiresAt: strPtr("2026-12-09T19:55:00Z"), TxHash: &txHash, Detail: "Awaiting Face ID approval", PendingApprovalID: &pendingID, OpKind: &opKind,
			}},
		},
	}
	stDone := asyncReq(srv, tok, "GET", "/v1/control/status", nil)
	replyCompanion(t, srv, pollCompanionNext(t, srv, "control-status"), 200, golden)
	if rec := wantStatus(t, <-stDone, 200); rec.Header().Get("X-Cloak-Signature") != companionSignature(digest(tok), rec.Body.Bytes()) {
		t.Fatal("missing or invalid X-Cloak-Signature on Taskmarket status")
	}
	leaked, leakedTM := golden, *golden.Taskmarket
	leakedTM.Detail = "Path /Users/alice/secret.key leaked"
	leaked.Taskmarket = &leakedTM
	leakDone := asyncReq(srv, tok, "GET", "/v1/control/status", nil)
	replyCompanion(t, srv, pollCompanionNext(t, srv, "control-status"), 200, leaked)
	wantStatus(t, <-leakDone, 500)

	// 2. POST /v1/control/taskmarket, /tasks/{id}/action (with traversal guard), and GET /tasks page
	wantStatus(t, doReq(srv, tok, "POST", "/v1/control/taskmarket", controlTaskmarketRequest{}), 400)
	autoOn := true
	cfgDone := asyncReq(srv, tok, "POST", "/v1/control/taskmarket", controlTaskmarketRequest{Action: "configure", AutoAccept: &autoOn})
	replyCompanion(t, srv, pollCompanionNext(t, srv, "control-taskmarket"), 200, golden)
	wantStatus(t, <-cfgDone, 200)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/control/taskmarket/tasks/bad..id/action", controlTaskmarketTaskActionRequest{Action: "accept"}), 400)
	actDone := asyncReq(srv, tok, "POST", "/v1/control/taskmarket/tasks/6f9619ff-8b86-d011-b42d-00cf4fc964ff/action", controlTaskmarketTaskActionRequest{Action: "accept"})
	replyCompanion(t, srv, pollCompanionNext(t, srv, "control-taskmarket-task-action"), 200, golden)
	wantStatus(t, <-actDone, 200)
	pageDone := asyncReq(srv, tok, "GET", "/v1/control/taskmarket/tasks?limit=10&cursor=0", nil)
	replyCompanion(t, srv, pollCompanionNext(t, srv, "control-taskmarket-tasks"), 200, taskmarketTasksPage{Tasks: golden.Taskmarket.ActiveTasks})
	if rec := wantStatus(t, <-pageDone, 200); rec.Header().Get("X-Cloak-Signature") != companionSignature(digest(tok), rec.Body.Bytes()) {
		t.Fatal("missing or invalid X-Cloak-Signature on Taskmarket tasks page")
	}

	// 3. taskmarket_action approval signed with iOS p256-der-base64: prefix verifies cleanly
	ap := mustControl(t, srv, command{Command: "approval-create", Approval: &approvalCreateInput{
		ID: pendingID, Kind: "taskmarket_action", Title: "Claim task TM-8942", Summary: "Claim task with $0.05 fee cap",
		AmountMicroUSD: 50_000, FormattedAmount: "$0.05", SourceRail: "Taskmarket Vault", DestinationRail: "Base USDC · x402", Reason: "Face ID co-sign", TTLSeconds: 300,
	}}).(*approvalRecord)
	digestBytes := sha256.Sum256([]byte(strings.ToLower(ap.ID) + "|" + ap.ChallengeNonce + "|approved"))
	derSig, _ := ecdsa.SignASN1(rand.Reader, priv, digestBytes[:])
	prefixedSig := "p256-der-base64:" + base64.StdEncoding.EncodeToString(derSig)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/approvals/"+ap.ID+"/decision", approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: ap.ChallengeNonce, BiometricVerified: true, DecidedByDevice: "Companion iPhone", Signature: &prefixedSig,
	}), 200)
}

func TestAutoTLSAndWiFiInviteClearsStickyTailscale(t *testing.T) {
	srv, storePath := newTestServer(t, "Studio Mac")
	cfg1, pin1, err := loadOrCreateTLSConfig(storePath, "", "")
	if err != nil || cfg1 == nil || !validSPKIPin(pin1) { t.Fatalf("auto TLS failed: %v pin=%q", err, pin1) }
	_, pin2, err := loadOrCreateTLSConfig(storePath, "", "")
	if err != nil || pin1 != pin2 { t.Fatalf("expected stable SPKI pin across reload: %q vs %q (%v)", pin1, pin2, err) }
	srv.tlsSPKIPin = pin1
	m := mustControl(t, srv, command{Command: "invite", LAN: "http://192.168.1.42:17654", Server: "https://studio.tail1234.ts.net:8443"}).(map[string]string)
	if m["lan"] != "https://192.168.1.42:17654" || m["spkiPin"] != pin1 { t.Fatalf("expected HTTPS upgrade + SPKI pin: %+v", m) }
	if st := mustControl(t, srv, command{Command: "status"}).(status); st.TailscaleOrigin == "" { t.Fatal("expected Tailscale origin saved") }
	mustControl(t, srv, command{Command: "invite", LAN: "http://192.168.1.42:17654"})
	if st := mustControl(t, srv, command{Command: "status"}).(status); st.TailscaleOrigin != "" { t.Fatalf("expected Wi-Fi-only invite to clear sticky Tailscale origin, got %q", st.TailscaleOrigin) }
}
