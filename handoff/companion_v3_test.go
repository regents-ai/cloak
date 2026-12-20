package main

import (
	"bufio"
	"bytes"
	"crypto/ecdsa"
	"crypto/ed25519"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
)

func TestAllSharedJcsVectorsMatchGoJcsImplementation(t *testing.T) {
	raw, err := os.ReadFile(filepath.Join("..", "reference", "fixtures", "jcs-policy-vectors.v1.json"))
	if err != nil {
		t.Fatalf("read shared jcs vectors: %v", err)
	}
	var doc struct {
		Vectors []struct {
			Name                    string          `json:"name"`
			Payload                 json.RawMessage `json:"payload"`
			CanonicalJSON           string          `json:"canonicalJson"`
			SHA256                  string          `json:"sha256"`
			DecisionSigningPayloads map[string]struct {
				Payload string `json:"payload"`
				SHA256  string `json:"sha256"`
			} `json:"decisionSigningPayloads"`
		} `json:"vectors"`
		InvalidPayloads []struct {
			Name          string `json:"name"`
			RawJSON       string `json:"rawJson"`
			ExpectedError string `json:"expectedError"`
		} `json:"invalidPayloads"`
	}
	if err := json.Unmarshal(raw, &doc); err != nil {
		t.Fatalf("unmarshal vectors: %v", err)
	}
	if len(doc.Vectors) < 9 {
		t.Fatalf("expected >= 9 shared JCS vectors, got %d", len(doc.Vectors))
	}
	hashes := make(map[string]string, len(doc.Vectors))
	for _, v := range doc.Vectors {
		canon, err := canonicalJCSBytes(v.Payload)
		if err != nil {
			t.Fatalf("canonicalJCSBytes(%s): %v", v.Name, err)
		}
		if string(canon) != v.CanonicalJSON {
			t.Fatalf("canonical mismatch on %s:\ngot:  %s\nwant: %s", v.Name, string(canon), v.CanonicalJSON)
		}
		sum := sha256.Sum256(canon)
		gotHash := "sha256:" + hex.EncodeToString(sum[:])
		if gotHash != v.SHA256 {
			t.Fatalf("sha256 mismatch on %s: got %s want %s", v.Name, gotHash, v.SHA256)
		}
		hashes[v.Name] = gotHash

		if len(v.DecisionSigningPayloads) > 0 {
			var b approvalBindingV3
			if err := json.Unmarshal(v.Payload, &b); err != nil {
				t.Fatalf("unmarshal approvalBindingV3(%s): %v", v.Name, err)
			}
			bCanon, err := canonicalApprovalBindingV3Bytes(b)
			if err != nil {
				t.Fatalf("canonicalApprovalBindingV3Bytes(%s): %v", v.Name, err)
			}
			if string(bCanon) != v.CanonicalJSON {
				t.Fatalf("struct canonical mismatch on %s:\ngot:  %s\nwant: %s", v.Name, string(bCanon), v.CanonicalJSON)
			}
			for decision, want := range v.DecisionSigningPayloads {
				gotPayload := "v3|" + decision + "|" + string(bCanon)
				if gotPayload != want.Payload {
					t.Fatalf("signing payload mismatch on %s/%s", v.Name, decision)
				}
				pSum := sha256.Sum256([]byte(gotPayload))
				gotPHash := "sha256:" + hex.EncodeToString(pSum[:])
				if gotPHash != want.SHA256 {
					t.Fatalf("signing sha256 mismatch on %s/%s: got %s want %s", v.Name, decision, gotPHash, want.SHA256)
				}
			}
		}
	}
	if hashes["absent_vs_null_absent"] == hashes["absent_vs_null_explicit_null"] {
		t.Fatal("absent and explicit null vectors must produce distinct digests")
	}
	sciCanon, err := canonicalJCSBytes([]byte(`{"b":1000000.0,"a":1e6,"c":-0.0}`))
	if err != nil || string(sciCanon) != `{"a":1000000,"b":1000000,"c":0}` {
		t.Fatalf("scientific integral normalization mismatch: got %q err=%v", string(sciCanon), err)
	}
	if len(doc.InvalidPayloads) < 4 {
		t.Fatalf("expected >= 4 invalidPayloads, got %d", len(doc.InvalidPayloads))
	}
	for _, bad := range doc.InvalidPayloads {
		_, err := canonicalJCSBytes([]byte(bad.RawJSON))
		if err == nil {
			t.Fatalf("expected error %s on invalid payload %s, got nil", bad.ExpectedError, bad.Name)
		}
		switch bad.ExpectedError {
		case "duplicateKey":
			if !errors.Is(err, errJcsDuplicateKey) {
				t.Fatalf("invalid payload %s: expected errJcsDuplicateKey, got %v", bad.Name, err)
			}
		case "unsupportedNumber":
			if !errors.Is(err, errJcsUnsupportedNumber) {
				t.Fatalf("invalid payload %s: expected errJcsUnsupportedNumber, got %v", bad.Name, err)
			}
		default:
			t.Fatalf("unexpected expectedError %q on %s", bad.ExpectedError, bad.Name)
		}
	}
}

func TestApprovalBindingV3MatchesSharedJcsVectors(t *testing.T) {
	raw, err := os.ReadFile(filepath.Join("..", "reference", "fixtures", "jcs-policy-vectors.v1.json"))
	if err != nil {
		t.Fatalf("read shared jcs vectors: %v", err)
	}
	var doc struct {
		Vectors []struct {
			Name          string          `json:"name"`
			Payload       json.RawMessage `json:"payload"`
			CanonicalJSON string          `json:"canonicalJson"`
			SHA256        string          `json:"sha256"`
		} `json:"vectors"`
	}
	if err := json.Unmarshal(raw, &doc); err != nil {
		t.Fatalf("unmarshal vectors: %v", err)
	}
	found := false
	for _, v := range doc.Vectors {
		if v.Name != "approval_binding_v3_claim_and_fund" {
			continue
		}
		found = true
		var b approvalBindingV3
		if err := json.Unmarshal(v.Payload, &b); err != nil {
			t.Fatalf("unmarshal binding: %v", err)
		}
		canon, err := canonicalApprovalBindingV3Bytes(b)
		if err != nil {
			t.Fatalf("canonical bytes: %v", err)
		}
		if string(canon) != v.CanonicalJSON {
			t.Fatalf("canonical mismatch:\ngot:  %s\nwant: %s", string(canon), v.CanonicalJSON)
		}
		sum := sha256.Sum256(canon)
		gotHash := "sha256:" + hex.EncodeToString(sum[:])
		if gotHash != v.SHA256 {
			t.Fatalf("hash mismatch: got %s want %s", gotHash, v.SHA256)
		}

		// Sign and verify with Ed25519 key; tampering policyEpoch or stage must fail.
		pub, priv, err := ed25519.GenerateKey(rand.Reader)
		if err != nil {
			t.Fatalf("keygen: %v", err)
		}
		pubStr := "ed25519-base64:" + base64.StdEncoding.EncodeToString(pub)
		msg := append([]byte("v3|approved|"), canon...)
		sig := "ed25519-base64:" + base64.StdEncoding.EncodeToString(ed25519.Sign(priv, msg))
		if !verifyApprovalBindingV3Signature(pubStr, sig, b, "approved") {
			t.Fatal("expected valid ApprovalBindingV3 signature to verify")
		}
		// Decision-flip replay MUST fail: "approved" signature rejected for "rejected", and bare canon rejected.
		if verifyApprovalBindingV3Signature(pubStr, sig, b, "rejected") {
			t.Fatal("expected decision-flip replay to fail closed")
		}
		bareSig := "ed25519-base64:" + base64.StdEncoding.EncodeToString(ed25519.Sign(priv, canon))
		if verifyApprovalBindingV3Signature(pubStr, bareSig, b, "approved") {
			t.Fatal("expected bare canon signature without decision prefix to fail closed")
		}
		tamperedStage := b
		tamperedStage.Stage = "finalPublish"
		if verifyApprovalBindingV3Signature(pubStr, sig, tamperedStage, "approved") {
			t.Fatal("expected ClaimOrFund signature to fail verification on FinalPublish")
		}
		tamperedEpoch := b
		tamperedEpoch.PolicyEpoch = b.PolicyEpoch + 1
		if verifyApprovalBindingV3Signature(pubStr, sig, tamperedEpoch, "approved") {
			t.Fatal("expected signature to fail verification on PolicyEpoch drift")
		}
	}
	if !found {
		t.Fatal("approval_binding_v3_claim_and_fund vector missing")
	}
}

func TestApprovalBindingV3LivePolicyEpochDriftAndMonotonicLockdown(t *testing.T) {
	srv, tok, priv, _ := newTestPairedSignedServer(t)
	now := time.Date(2026, 12, 14, 18, 0, 0, 0, time.UTC)
	srv.clock = func() time.Time { return now }
	mustControl(t, srv, command{Command: "policy-epoch-set", PolicyEpoch: 4})

	ap := mustControl(t, srv, command{
		Command: "approval-create",
		Approval: &approvalCreateInput{
			ID:                   "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb1",
			Kind:                 "taskmarket_action",
			Title:                "Claim Task #42",
			Summary:              "Claim verified USDC bounty on Base.",
			AmountMicroUSD:       2_500_000,
			FormattedAmount:      "$2.50",
			SourceRail:           "taskmarket",
			DestinationRail:      "base",
			Reason:               "Taskmarket claim requires owner confirmation.",
			TTLSeconds:           300,
			SchemaVersion:        3,
			Stage:                "claimOrFund",
			ArtifactOrArgsSha256: "sha256:" + "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
			Currency:             "USDC",
			PolicyEpoch:          4,
			PostureHash:          "sha256:" + "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
			ApprovingPrincipalID: "11111111-1111-4111-8111-111111111111",
		},
	}).(*approvalRecord)

	// Verify GET /v1/approvals/pending signs its response with X-Cloak-Signature (HMAC-SHA256).
	pw := wantStatus(t, doReq(srv, tok, "GET", "/v1/approvals/pending", nil), 200)
	wantSig := companionSignature(digest(tok), pw.Body.Bytes())
	if got := pw.Header().Get("X-Cloak-Signature"); got != wantSig {
		t.Fatalf("expected signed GET /v1/approvals/pending (%s), got %q", wantSig, got)
	}

	// Verify P-256 ApprovalBindingV3 signatures with both current ("p256-der-base64:") and legacy ("ecdsa-p256-sha256=") prefixes.
	p256Key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	pubRaw := make([]byte, 65)
	pubRaw[0] = 0x04
	p256Key.PublicKey.X.FillBytes(pubRaw[1:33])
	p256Key.PublicKey.Y.FillBytes(pubRaw[33:65])
	p256Pub := "p256-x963-base64:" + base64.StdEncoding.EncodeToString(pubRaw)
	p256Binding := approvalBindingV3{
		ApprovalID:           ap.ID,
		ApprovingDeviceID:    "Companion Phone",
		ApprovingPrincipalID: ap.ApprovingPrincipalID,
		ArtifactOrArgsSha256: ap.ArtifactOrArgsSha256,
		ChallengeNonce:       ap.ChallengeNonce,
		Currency:             ap.Currency,
		Destination:          ap.DestinationRail,
		ExpiresAtRfc3339:     ap.ExpiresAt,
		MaxCostMicroUsd:      ap.AmountMicroUSD,
		OperationKind:        ap.Kind,
		PolicyEpoch:          4,
		PostureHash:          ap.PostureHash,
		SchemaVersion:        3,
		Stage:                ap.Stage,
	}
	p256Canon, err := canonicalApprovalBindingV3Bytes(p256Binding)
	if err != nil {
		t.Fatal(err)
	}
	p256Digest := sha256.Sum256(append([]byte("v3|approved|"), p256Canon...))
	derSig, err := ecdsa.SignASN1(rand.Reader, p256Key, p256Digest[:])
	if err != nil {
		t.Fatal(err)
	}
	for _, prefix := range []string{"p256-der-base64:", "ecdsa-p256-sha256="} {
		if !verifyApprovalBindingV3Signature(p256Pub, prefix+base64.StdEncoding.EncodeToString(derSig), p256Binding, "approved") {
			t.Fatalf("expected P-256 ApprovalBindingV3 signature with prefix %q to verify", prefix)
		}
	}

	// Tighten Mac posture from epoch 4 -> 5 while approval is pending.
	mustControl(t, srv, command{Command: "policy-epoch-set", PolicyEpoch: 5})

	binding := approvalBindingV3{
		ApprovalID:           ap.ID,
		ApprovingDeviceID:    "Companion iPhone",
		ApprovingPrincipalID: ap.ApprovingPrincipalID,
		ArtifactOrArgsSha256: ap.ArtifactOrArgsSha256,
		ChallengeNonce:       ap.ChallengeNonce,
		Currency:             ap.Currency,
		Destination:          ap.DestinationRail,
		ExpiresAtRfc3339:     ap.ExpiresAt,
		MaxCostMicroUsd:      ap.AmountMicroUSD,
		OperationKind:        ap.Kind,
		PolicyEpoch:          4,
		PostureHash:          ap.PostureHash,
		SchemaVersion:        3,
		Stage:                ap.Stage,
	}
	canon, err := canonicalApprovalBindingV3Bytes(binding)
	if err != nil {
		t.Fatal(err)
	}
	sig := base64.StdEncoding.EncodeToString(ed25519.Sign(priv, append([]byte("v3|approved|"), canon...)))
	epoch4 := uint64(4)
	w := wantStatus(t, doReq(srv, tok, "POST", "/v1/approvals/"+ap.ID+"/decision", approvalDecisionRequest{
		Decision:                "approved",
		ChallengeNonce:          ap.ChallengeNonce,
		BiometricVerified:       true,
		DecidedByDevice:         "Companion iPhone",
		Signature:               &sig,
		SignaturePayloadVersion: 3,
		ApprovingDeviceID:       "Companion iPhone",
		ExpectedPolicyEpoch:     &epoch4,
	}), 409)
	if !bytes.Contains(w.Body.Bytes(), []byte("policy_epoch_drift")) {
		t.Fatalf("expected policy_epoch_drift body, got %q", w.Body.String())
	}
	// Verify desktop status now surfaces the calm rejection note and prevents replay.
	st := mustControl(t, srv, command{Command: "status"}).(status)
	if len(st.Approvals) != 1 || st.Approvals[0].Status != "rejected" || st.Approvals[0].Note == nil || !bytes.Contains([]byte(*st.Approvals[0].Note), []byte("policy_epoch_drift")) {
		t.Fatalf("expected rejected approval with policy_epoch_drift note, got %+v", st.Approvals)
	}

	// Verify active emergency lockdown blocks unpause / earn-start / taskmarket-start / screenshots fail-closed
	// and immediately clears any open pairing invite or pending device request.
	inv := mustControl(t, srv, command{Command: "invite", LAN: "https://192.168.1.20:17654"}).(map[string]string)["invite"]
	mustControl(t, srv, command{Command: "mesh-lock"})
	wantStatus(t, doReq(srv, inv, "POST", "/v1/pair", map[string]any{"name": "Rogue Phone", "token": token()}), 401)
	wantStatus(t, doReq(srv, tok, "GET", "/v1/screenshots/folders", nil), 403)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/control/apps", controlAppsRequest{Paused: false}), 403)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/control/earn", controlEarnRequest{Provider: "darkbloom", Action: "start"}), 403)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/control/taskmarket", controlTaskmarketRequest{Action: "start"}), 403)
	wantStatus(t, doReq(srv, tok, "POST", "/v1/control/taskmarket", controlTaskmarketRequest{Action: "resume"}), 403)
	// Unlocking restores normal control handling.
	mustControl(t, srv, command{Command: "mesh-unlock"})
	companionRoundtrip(t, srv, tok, "POST", "/v1/control/apps", controlAppsRequest{Paused: false}, "control-apps", 200, sampleControlStatus("privateCloud", false, "stopped"), 200)
}

func TestStatusCommandResyncsLivePolicyEpochAfterRespawn(t *testing.T) {
	srv, tok, priv, _ := newTestPairedSignedServer(t)
	now := time.Date(2026, 12, 14, 18, 0, 0, 0, time.UTC)
	srv.clock = func() time.Time { return now }

	ap := mustControl(t, srv, command{
		Command: "approval-create",
		Approval: &approvalCreateInput{
			ID:                   "cccccccc-cccc-4ccc-8ccc-ccccccccccc1",
			Kind:                 "taskmarket_action",
			Title:                "Publish Verified Result",
			Summary:              "Submit result after posture sync.",
			AmountMicroUSD:       1_000_000,
			FormattedAmount:      "$1.00",
			SourceRail:           "taskmarket",
			DestinationRail:      "base",
			Reason:               "Final publish requires owner approval.",
			TTLSeconds:           300,
			SchemaVersion:        3,
			Stage:                "finalPublish",
			ArtifactOrArgsSha256: "sha256:" + "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
			Currency:             "USDC",
			PolicyEpoch:          4,
			PostureHash:          "sha256:" + "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
			ApprovingPrincipalID: "11111111-1111-4111-8111-111111111111",
		},
	}).(*approvalRecord)

	// Simulate helper respawn: in-memory livePolicyEpoch starts at 0, then first status poll piggybacks epoch 6.
	srv.livePolicyEpoch = 0
	_ = mustControl(t, srv, command{Command: "status", PolicyEpoch: 6})

	binding := approvalBindingV3{
		ApprovalID:           ap.ID,
		ApprovingDeviceID:    "Companion Phone",
		ApprovingPrincipalID: ap.ApprovingPrincipalID,
		ArtifactOrArgsSha256: ap.ArtifactOrArgsSha256,
		ChallengeNonce:       ap.ChallengeNonce,
		Currency:             ap.Currency,
		Destination:          ap.DestinationRail,
		ExpiresAtRfc3339:     ap.ExpiresAt,
		MaxCostMicroUsd:      ap.AmountMicroUSD,
		OperationKind:        ap.Kind,
		PolicyEpoch:          4,
		PostureHash:          ap.PostureHash,
		SchemaVersion:        3,
		Stage:                ap.Stage,
	}
	canon, err := canonicalApprovalBindingV3Bytes(binding)
	if err != nil {
		t.Fatal(err)
	}
	sig := base64.StdEncoding.EncodeToString(ed25519.Sign(priv, append([]byte("v3|approved|"), canon...)))
	epoch4 := uint64(4)
	w := wantStatus(t, doReq(srv, tok, "POST", "/v1/approvals/"+ap.ID+"/decision", approvalDecisionRequest{
		Decision:                "approved",
		ChallengeNonce:          ap.ChallengeNonce,
		BiometricVerified:       true,
		DecidedByDevice:         "Companion Phone",
		Signature:               &sig,
		SignaturePayloadVersion: 3,
		ApprovingDeviceID:       "Companion Phone",
		ExpectedPolicyEpoch:     &epoch4,
	}), 409)
	if !bytes.Contains(w.Body.Bytes(), []byte("policy_epoch_drift")) {
		t.Fatalf("expected policy_epoch_drift after status resync, got %q", w.Body.String())
	}
}

func TestDeclinePendingPreservesExistingPairedDevices(t *testing.T) {
	srv, tok1, _, _ := newTestPairedSignedServer(t)
	inv := mustControl(t, srv, command{Command: "invite", LAN: "https://192.168.1.20:17654"}).(map[string]string)["invite"]
	tok2 := token()
	wantStatus(t, doReq(srv, inv, "POST", "/v1/pair", map[string]any{"name": "Second Phone", "token": tok2}), 202)
	stBefore := mustControl(t, srv, command{Command: "status"}).(status)
	if stBefore.Pending != "Second Phone" || len(stBefore.Devices) != 1 {
		t.Fatalf("expected Device 1 paired and Second Phone pending, got %+v", stBefore)
	}
	// Declining the pending device must clear pending without disconnecting Device 1.
	mustControl(t, srv, command{Command: "revoke", ID: "pending"})
	stAfter := mustControl(t, srv, command{Command: "status"}).(status)
	if stAfter.Pending != "" || len(stAfter.Devices) != 1 || stAfter.Name == "" {
		t.Fatalf("expected Device 1 preserved and pending cleared, got %+v", stAfter)
	}
	wantStatus(t, doReq(srv, tok1, "GET", "/v1/device", nil), 200)
	wantStatus(t, doReq(srv, tok2, "GET", "/v1/device", nil), 401)
}

func TestOfflineAdminBindNoneRevokesWithoutSocketOrTLS(t *testing.T) {
	dir := t.TempDir()
	bin := filepath.Join(dir, "cloak-handoff-test")
	if runtime.GOOS == "windows" {
		bin += ".exe"
	}
	build := exec.Command("go", "build", "-o", bin, ".")
	if out, err := build.CombinedOutput(); err != nil {
		t.Fatalf("go build handoff helper: %v\n%s", err, out)
	}
	key := make([]byte, 32)
	if _, err := rand.Read(key); err != nil {
		t.Fatal(err)
	}
	storePath := filepath.Join(dir, "phone-handoff.sealed")
	st, err := openStorage(storePath, key)
	if err != nil {
		t.Fatal(err)
	}
	db := st.data
	db.addDevice(device{Name: "Offline Paired Phone", Hash: digest(token()), DeviceKind: "phone"})
	if err := st.save(db); err != nil {
		t.Fatal(err)
	}

	cmd := exec.Command(bin, storePath, "Test Mac")
	cmd.Env = append(os.Environ(), "CLOAK_HANDOFF_BIND=none")
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() {
		_ = stdin.Close()
		_ = cmd.Wait()
	}()
	reader := bufio.NewReader(stdout)
	send := func(payload map[string]any) string {
		raw, err := json.Marshal(payload)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := stdin.Write(append(raw, '\n')); err != nil {
			t.Fatal(err)
		}
		line, err := reader.ReadString('\n')
		if err != nil {
			t.Fatalf("read response: %v", err)
		}
		return strings.TrimSpace(line)
	}
	if resp := send(map[string]any{"command": "open", "key": base64.StdEncoding.EncodeToString(key)}); resp != "{}" {
		t.Fatalf("expected {} on open, got %s", resp)
	}
	before := send(map[string]any{"command": "status"})
	if !strings.Contains(before, "Offline Paired Phone") {
		t.Fatalf("expected paired device in offline status, got %s", before)
	}
	if resp := send(map[string]any{"command": "revoke"}); resp != "{}" {
		t.Fatalf("expected {} on offline revoke, got %s", resp)
	}
	after := send(map[string]any{"command": "status"})
	if strings.Contains(after, "Offline Paired Phone") {
		t.Fatalf("expected paired device cleared after offline revoke, got %s", after)
	}
	for _, suffix := range []string{".tls.crt", ".tls.key"} {
		if _, err := os.Stat(storePath + suffix); !os.IsNotExist(err) {
			t.Fatalf("CLOAK_HANDOFF_BIND=none must not generate TLS artifacts (%s)", storePath+suffix)
		}
	}
}

func TestAztecZkTlsHandoffRoutesSummaryAndApprovalBindingV3(t *testing.T) {
	srv, tok, _ := newTestPairedServer(t)

	// GET /v1/device advertises aztec-zktls capability on macOS only (matching server.go)
	devW := wantStatus(t, doReq(srv, tok, "GET", "/v1/device", nil), 200)
	hasAztec := strings.Contains(devW.Body.String(), "aztec-zktls")
	wantAztec := desktopPlatform() == "macos"
	if hasAztec != wantAztec {
		t.Fatalf("aztec-zktls in /v1/device capabilities: got %v, want %v (body=%s)", hasAztec, wantAztec, devW.Body.String())
	}

	// ApprovalBindingV3 with aztec_zktls_fund + aztecZkTlsMetadata succeeds on preview network
	digestHex := "sha256:" + strings.Repeat("a", 64)
	nullifierHex := "sha256:" + strings.Repeat("b", 64)
	postureHex := "sha256:" + strings.Repeat("c", 64)
	shortAddr := "0x1a2b..fe01"
	good := &approvalCreateInput{
		ID: "11111111-2222-4333-8444-555555555555", Kind: "aztec_zktls_fund",
		Title: "Revolut -> Private Aztec", Summary: "Fund 40.00 EUR into OXDAI on aztec-sandbox",
		AmountMicroUSD: 40_000_000, FormattedAmount: "EUR 40.00",
		SourceRail: "revolut_zktls", DestinationRail: "aztec_zkmoney",
		Reason: "Verify zkTLS payment proof and shield into Aztec", TTLSeconds: 300,
		SchemaVersion: 3, Stage: "claimOrFund", ArtifactOrArgsSha256: digestHex,
		Currency: "EUR", PolicyEpoch: 7, PostureHash: postureHex,
		AztecZkTlsMetadata: &aztecZkTlsApprovalMetadata{
			ProtocolBadge: "Aztec + zk.money · Revolut zkTLS", Network: "aztec-sandbox",
			IsPreviewNetwork: true, FiatRail: "revolut", FiatAmountDisplay: "EUR 40.00",
			ZkTlsScheme: "peer_tee_nitro_v3", NotaryLabel: "Peer Nitro Attester",
			ProofCommitment: digestHex, NullifierHash: nullifierHex,
			AztecRecipientShort: &shortAddr, TorRouted: false, LocalProofVerified: false,
			Warnings: []string{"Unverified preview handoff stub"},
		},
	}
	rec := mustControl(t, srv, command{Command: "approval-create", Approval: good}).(*approvalRecord)
	if rec.AztecZkTlsMetadata == nil || rec.AztecZkTlsMetadata.ProofCommitment != digestHex {
		t.Fatalf("expected persisted aztecZkTlsMetadata, got %+v", rec.AztecZkTlsMetadata)
	}

	// Mainnet (isPreviewNetwork=false) or clearnet testnet must be rejected
	badMainnet := *good
	badMainnet.ID = "11111111-2222-4333-8444-555555555556"
	metaMainnet := *good.AztecZkTlsMetadata
	metaMainnet.IsPreviewNetwork = false
	badMainnet.AztecZkTlsMetadata = &metaMainnet
	if _, err := srv.control(command{Command: "approval-create", Approval: &badMainnet}); err == nil {
		t.Fatal("expected mainnet aztec zkTLS approval to be rejected")
	}

	badTestnetClearnet := *good
	badTestnetClearnet.ID = "11111111-2222-4333-8444-555555555557"
	metaClear := *good.AztecZkTlsMetadata
	metaClear.Network = "aztec-testnet"
	metaClear.TorRouted = false
	badTestnetClearnet.AztecZkTlsMetadata = &metaClear
	if _, err := srv.control(command{Command: "approval-create", Approval: &badTestnetClearnet}); err == nil {
		t.Fatal("expected clearnet aztec-testnet approval to be rejected")
	}

	badMissingMeta := *good
	badMissingMeta.ID = "11111111-2222-4333-8444-555555555558"
	badMissingMeta.AztecZkTlsMetadata = nil
	if _, err := srv.control(command{Command: "approval-create", Approval: &badMissingMeta}); err == nil {
		t.Fatal("expected aztec zkTLS approval without metadata to be rejected")
	}

	badSchema := *good
	badSchema.ID = "11111111-2222-4333-8444-555555555559"
	badSchema.SchemaVersion = 2
	if _, err := srv.control(command{Command: "approval-create", Approval: &badSchema}); err == nil {
		t.Fatal("expected aztec zkTLS approval without schemaVersion 3 to be rejected")
	}

	badEpoch := *good
	badEpoch.ID = "11111111-2222-4333-8444-55555555555a"
	badEpoch.PolicyEpoch = 0
	if _, err := srv.control(command{Command: "approval-create", Approval: &badEpoch}); err == nil {
		t.Fatal("expected aztec zkTLS approval with policyEpoch 0 to be rejected")
	}

	// Route /v1/wallets/aztec/handoffs* through companion broker on macOS;
	// non-macOS hosts must still enforce 401 before returning 501 aztec_pack_pending.
	sid := "550e8400-e29b-41d4-a716-446655440000"
	big := map[string]any{"sessionId": sid, "proofPayloadBase64": strings.Repeat("A", (260 << 10))}

	// Unauthenticated requests MUST fail with 401 before platform gate, body read (no 413), or UUID routing (no 404)
	wantStatus(t, doReq(srv, "", "POST", "/v1/wallets/aztec/handoffs/"+sid+"/proof", big), 401)
	wantStatus(t, doReq(srv, "", "GET", "/v1/wallets/aztec/handoffs/not-a-uuid", nil), 401)
	wantStatus(t, doReq(srv, "wrong-token", "POST", "/v1/wallets/aztec/handoffs", "{bad"), 401)

	if !wantAztec {
		for _, tc := range []struct {
			method, path string
			body         any
		}{
			{"GET", "/v1/wallets/aztec/handoffs", nil},
			{"POST", "/v1/wallets/aztec/handoffs", map[string]any{"action": "fund", "network": "aztec-sandbox"}},
			{"GET", "/v1/wallets/aztec/handoffs/" + sid, nil},
			{"POST", "/v1/wallets/aztec/handoffs/" + sid + "/proof", map[string]any{"sessionId": sid}},
		} {
			w := wantStatus(t, doReq(srv, tok, tc.method, tc.path, tc.body), 501)
			if !strings.Contains(w.Body.String(), "aztec_pack_pending") {
				t.Fatalf("%s %s: expected aztec_pack_pending, got %s", tc.method, tc.path, w.Body.String())
			}
		}
		return
	}

	done := make(chan struct{})
	go func() {
		defer close(done)
		for i := 0; i < 4; i++ {
			for {
				b, _ := json.Marshal(mustControl(t, srv, command{Command: "companion-next"}))
				var del struct {
					Request *companionRequest `json:"request"`
				}
				_ = json.Unmarshal(b, &del)
				if del.Request == nil {
					time.Sleep(5 * time.Millisecond)
					continue
				}
				var body []byte
				code := 200
				switch del.Request.Operation {
				case "aztec-handoffs-list":
					body = []byte(`{"handoffs":[],"network":"aztec-sandbox","isPreviewNetwork":true,` +
						`"pxeReady":false,"torPosture":"offline","revolutRailEnabled":true}`)
				case "aztec-handoff-create":
					code = 201
					body = []byte(`{"sessionId":"` + sid + `","status":"intent_ready"}`)
				case "aztec-handoff-get":
					if del.Request.AztecSessionID != sid {
						t.Errorf("unexpected sessionId: %s", del.Request.AztecSessionID)
					}
					body = []byte(`{"sessionId":"` + sid + `","status":"intent_ready"}`)
				case "aztec-handoff-proof":
					body = []byte(`{"sessionId":"` + sid + `","status":"awaiting_desktop_approval","approvalId":"` + good.ID + `"}`)
				}
				mustControl(t, srv, command{
					Command: "companion-reply", ID: del.Request.Ticket,
					CompanionResponse: &companionResponse{Code: code, Body: body},
				})
				break
			}
		}
	}()

	listW := wantStatus(t, doReq(srv, tok, "GET", "/v1/wallets/aztec/handoffs", nil), 200)
	verifySignature(t, tok, listW.Body.Bytes(), listW.Header().Get("X-Cloak-Signature"))

	createW := wantStatus(t, doReq(srv, tok, "POST", "/v1/wallets/aztec/handoffs", map[string]any{
		"action": "fund", "fiatCurrency": "EUR", "fiatAmountMinor": 4000, "targetAsset": "OXDAI", "network": "aztec-sandbox",
	}), 201)
	verifySignature(t, tok, createW.Body.Bytes(), createW.Header().Get("X-Cloak-Signature"))

	getW := wantStatus(t, doReq(srv, tok, "GET", "/v1/wallets/aztec/handoffs/"+sid, nil), 200)
	verifySignature(t, tok, getW.Body.Bytes(), getW.Header().Get("X-Cloak-Signature"))

	proofW := wantStatus(t, doReq(srv, tok, "POST", "/v1/wallets/aztec/handoffs/"+sid+"/proof", map[string]any{
		"sessionId": sid, "proofScheme": "peer_tee_nitro_v3", "proofCommitment": digestHex,
	}), 200)
	verifySignature(t, tok, proofW.Body.Bytes(), proofW.Header().Get("X-Cloak-Signature"))
	<-done

	// Authenticated oversized (>256 KiB) proof rejected with 413 before reaching desktop
	wantStatus(t, doReq(srv, tok, "POST", "/v1/wallets/aztec/handoffs/"+sid+"/proof", big), 413)
	// Invalid session UUID returns 404
	wantStatus(t, doReq(srv, tok, "GET", "/v1/wallets/aztec/handoffs/not-a-uuid", nil), 404)
}
