package main

import (
	"bytes"
	"crypto/ed25519"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"io"
	"net/http/httptest"
	"net/url"
	"path/filepath"
	"strings"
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

func newTestPairedServer(t *testing.T) (*server, string, string) {
	t.Helper()
	srv, storePath := newTestServer(t, "Studio MacBook Pro")
	inv := mustControl(t, srv, command{
		Command: "invite", LAN: "http://192.168.1.42:17654", Server: "https://studio-mbp.tailnet.ts.net:8443",
		Bonjour: "Studio MacBook Pro", Fingerprint: "0123456789abcdef",
	}).(map[string]string)["invite"]
	deviceToken := token()
	wantStatus(t, doReq(srv, inv, "POST", "/v1/pair", map[string]string{"name": "Companion iPhone", "token": deviceToken}), 202)
	mustControl(t, srv, command{Command: "approve", ID: mustControl(t, srv, command{Command: "status"}).(status).RequestID})
	return srv, deviceToken, storePath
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
	srv, tok, _ := newTestPairedServer(t)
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

	good := approvalDecisionRequest{Decision: "approved", ChallengeNonce: created.ChallengeNonce, BiometricVerified: true, DecidedByDevice: "Companion iPhone"}
	wantStatus(t, doReq(srv, tok, "POST", "/v1/approvals/"+created.ID+"/decision", approvalDecisionRequest{Decision: "approved", ChallengeNonce: created.ChallengeNonce, DecidedByDevice: "Companion iPhone"}), 400)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/approvals/"+created.ID+"/decision", approvalDecisionRequest{Decision: "approved", ChallengeNonce: token(), BiometricVerified: true, DecidedByDevice: "Companion iPhone"}), 403)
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

	// POST /v1/control/apps toggles CloakDoor pause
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
