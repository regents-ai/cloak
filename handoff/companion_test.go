package main

import (
	"bytes"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"net/http/httptest"
	"net/url"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func newTestPairedServer(t *testing.T) (*server, string, string) {
	t.Helper()
	key := make([]byte, 32)
	if _, err := rand.Read(key); err != nil {
		t.Fatal(err)
	}
	storePath := filepath.Join(t.TempDir(), "handoff.sealed")
	st, err := openStorage(storePath, key)
	if err != nil {
		t.Fatal(err)
	}
	srv := newServer(st, "Sean MacBook Pro")

	invRes, err := srv.control(command{
		Command:     "invite",
		LAN:         "http://192.168.1.42:17654",
		Server:      "https://sean-mbp.tailnet.ts.net:8443",
		Bonjour:     "Sean MacBook Pro",
		Fingerprint: "0123456789abcdef",
	})
	if err != nil {
		t.Fatalf("invite failed: %v", err)
	}
	invMap := invRes.(map[string]string)
	inviteToken := invMap["invite"]
	deviceToken := token()

	pairBody, _ := json.Marshal(map[string]string{"name": "Sean iPhone", "token": deviceToken})
	req := httptest.NewRequest("POST", "/v1/pair", bytes.NewReader(pairBody))
	req.Header.Set("Authorization", "Bearer "+inviteToken)
	rec := httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != 202 {
		t.Fatalf("expected 202 from pair, got %d: %s", rec.Code, rec.Body.String())
	}

	statusRes, err := srv.control(command{Command: "status"})
	if err != nil {
		t.Fatal(err)
	}
	pendingID := statusRes.(status).RequestID
	if _, err := srv.control(command{Command: "approve", ID: pendingID}); err != nil {
		t.Fatalf("approve failed: %v", err)
	}
	return srv, deviceToken, storePath
}

func verifySignature(t *testing.T, bearerToken string, body []byte, header string) {
	t.Helper()
	deviceHash := digest(bearerToken)
	key := sha256.Sum256([]byte("cloak-companion-sig-v1:" + deviceHash))
	mac := hmac.New(sha256.New, key[:])
	_, _ = mac.Write(body)
	expected := "hmac-sha256=" + hex.EncodeToString(mac.Sum(nil))
	if header != expected {
		t.Fatalf("signature mismatch: got %q, want %q", header, expected)
	}
}

func strPtr(s string) *string { return &s }

func sampleWalletSummary(profile string) *walletSummary {
	if profile == "localOnly" || profile == "anonCloud" {
		return &walletSummary{
			Version:                1,
			GeneratedAt:            "2026-12-06T23:30:00Z",
			DeviceName:             "Sean MacBook Pro",
			SecurityProfile:        profile,
			TotalSpendableMicroUSD: 0,
			FormattedTotalUSD:      "$0.00",
			IsLowBalance:           false,
			Boundless: boundlessWalletSummary{
				Status: "disabled", ChainID: 4217, Network: "Tempo", Asset: "USDC.e",
			},
			Surplus: surplusWalletSummary{
				Status: "disabled", BillingMode: "wallet", ChainID: 8453, Network: "Base", Asset: "USDC",
			},
			Venice: veniceWalletSummary{
				Status: "disabled", BillingMode: "wallet", ChainID: 8453, Network: "Base", Asset: "USDC",
			},
			Arc: arcBridgeSummary{
				Status: "disabled", ChainID: 5042, Network: "Arc", Asset: "USDC",
			},
			Shielded: shieldedWalletSummary{
				Status: "locked", Network: "Ethereum", ChainID: 1, TorPosture: "offline",
			},
		}
	}
	return &walletSummary{
		Version:                1,
		GeneratedAt:            "2026-12-06T23:30:00Z",
		DeviceName:             "Sean MacBook Pro",
		SecurityProfile:        profile,
		TotalSpendableMicroUSD: 16_000_000,
		FormattedTotalUSD:      "$16.00",
		IsLowBalance:           false,
		Boundless: boundlessWalletSummary{
			Status:                "ready",
			ChainID:               4217,
			Network:               "Tempo",
			Asset:                 "USDC.e",
			DepositAddress:        strPtr("0x1111111111111111111111111111111111111111"),
			WalletBalanceMicroUSD: 1_000_000,
			ActiveDepositMicroUSD: 4_250_000,
			TotalMicroUSD:         5_250_000,
			CanRefill:             true,
		},
		Surplus: surplusWalletSummary{
			Status:                "ready",
			BillingMode:           "wallet",
			ChainID:               8453,
			Network:               "Base",
			Asset:                 "USDC",
			DepositAddress:        strPtr("0x2222222222222222222222222222222222222222"),
			WalletBalanceMicroUSD: 2_500_000,
			APICreditMicroUSD:     0,
			TotalMicroUSD:         2_500_000,
			CanRefill:             true,
		},
		Venice: veniceWalletSummary{
			Status:                "ready",
			BillingMode:           "wallet",
			ChainID:               8453,
			Network:               "Base",
			Asset:                 "USDC",
			DepositAddress:        strPtr("0x3333333333333333333333333333333333333333"),
			WalletBalanceMicroUSD: 2_250_000,
			USDCreditMicroUSD:     3_500_000,
			DIEMCreditMicroUSD:    0,
			TotalMicroUSD:         5_750_000,
			CanRefill:             true,
		},
		Arc: arcBridgeSummary{
			Status:                 "idle",
			ChainID:                5042,
			Network:                "Arc",
			Asset:                  "USDC",
			DepositAddress:         strPtr("0x4444444444444444444444444444444444444444"),
			ERC20BalanceMicroUSD:   2_500_000,
			GatewayBalanceMicroUSD: 0,
			TotalMicroUSD:          2_500_000,
			PendingCCTPBurns:       0,
			BridgeAvailable:        true,
			CanRefill:              true,
		},
		Shielded: shieldedWalletSummary{
			Status:              "ready",
			Network:             "Ethereum",
			ChainID:             1,
			TorPosture:          "connected",
			NoteCount:           2,
			ShieldedBalanceText: strPtr("0.25 ETH"),
			IsAvailable:         true,
		},
	}
}

func sampleGuardianBundle() *guardianBundle {
	salt := base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{0x42}, 32))
	cipher := base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{0xab}, 64))
	env := vaultEnvelope{
		Format:           vaultFormatName,
		Version:          1,
		KDF:              vaultKDFName,
		Rounds:           600_000,
		SaltBase64:       salt,
		CiphertextBase64: cipher,
	}
	return &guardianBundle{
		SchemaVersion: 1,
		BundleID:      "550e8400-e29b-41d4-a716-446655440000",
		DeviceName:    "Sean MacBook Pro",
		CreatedAt:     "2026-12-06T23:30:00Z",
		WalletKinds:   []string{"venice", "surplus", "tempo", "arc"},
		WalletAddresses: map[string]string{
			"venice":  "0x3333333333333333333333333333333333333333",
			"surplus": "0x2222222222222222222222222222222222222222",
			"tempo":   "0x1111111111111111111111111111111111111111",
			"arc":     "0x4444444444444444444444444444444444444444",
		},
		EnvelopeSHA256: computeVaultEnvelopeSHA256(env),
		Envelope:       env,
	}
}

func TestPairingPayloadLANAndTailscale(t *testing.T) {
	key := make([]byte, 32)
	_, _ = rand.Read(key)
	st, err := openStorage(filepath.Join(t.TempDir(), "s.sealed"), key)
	if err != nil {
		t.Fatal(err)
	}
	srv := newServer(st, "Studio Mac")

	// Dual LAN + Tailscale
	res, err := srv.control(command{
		Command:     "invite",
		LAN:         "http://192.168.10.5:17654",
		Server:      "https://studio.tail1234.ts.net:8443",
		Bonjour:     "Studio Mac",
		Fingerprint: "abcdef0123456789",
	})
	if err != nil {
		t.Fatalf("dual invite failed: %v", err)
	}
	m := res.(map[string]string)
	parsed, err := url.Parse(m["url"])
	if err != nil {
		t.Fatal(err)
	}
	if parsed.Scheme != "regentsmobile" || parsed.Host != "cloak-pair" {
		t.Fatalf("unexpected pairing scheme/host: %s", m["url"])
	}
	q := parsed.Query()
	if q.Get("v") != "2" || q.Get("lan") != "http://192.168.10.5:17654" ||
		q.Get("server") != "https://studio.tail1234.ts.net:8443" ||
		q.Get("bonjour") != "Studio Mac" || q.Get("fp") != "abcdef0123456789" || q.Get("invite") == "" {
		t.Fatalf("missing expected query params: %v", q)
	}
	if m["qrPNG"] == "" {
		t.Fatal("expected QR PNG")
	}

	// LAN-only with .local mDNS hostname works with zero Tailscale config.
	if _, err := srv.control(command{Command: "invite", LAN: "http://studio-mac.local:17654"}); err != nil {
		t.Fatalf("LAN-only .local invite failed: %v", err)
	}

	// Reject public internet HTTP as LAN origin.
	if _, err := srv.control(command{Command: "invite", LAN: "http://8.8.8.8:17654"}); err == nil {
		t.Fatal("expected public IP LAN origin to be rejected")
	}
	// Reject non-.ts.net server.
	if _, err := srv.control(command{Command: "invite", Server: "https://evil.example.com:8443"}); err == nil {
		t.Fatal("expected non-.ts.net server to be rejected")
	}
	// Reject invalid fingerprint.
	if _, err := srv.control(command{Command: "invite", LAN: "http://10.0.0.5:17654", Fingerprint: "not-hex"}); err == nil {
		t.Fatal("expected invalid fingerprint to be rejected")
	}
}

func TestWalletsSummarySignedAndRedacted(t *testing.T) {
	srv, deviceToken, _ := newTestPairedServer(t)

	// Unauthenticated request blocked.
	req := httptest.NewRequest("GET", "/v1/wallets/summary", nil)
	rec := httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != 401 {
		t.Fatalf("expected 401, got %d", rec.Code)
	}

	// Browser Origin blocked.
	req = httptest.NewRequest("GET", "/v1/wallets/summary", nil)
	req.Header.Set("Origin", "https://evil.example")
	req.Header.Set("Authorization", "Bearer "+deviceToken)
	rec = httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != 403 {
		t.Fatalf("expected 403, got %d", rec.Code)
	}

	// Redaction: reject private key leak, filesystem path leak, restricted profile violation, bad address.
	badKey := sampleWalletSummary("privateCloud")
	badKey.Shielded.ShieldedBalanceText = strPtr("0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
	if _, err := srv.control(command{Command: "wallets-summary-set", WalletSummary: badKey}); err == nil {
		t.Fatal("expected 64-hex private key leak to be rejected")
	}

	badPath := sampleWalletSummary("privateCloud")
	badPath.DeviceName = "/Users/sean/secret"
	if _, err := srv.control(command{Command: "wallets-summary-set", WalletSummary: badPath}); err == nil {
		t.Fatal("expected local filesystem path leak to be rejected")
	}

	badProfile := sampleWalletSummary("privateCloud")
	badProfile.SecurityProfile = "localOnly"
	if _, err := srv.control(command{Command: "wallets-summary-set", WalletSummary: badProfile}); err == nil {
		t.Fatal("expected enabled cloud wallets under localOnly to be rejected")
	}

	badAddr := sampleWalletSummary("privateCloud")
	badAddr.Venice.DepositAddress = strPtr("not-an-evm-address")
	if _, err := srv.control(command{Command: "wallets-summary-set", WalletSummary: badAddr}); err == nil {
		t.Fatal("expected invalid EVM deposit address to be rejected")
	}

	// Valid summary cached and served on both /v1/wallets/summary and /wallets/summary with valid signature.
	valid := sampleWalletSummary("privateCloud")
	if _, err := srv.control(command{Command: "wallets-summary-set", WalletSummary: valid}); err != nil {
		t.Fatalf("wallets-summary-set failed: %v", err)
	}

	for _, path := range []string{"/v1/wallets/summary", "/wallets/summary"} {
		req = httptest.NewRequest("GET", path, nil)
		req.Header.Set("Authorization", "Bearer "+deviceToken)
		rec = httptest.NewRecorder()
		srv.ServeHTTP(rec, req)
		if rec.Code != 200 {
			t.Fatalf("%s expected 200, got %d: %s", path, rec.Code, rec.Body.String())
		}
		verifySignature(t, deviceToken, rec.Body.Bytes(), rec.Header().Get("X-Cloak-Signature"))
		var got walletSummary
		if err := strict(bytes.NewReader(rec.Body.Bytes()), &got); err != nil {
			t.Fatalf("strict decode failed: %v", err)
		}
		if got.TotalSpendableMicroUSD != 16_000_000 || got.Venice.DepositAddress == nil {
			t.Fatalf("unexpected summary content: %+v", got)
		}
	}

	// Valid localOnly summary works too.
	if _, err := srv.control(command{Command: "wallets-summary-set", WalletSummary: sampleWalletSummary("localOnly")}); err != nil {
		t.Fatalf("localOnly summary should succeed: %v", err)
	}
}

func TestApprovalsStateMachine(t *testing.T) {
	srv, deviceToken, _ := newTestPairedServer(t)
	now := time.Date(2026, 12, 6, 23, 30, 0, 0, time.UTC)
	srv.clock = func() time.Time { return now }

	// Reject local path in reason.
	if _, err := srv.control(command{
		Command: "approval-create",
		Approval: &approvalCreateInput{
			ID:              "11111111-1111-1111-1111-111111111111",
			Kind:            "arc_bridge",
			Title:           "Bridge $150 USDC",
			Summary:         "Arc to Base",
			AmountMicroUSD:  150_000_000,
			FormattedAmount: "$150.00 USDC",
			SourceRail:      "arc",
			DestinationRail: "base",
			Reason:          "Loaded from /Users/sean/vault",
		},
	}); err == nil {
		t.Fatal("expected local path leak in approval to be rejected")
	}

	createdAny, err := srv.control(command{
		Command: "approval-create",
		Approval: &approvalCreateInput{
			ID:                 "11111111-1111-1111-1111-111111111111",
			Kind:               "arc_bridge",
			Title:              "Bridge $150.00 USDC via Arc",
			Summary:            "Move $150.00 USDC from Arc Mainnet to Base.",
			AmountMicroUSD:     150_000_000,
			FormattedAmount:    "$150.00 USDC",
			SourceRail:         "arc",
			DestinationRail:    "base",
			DestinationAddress: strPtr("0x3333333333333333333333333333333333333333"),
			Reason:             "Exceeds daily auto-approve cap ($50.00)",
			TTLSeconds:         300,
		},
	})
	if err != nil {
		t.Fatalf("approval-create failed: %v", err)
	}
	created := createdAny.(*approvalRecord)
	if created.Status != "pending" || !validToken(created.ChallengeNonce) {
		t.Fatalf("unexpected created approval: %+v", created)
	}

	// GET /v1/approvals/pending lists it.
	req := httptest.NewRequest("GET", "/v1/approvals/pending", nil)
	req.Header.Set("Authorization", "Bearer "+deviceToken)
	rec := httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != 200 || !strings.Contains(rec.Body.String(), created.ID) {
		t.Fatalf("expected pending approval, got %d: %s", rec.Code, rec.Body.String())
	}

	// Approve without biometricVerified -> 400.
	noBio, _ := json.Marshal(approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: created.ChallengeNonce, BiometricVerified: false, DecidedByDevice: "Sean iPhone",
	})
	req = httptest.NewRequest("POST", "/v1/approvals/"+created.ID+"/decision", bytes.NewReader(noBio))
	req.Header.Set("Authorization", "Bearer "+deviceToken)
	rec = httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != 400 {
		t.Fatalf("expected 400 without biometric verification, got %d", rec.Code)
	}

	// Approve with wrong nonce -> 403.
	wrongNonce, _ := json.Marshal(approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: token(), BiometricVerified: true, DecidedByDevice: "Sean iPhone",
	})
	req = httptest.NewRequest("POST", "/v1/approvals/"+created.ID+"/decision", bytes.NewReader(wrongNonce))
	req.Header.Set("Authorization", "Bearer "+deviceToken)
	rec = httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != 403 {
		t.Fatalf("expected 403 on nonce mismatch, got %d", rec.Code)
	}

	// Valid biometric approval via unprefixed alias -> 200.
	goodApprove, _ := json.Marshal(approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: created.ChallengeNonce, BiometricVerified: true, DecidedByDevice: "Sean iPhone",
	})
	req = httptest.NewRequest("POST", "/approvals/"+created.ID+"/decision", bytes.NewReader(goodApprove))
	req.Header.Set("Authorization", "Bearer "+deviceToken)
	rec = httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != 200 {
		t.Fatalf("expected 200 on approval, got %d: %s", rec.Code, rec.Body.String())
	}

	// Replay / second decision -> 409 Conflict.
	req = httptest.NewRequest("POST", "/v1/approvals/"+created.ID+"/decision", bytes.NewReader(goodApprove))
	req.Header.Set("Authorization", "Bearer "+deviceToken)
	rec = httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != 409 {
		t.Fatalf("expected 409 on replay decision, got %d", rec.Code)
	}

	// Create second approval and advance clock past TTL -> 410 Gone.
	expAny, err := srv.control(command{
		Command: "approval-create",
		Approval: &approvalCreateInput{
			ID:              "22222222-2222-2222-2222-222222222222",
			Kind:            "shielded_withdrawal",
			Title:           "Withdraw 0.5 ETH",
			Summary:         "Shielded pool withdrawal",
			AmountMicroUSD:  1_200_000_000,
			FormattedAmount: "0.50 ETH",
			SourceRail:      "shielded",
			DestinationRail: "ethereum",
			Reason:          "Shielded withdrawal always requires Face ID co-sign",
			TTLSeconds:      60,
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	expRec := expAny.(*approvalRecord)
	now = now.Add(61 * time.Second)

	lateBody, _ := json.Marshal(approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: expRec.ChallengeNonce, BiometricVerified: true, DecidedByDevice: "Sean iPhone",
	})
	req = httptest.NewRequest("POST", "/v1/approvals/"+expRec.ID+"/decision", bytes.NewReader(lateBody))
	req.Header.Set("Authorization", "Bearer "+deviceToken)
	rec = httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != 410 {
		t.Fatalf("expected 410 for expired approval, got %d", rec.Code)
	}
}

func TestGuardianBundleIntegrityAndSignature(t *testing.T) {
	srv, deviceToken, _ := newTestPairedServer(t)

	// Missing guardian bundle -> 404 JSON error.
	req := httptest.NewRequest("GET", "/v1/vault/guardian-bundle", nil)
	req.Header.Set("Authorization", "Bearer "+deviceToken)
	rec := httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != 404 || !strings.Contains(rec.Body.String(), "no_guardian_bundle") {
		t.Fatalf("expected 404 no_guardian_bundle, got %d: %s", rec.Code, rec.Body.String())
	}

	// Tampered checksum rejected.
	tampered := sampleGuardianBundle()
	tampered.EnvelopeSHA256 = strings.Repeat("0", 64)
	if _, err := srv.control(command{Command: "vault-guardian-set", GuardianBundle: tampered}); err == nil {
		t.Fatal("expected tampered checksum to be rejected")
	}

	// Weak PBKDF2 rounds rejected.
	weak := sampleGuardianBundle()
	weak.Envelope.Rounds = 1000
	weak.EnvelopeSHA256 = computeVaultEnvelopeSHA256(weak.Envelope)
	if _, err := srv.control(command{Command: "vault-guardian-set", GuardianBundle: weak}); err == nil {
		t.Fatal("expected weak PBKDF2 rounds to be rejected")
	}

	// Valid bundle staged and served with valid HMAC signature on both routes.
	good := sampleGuardianBundle()
	if _, err := srv.control(command{Command: "vault-guardian-set", GuardianBundle: good}); err != nil {
		t.Fatalf("vault-guardian-set failed: %v", err)
	}

	for _, path := range []string{"/v1/vault/guardian-bundle", "/vault/guardian-bundle"} {
		req = httptest.NewRequest("GET", path, nil)
		req.Header.Set("Authorization", "Bearer "+deviceToken)
		rec = httptest.NewRecorder()
		srv.ServeHTTP(rec, req)
		if rec.Code != 200 {
			t.Fatalf("%s expected 200, got %d: %s", path, rec.Code, rec.Body.String())
		}
		verifySignature(t, deviceToken, rec.Body.Bytes(), rec.Header().Get("X-Cloak-Signature"))
		if strings.Contains(rec.Body.String(), "privateKey") {
			t.Fatal("guardian bundle must never contain plaintext private keys")
		}
	}

	// Revoke wipes guardian bundle.
	if _, err := srv.control(command{Command: "revoke"}); err != nil {
		t.Fatal(err)
	}
	if srv.store.data.GuardianBundle != nil {
		t.Fatal("expected revoke to clear guardian bundle")
	}
}

func TestChatTurnBrokerAndFolderAuthorization(t *testing.T) {
	srv, deviceToken, _ := newTestPairedServer(t)
	sharedFolder := strings.Repeat("a", 64)
	unsharedFolder := strings.Repeat("b", 64)

	st := srv.store.data
	pairID := st.Device.Hash
	if _, err := srv.control(command{Command: "share-folder", ID: pairID, FolderID: sharedFolder, Shared: true}); err != nil {
		t.Fatal(err)
	}

	// Unshared folder is rejected with 403.
	badTurn, _ := json.Marshal(chatTurnRequest{
		TurnID:          "33333333-3333-3333-3333-333333333333",
		Prompt:          "Read unshared folder",
		SharedFolderIDs: []string{unsharedFolder},
	})
	req := httptest.NewRequest("POST", "/v1/chat/turn", bytes.NewReader(badTurn))
	req.Header.Set("Authorization", "Bearer "+deviceToken)
	rec := httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != 403 {
		t.Fatalf("expected 403 for unshared folder, got %d", rec.Code)
	}

	// Valid turn dispatched to desktop companion broker and returned cleanly.
	turnID := "44444444-4444-4444-4444-444444444444"
	goodTurn, _ := json.Marshal(chatTurnRequest{
		TurnID:          turnID,
		Prompt:          "Summarize notes",
		SharedFolderIDs: []string{sharedFolder},
	})

	done := make(chan *httptest.ResponseRecorder, 1)
	go func() {
		r := httptest.NewRequest("POST", "/chat/turn", bytes.NewReader(goodTurn))
		r.Header.Set("Authorization", "Bearer "+deviceToken)
		w := httptest.NewRecorder()
		srv.ServeHTTP(w, r)
		done <- w
	}()

	// Poll companion-next as Mac desktop host would.
	var ticket string
	for range 50 {
		nextAny, err := srv.control(command{Command: "companion-next"})
		if err != nil {
			t.Fatal(err)
		}
		b, _ := json.Marshal(nextAny)
		var delivery struct {
			Request *companionRequest `json:"request"`
		}
		_ = json.Unmarshal(b, &delivery)
		if delivery.Request != nil {
			ticket = delivery.Request.Ticket
			break
		}
		time.Sleep(5 * time.Millisecond)
	}
	if ticket == "" {
		t.Fatal("desktop host never received chat-turn request")
	}

	replyBytes, _ := json.Marshal(chatTurnResponse{
		TurnID:              turnID,
		ThreadID:            turnID,
		Answer:              "Architecture summary from local Gemma.",
		Model:               "gemma-4-e4b-it (Local)",
		Route:               "cloak_mac_local",
		SecurityProfile:     "localOnly",
		GroundedFolderNames: []string{"Architecture"},
		LatencyMs:           410,
		CompletedAt:         "2026-12-06T23:31:00Z",
	})
	if _, err := srv.control(command{
		Command:           "companion-reply",
		ID:                ticket,
		CompanionResponse: &companionResponse{Code: 200, Body: replyBytes},
	}); err != nil {
		t.Fatal(err)
	}

	w := <-done
	if w.Code != 200 {
		t.Fatalf("expected 200 from chat/turn, got %d: %s", w.Code, w.Body.String())
	}
	var resp chatTurnResponse
	if err := strict(bytes.NewReader(w.Body.Bytes()), &resp); err != nil {
		t.Fatal(err)
	}
	if resp.Route != "cloak_mac_local" || resp.Answer != "Architecture summary from local Gemma." {
		t.Fatalf("unexpected chat turn response: %+v", resp)
	}
}

func TestWalletsSummaryLiveBrokerFallbackAndChatPathLeakRejection(t *testing.T) {
	srv, deviceToken, storePath := newTestPairedServer(t)

	// 1. Live broker fallback when walletCache is empty.
	summaryDone := make(chan *httptest.ResponseRecorder, 1)
	go func() {
		r := httptest.NewRequest("GET", "/v1/wallets/summary", nil)
		r.Header.Set("Authorization", "Bearer "+deviceToken)
		w := httptest.NewRecorder()
		srv.ServeHTTP(w, r)
		summaryDone <- w
	}()

	var ticket string
	for range 50 {
		nextAny, err := srv.control(command{Command: "companion-next"})
		if err != nil {
			t.Fatal(err)
		}
		b, _ := json.Marshal(nextAny)
		var delivery struct {
			Request *companionRequest `json:"request"`
		}
		_ = json.Unmarshal(b, &delivery)
		if delivery.Request != nil && delivery.Request.Operation == "wallets-summary" {
			ticket = delivery.Request.Ticket
			break
		}
		time.Sleep(5 * time.Millisecond)
	}
	if ticket == "" {
		t.Fatal("desktop host never received wallets-summary request")
	}
	summaryBytes, _ := json.Marshal(sampleWalletSummary("privateCloud"))
	if _, err := srv.control(command{
		Command:           "companion-reply",
		ID:                ticket,
		CompanionResponse: &companionResponse{Code: 200, Body: summaryBytes},
	}); err != nil {
		t.Fatal(err)
	}
	sw := <-summaryDone
	if sw.Code != 200 {
		t.Fatalf("expected 200 from live wallets/summary broker, got %d: %s", sw.Code, sw.Body.String())
	}
	verifySignature(t, deviceToken, sw.Body.Bytes(), sw.Header().Get("X-Cloak-Signature"))

	// 2. Chat turn rejects path separators in groundedFolderNames or non-local route.
	turnID := "55555555-5555-5555-5555-555555555555"
	turnBody, _ := json.Marshal(chatTurnRequest{TurnID: turnID, Prompt: "Hello"})
	chatDone := make(chan *httptest.ResponseRecorder, 1)
	go func() {
		r := httptest.NewRequest("POST", "/v1/chat/turn", bytes.NewReader(turnBody))
		r.Header.Set("Authorization", "Bearer "+deviceToken)
		w := httptest.NewRecorder()
		srv.ServeHTTP(w, r)
		chatDone <- w
	}()
	ticket = ""
	for range 50 {
		nextAny, err := srv.control(command{Command: "companion-next"})
		if err != nil {
			t.Fatal(err)
		}
		b, _ := json.Marshal(nextAny)
		var delivery struct {
			Request *companionRequest `json:"request"`
		}
		_ = json.Unmarshal(b, &delivery)
		if delivery.Request != nil && delivery.Request.Operation == "chat-turn" {
			ticket = delivery.Request.Ticket
			break
		}
		time.Sleep(5 * time.Millisecond)
	}
	leakedReply, _ := json.Marshal(chatTurnResponse{
		TurnID:              turnID,
		ThreadID:            turnID,
		Answer:              "Answer",
		Model:               "gemma-4",
		Route:               "cloak_mac_local",
		SecurityProfile:     "localOnly",
		GroundedFolderNames: []string{"/Users/sean/Documents"},
		LatencyMs:           100,
		CompletedAt:         "2026-12-06T23:31:00Z",
	})
	if _, err := srv.control(command{
		Command:           "companion-reply",
		ID:                ticket,
		CompanionResponse: &companionResponse{Code: 200, Body: leakedReply},
	}); err != nil {
		t.Fatal(err)
	}
	cw := <-chatDone
	if cw.Code != 500 {
		t.Fatalf("expected 500 when groundedFolderNames leaks path, got %d", cw.Code)
	}

	// 3. Approval cancellation transitions to cancelled and blocks late decision with 409.
	cancelID := "66666666-6666-6666-6666-666666666666"
	createdAny, err := srv.control(command{
		Command: "approval-create",
		Approval: &approvalCreateInput{
			ID:              cancelID,
			Kind:            "spend_cap_override",
			Title:           "Spend $60",
			Summary:         "Top-up above cap",
			AmountMicroUSD:  60_000_000,
			FormattedAmount: "$60.00",
			SourceRail:      "base",
			DestinationRail: "venice",
			Reason:          "Above daily cap",
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	created := createdAny.(*approvalRecord)
	if _, err := srv.control(command{Command: "approval-cancel", ID: cancelID}); err != nil {
		t.Fatalf("approval-cancel failed: %v", err)
	}
	decBody, _ := json.Marshal(approvalDecisionRequest{
		Decision: "approved", ChallengeNonce: created.ChallengeNonce, BiometricVerified: true, DecidedByDevice: "iPhone",
	})
	req := httptest.NewRequest("POST", "/v1/approvals/"+cancelID+"/decision", bytes.NewReader(decBody))
	req.Header.Set("Authorization", "Bearer "+deviceToken)
	rec := httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	if rec.Code != 409 {
		t.Fatalf("expected 409 for cancelled approval, got %d", rec.Code)
	}
	_ = storePath
}

func TestCompanionRejectsWindowsAndLinuxPathLeaks(t *testing.T) {
	leaks := []string{
		`C:\Users\alice\AppData\Local\RegentsCloak\wallet.json`,
		`{"deviceName":"C:\\Users\\alice\\Desktop"}`,
		`{"deviceName":"C:/ProgramData/RegentsCloak"}`,
		`{"deviceName":"/home/alice/.config/regents-cloak"}`,
		`{"deviceName":"/root/.local/share/regents-cloak"}`,
	}
	for _, sample := range leaks {
		if !containsForbiddenLeak(sample) {
			t.Fatalf("expected leak guard to reject %q", sample)
		}
	}

	// Wallet summary redaction rejects Windows & Linux home paths in deviceName.
	for _, badName := range []string{`C:\Users\alice\PC`, `/home/alice/workstation`} {
		s := sampleWalletSummary("privateCloud")
		s.DeviceName = badName
		if _, err := validateWalletSummary(s); err == nil {
			t.Fatalf("expected validateWalletSummary to reject deviceName %q", badName)
		}
	}

	// Chat turn response validation rejects Windows & Linux local paths in model name.
	turnID := "77777777-7777-7777-7777-777777777777"
	for _, badModel := range []string{`C:\Users\alice\models\qwen.gguf`, `/home/alice/models/qwen.gguf`} {
		body, _ := json.Marshal(chatTurnResponse{
			TurnID:              turnID,
			ThreadID:            turnID,
			Answer:              "Answer",
			Model:               badModel,
			Route:               "cloak_mac_local",
			SecurityProfile:     "localOnly",
			GroundedFolderNames: []string{},
			LatencyMs:           42,
			CompletedAt:         "2026-12-06T23:45:00Z",
		})
		if _, err := validateChatTurnResponse(body, turnID); err == nil {
			t.Fatalf("expected validateChatTurnResponse to reject model %q", badModel)
		}
	}
}
