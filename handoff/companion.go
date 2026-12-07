package main

import (
	"crypto/ecdsa"
	"crypto/ed25519"
	"crypto/elliptic"
	"crypto/hmac"
	"crypto/sha256"
	"crypto/subtle"
	"crypto/tls"
	"crypto/x509"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"math/big"
	"net"
	"net/http"
	"net/url"
	"regexp"
	"runtime"
	"slices"
	"strings"
	"time"
)

var (
	evmAddressPattern = regexp.MustCompile(`^0x[0-9a-fA-F]{40}$`)
	privKeyHexPattern = regexp.MustCompile(`0x[0-9a-fA-F]{64}`)
	fingerprintRegex  = regexp.MustCompile(`^[0-9a-f]{16}$`)
	sha256HexRegex    = regexp.MustCompile(`^[0-9a-f]{64}$`)
)

func companionSignature(deviceHashHex string, body []byte) string {
	key := sha256.Sum256([]byte("cloak-companion-sig-v1:" + deviceHashHex))
	mac := hmac.New(sha256.New, key[:])
	_, _ = mac.Write(body)
	return "hmac-sha256=" + hex.EncodeToString(mac.Sum(nil))
}

func writeSignedJSON(w http.ResponseWriter, code int, deviceHashHex string, body []byte) {
	w.Header().Set("Content-Type", "application/json")
	if deviceHashHex != "" {
		w.Header().Set("X-Cloak-Signature", companionSignature(deviceHashHex, body))
	}
	w.WriteHeader(code)
	_, _ = w.Write(body)
}

func parseBareOrigin(raw string, maxLen int) (*url.URL, bool) {
	if raw == "" || len(raw) > maxLen {
		return nil, false
	}
	u, err := url.Parse(raw)
	if err != nil || u.User != nil || (u.Path != "/" && u.Path != "") || u.RawQuery != "" || u.Fragment != "" {
		return nil, false
	}
	return u, true
}

func validTailscaleOrigin(raw string) bool {
	u, ok := parseBareOrigin(raw, 512)
	return ok && u.Scheme == "https" && strings.HasSuffix(strings.ToLower(u.Hostname()), ".ts.net")
}

func validLANOrigin(raw string) bool {
	u, ok := parseBareOrigin(raw, 256)
	if !ok || (u.Scheme != "http" && u.Scheme != "https") {
		return false
	}
	host := strings.ToLower(u.Hostname())
	if host == "" {
		return false
	}
	if strings.HasSuffix(host, ".local") && len(host) > len(".local") && !strings.ContainsAny(host, " \t\r\n") {
		return true
	}
	ip := net.ParseIP(host)
	return ip != nil && (ip.IsPrivate() || ip.IsLinkLocalUnicast() || ip.IsLoopback())
}

func validFingerprint(fp string) bool { return fingerprintRegex.MatchString(fp) }

func validSPKIPin(pin string) bool {
	trimmed := strings.TrimSpace(pin)
	if trimmed == "" || len(trimmed) > 128 {
		return false
	}
	if strings.HasPrefix(trimmed, "sha256/") {
		trimmed = strings.TrimPrefix(trimmed, "sha256/")
	}
	if sha256HexRegex.MatchString(strings.ToLower(trimmed)) {
		return true
	}
	b, err := base64.StdEncoding.DecodeString(trimmed)
	return err == nil && len(b) == 32
}

func computeCertSPKIPin(cert *x509.Certificate) string {
	if cert == nil || len(cert.RawSubjectPublicKeyInfo) == 0 {
		return ""
	}
	sum := sha256.Sum256(cert.RawSubjectPublicKeyInfo)
	return "sha256/" + base64.StdEncoding.EncodeToString(sum[:])
}

func loadOptionalTLSConfig(certPath, keyPath string) (*tls.Config, string, error) {
	certPath, keyPath = strings.TrimSpace(certPath), strings.TrimSpace(keyPath)
	if certPath == "" && keyPath == "" {
		return nil, "", nil
	}
	if certPath == "" || keyPath == "" {
		return nil, "", errors.New("both TLS cert and key paths must be set")
	}
	cert, err := tls.LoadX509KeyPair(certPath, keyPath)
	if err != nil {
		return nil, "", err
	}
	var pin string
	if len(cert.Certificate) > 0 {
		if leaf, parseErr := x509.ParseCertificate(cert.Certificate[0]); parseErr == nil {
			pin = computeCertSPKIPin(leaf)
		}
	}
	return &tls.Config{
		MinVersion:   tls.VersionTLS13,
		Certificates: []tls.Certificate{cert},
	}, pin, nil
}

func decodeKeyOrSigBytes(raw string) ([]byte, error) {
	trimmed := strings.TrimSpace(raw)
	if trimmed == "" {
		return nil, errors.New("empty")
	}
	if b, err := base64.StdEncoding.DecodeString(trimmed); err == nil && len(b) > 0 {
		return b, nil
	}
	if b, err := base64.RawStdEncoding.DecodeString(trimmed); err == nil && len(b) > 0 {
		return b, nil
	}
	if b, err := base64.RawURLEncoding.DecodeString(trimmed); err == nil && len(b) > 0 {
		return b, nil
	}
	if b, err := hex.DecodeString(strings.TrimPrefix(trimmed, "0x")); err == nil && len(b) > 0 {
		return b, nil
	}
	return nil, errors.New("invalid encoding")
}

func parseDevicePublicKey(raw string) (any, error) {
	b, err := decodeKeyOrSigBytes(raw)
	if err != nil {
		return nil, err
	}
	if len(b) == ed25519.PublicKeySize {
		return ed25519.PublicKey(b), nil
	}
	if len(b) == 65 && b[0] == 0x04 {
		x, y := new(big.Int).SetBytes(b[1:33]), new(big.Int).SetBytes(b[33:65])
		if elliptic.P256().IsOnCurve(x, y) {
			return &ecdsa.PublicKey{Curve: elliptic.P256(), X: x, Y: y}, nil
		}
	}
	if pub, err := x509.ParsePKIXPublicKey(b); err == nil {
		switch k := pub.(type) {
		case ed25519.PublicKey:
			return k, nil
		case *ecdsa.PublicKey:
			if k.Curve == elliptic.P256() {
				return k, nil
			}
		}
	}
	return nil, errors.New("unsupported device public key")
}

func validDevicePublicKey(raw string) bool {
	if len(raw) > 512 {
		return false
	}
	_, err := parseDevicePublicKey(raw)
	return err == nil
}

func verifyApprovalSignature(pubKeyStr, sigStr, approvalID, challengeNonce, decision string) bool {
	pub, err := parseDevicePublicKey(pubKeyStr)
	if err != nil {
		return false
	}
	sig, err := decodeKeyOrSigBytes(sigStr)
	if err != nil {
		return false
	}
	idLower := strings.ToLower(approvalID)
	payloads := [][]byte{
		[]byte(idLower + "|" + challengeNonce + "|" + decision),
		[]byte(idLower + challengeNonce + decision),
	}
	switch k := pub.(type) {
	case ed25519.PublicKey:
		if len(sig) != ed25519.SignatureSize {
			return false
		}
		for _, msg := range payloads {
			if ed25519.Verify(k, msg, sig) {
				return true
			}
		}
		return false
	case *ecdsa.PublicKey:
		for _, msg := range payloads {
			digest := sha256.Sum256(msg)
			if ecdsa.VerifyASN1(k, digest[:], sig) {
				return true
			}
			if len(sig) == 64 {
				r, s := new(big.Int).SetBytes(sig[:32]), new(big.Int).SetBytes(sig[32:])
				if ecdsa.Verify(k, digest[:], r, s) {
					return true
				}
			}
		}
		return false
	default:
		return false
	}
}

func desktopPlatform() string {
	switch runtime.GOOS {
	case "darwin":
		return "macos"
	case "windows":
		return "windows"
	case "linux":
		return "linux"
	default:
		return "unknown"
	}
}

func desktopLocalRoute() string {
	switch desktopPlatform() {
	case "macos":
		return "cloak_mac_local"
	case "windows":
		return "cloak_windows_local"
	case "linux":
		return "cloak_linux_local"
	default:
		return "cloak_desktop_local"
	}
}

func buildPairingURL(invite, lan, serverOrigin, bonjour, desktopName, fp, spkiPin string) string {
	q := url.Values{"v": {"2"}, "invite": {invite}, "platform": {desktopPlatform()}}
	for _, kv := range [][2]string{
		{"lan", strings.TrimRight(lan, "/")}, {"server", strings.TrimRight(serverOrigin, "/")},
		{"bonjour", bonjour}, {"name", desktopName}, {"fp", fp}, {"spki", spkiPin},
	} {
		if kv[1] != "" {
			q.Set(kv[0], kv[1])
		}
	}
	return (&url.URL{Scheme: "regentsmobile", Host: "cloak-pair", RawQuery: q.Encode()}).String()
}

var forbiddenLeakFragments = []string{
	"/users/", "/library/", "/volumes/", "/private/var/", "c:/users/", "/appdata/",
	"c:/programdata/", "/home/", "/root/", "file://", "privatekeyhex", "private_key",
	"seedphrase", "seed_phrase", "mnemonic", "nsec1", "xprv", "\"sk-", "\"inf_", "\"vk-", "~/",
}

func containsForbiddenLeak(raw string) bool {
	lower := strings.NewReplacer(`\/`, "/", `\\`, "/", `\`, "/").Replace(strings.ToLower(raw))
	for _, frag := range forbiddenLeakFragments {
		if strings.Contains(lower, frag) {
			return true
		}
	}
	return privKeyHexPattern.MatchString(raw)
}

func marshalRedacted(v any, errMsg string) ([]byte, error) {
	raw, err := json.Marshal(v)
	if err != nil {
		return nil, err
	}
	if len(raw) > maxBody || containsForbiddenLeak(string(raw)) {
		return nil, errors.New(errMsg)
	}
	return raw, nil
}

func validOptionalAddress(addr *string) bool {
	return addr == nil || evmAddressPattern.MatchString(*addr)
}
func nonEmptyBounded(s string, max int) bool { return len(strings.TrimSpace(s)) > 0 && len(s) <= max }

// --- Signed, Read-Only Local Wallets Summary ---

type boundlessWalletSummary struct {
	Status                string  `json:"status"`
	ChainID               uint64  `json:"chainID"`
	Network               string  `json:"network"`
	Asset                 string  `json:"asset"`
	DepositAddress        *string `json:"depositAddress"`
	WalletBalanceMicroUSD uint64  `json:"walletBalanceMicroUSD"`
	ActiveDepositMicroUSD uint64  `json:"activeDepositMicroUSD"`
	TotalMicroUSD         uint64  `json:"totalMicroUSD"`
	CanRefill             bool    `json:"canRefill"`
}

type surplusWalletSummary struct {
	Status                string  `json:"status"`
	BillingMode           string  `json:"billingMode"`
	ChainID               uint64  `json:"chainID"`
	Network               string  `json:"network"`
	Asset                 string  `json:"asset"`
	DepositAddress        *string `json:"depositAddress"`
	WalletBalanceMicroUSD uint64  `json:"walletBalanceMicroUSD"`
	APICreditMicroUSD     uint64  `json:"apiCreditMicroUSD"`
	TotalMicroUSD         uint64  `json:"totalMicroUSD"`
	CanRefill             bool    `json:"canRefill"`
}

type veniceWalletSummary struct {
	Status                string  `json:"status"`
	BillingMode           string  `json:"billingMode"`
	ChainID               uint64  `json:"chainID"`
	Network               string  `json:"network"`
	Asset                 string  `json:"asset"`
	DepositAddress        *string `json:"depositAddress"`
	WalletBalanceMicroUSD uint64  `json:"walletBalanceMicroUSD"`
	USDCreditMicroUSD     uint64  `json:"usdCreditMicroUSD"`
	DIEMCreditMicroUSD    uint64  `json:"diemCreditMicroUSD"`
	TotalMicroUSD         uint64  `json:"totalMicroUSD"`
	CanRefill             bool    `json:"canRefill"`
}

type arcBridgeSummary struct {
	Status                 string  `json:"status"`
	ChainID                uint64  `json:"chainID"`
	Network                string  `json:"network"`
	Asset                  string  `json:"asset"`
	DepositAddress         *string `json:"depositAddress"`
	ERC20BalanceMicroUSD   uint64  `json:"erc20BalanceMicroUSD"`
	GatewayBalanceMicroUSD uint64  `json:"gatewayBalanceMicroUSD"`
	TotalMicroUSD          uint64  `json:"totalMicroUSD"`
	PendingCCTPBurns       int     `json:"pendingCCTPBurns"`
	BridgeAvailable        bool    `json:"bridgeAvailable"`
	CanRefill              bool    `json:"canRefill"`
}

type shieldedWalletSummary struct {
	Status              string  `json:"status"`
	Network             string  `json:"network"`
	ChainID             uint64  `json:"chainID"`
	TorPosture          string  `json:"torPosture"`
	NoteCount           int     `json:"noteCount"`
	ShieldedBalanceText *string `json:"shieldedBalanceText"`
	IsAvailable         bool    `json:"isAvailable"`
}

type walletSummary struct {
	Version                int                    `json:"version"`
	GeneratedAt            string                 `json:"generatedAt"`
	DeviceName             string                 `json:"deviceName"`
	SecurityProfile        string                 `json:"securityProfile"`
	TotalSpendableMicroUSD uint64                 `json:"totalSpendableMicroUSD"`
	FormattedTotalUSD      string                 `json:"formattedTotalUSD"`
	IsLowBalance           bool                   `json:"isLowBalance"`
	Boundless              boundlessWalletSummary `json:"boundless"`
	Surplus                surplusWalletSummary   `json:"surplus"`
	Venice                 veniceWalletSummary    `json:"venice"`
	Arc                    arcBridgeSummary       `json:"arc"`
	Shielded               shieldedWalletSummary  `json:"shielded"`
}

var (
	allowedWalletStatuses   = map[string]bool{"ready": true, "low": true, "not_created": true, "checking": true, "error": true, "disabled": true}
	allowedArcStatuses      = map[string]bool{"idle": true, "bridging": true, "pending_attestation": true, "not_created": true, "disabled": true}
	allowedShieldedStatuses = map[string]bool{"ready": true, "locked": true, "not_configured": true, "disabled": true}
	allowedTorPostures      = map[string]bool{"offline": true, "bootstrapping": true, "connected": true, "direct": true}
	allowedSecurityProfiles = map[string]bool{"localOnly": true, "anonCloud": true, "privateCloud": true}
	allowedApprovalKinds    = map[string]bool{"arc_bridge": true, "shielded_withdrawal": true, "spend_cap_override": true, "wallet_transfer": true}
	allowedVaultWalletKinds = map[string]bool{"venice": true, "surplus": true, "tempo": true, "arc": true}
	allowedLocalChatRoutes  = map[string]bool{
		"cloak_mac_local":     true,
		"cloak_windows_local": true,
		"cloak_linux_local":   true,
		"cloak_desktop_local": true,
	}
)

func walletDisabled(status string, addr *string, total uint64) bool {
	return status == "disabled" && addr == nil && total == 0
}

func validateWalletSummary(w *walletSummary) ([]byte, error) {
	switch {
	case w == nil:
		return nil, errors.New("missing wallet summary")
	case w.Version != 1:
		return nil, errors.New("unsupported wallet summary version")
	case func() bool { _, err := time.Parse(time.RFC3339, w.GeneratedAt); return err != nil }():
		return nil, errors.New("invalid wallet summary timestamp")
	case !validName(w.DeviceName):
		return nil, errors.New("invalid device name")
	case !allowedSecurityProfiles[w.SecurityProfile]:
		return nil, errors.New("invalid security profile")
	case !allowedWalletStatuses[w.Boundless.Status] || !allowedWalletStatuses[w.Surplus.Status] || !allowedWalletStatuses[w.Venice.Status]:
		return nil, errors.New("invalid wallet status")
	case !allowedArcStatuses[w.Arc.Status] || !allowedShieldedStatuses[w.Shielded.Status] || !allowedTorPostures[w.Shielded.TorPosture]:
		return nil, errors.New("invalid bridge or shielded wallet status")
	case (w.Surplus.BillingMode != "wallet" && w.Surplus.BillingMode != "api_key") ||
		(w.Venice.BillingMode != "wallet" && w.Venice.BillingMode != "api_key"):
		return nil, errors.New("invalid billing mode")
	case !validOptionalAddress(w.Boundless.DepositAddress) || !validOptionalAddress(w.Surplus.DepositAddress) ||
		!validOptionalAddress(w.Venice.DepositAddress) || !validOptionalAddress(w.Arc.DepositAddress):
		return nil, errors.New("invalid deposit address format")
	case w.Arc.PendingCCTPBurns < 0 || w.Shielded.NoteCount < 0:
		return nil, errors.New("invalid negative count")
	case (w.SecurityProfile == "localOnly" || w.SecurityProfile == "anonCloud") &&
		(!walletDisabled(w.Boundless.Status, w.Boundless.DepositAddress, w.Boundless.TotalMicroUSD) ||
			!walletDisabled(w.Surplus.Status, w.Surplus.DepositAddress, w.Surplus.TotalMicroUSD) ||
			!walletDisabled(w.Venice.Status, w.Venice.DepositAddress, w.Venice.TotalMicroUSD) ||
			!walletDisabled(w.Arc.Status, w.Arc.DepositAddress, w.Arc.TotalMicroUSD)):
		return nil, errors.New("cloud wallets must be disabled under restricted security profile")
	}
	return marshalRedacted(w, "wallet summary failed redaction check")
}

// --- Remote Face ID Co-Sign Approval Queue ---

type approvalCreateInput struct {
	ID                 string  `json:"id"`
	Kind               string  `json:"kind"`
	Title              string  `json:"title"`
	Summary            string  `json:"summary"`
	AmountMicroUSD     uint64  `json:"amountMicroUSD"`
	FormattedAmount    string  `json:"formattedAmount"`
	SourceRail         string  `json:"sourceRail"`
	DestinationRail    string  `json:"destinationRail"`
	DestinationAddress *string `json:"destinationAddress,omitempty"`
	Reason             string  `json:"reason"`
	TTLSeconds         int     `json:"ttlSeconds,omitempty"`
}

type approvalRecord struct {
	ID                 string  `json:"id"`
	Kind               string  `json:"kind"`
	Title              string  `json:"title"`
	Summary            string  `json:"summary"`
	AmountMicroUSD     uint64  `json:"amountMicroUSD"`
	FormattedAmount    string  `json:"formattedAmount"`
	SourceRail         string  `json:"sourceRail"`
	DestinationRail    string  `json:"destinationRail"`
	DestinationAddress *string `json:"destinationAddress"`
	Reason             string  `json:"reason"`
	DeviceName         string  `json:"deviceName"`
	Status             string  `json:"status"`
	CreatedAt          string  `json:"createdAt"`
	ExpiresAt          string  `json:"expiresAt"`
	ChallengeNonce     string  `json:"challengeNonce"`
	DecidedAt          *string `json:"decidedAt,omitempty"`
	DecidedByDevice    *string `json:"decidedByDevice,omitempty"`
	BiometricVerified  bool    `json:"biometricVerified,omitempty"`
	Signature          *string `json:"signature,omitempty"`
	Note               *string `json:"note,omitempty"`
}

type approvalDecisionRequest struct {
	Decision          string  `json:"decision"`
	ChallengeNonce    string  `json:"challengeNonce"`
	BiometricVerified bool    `json:"biometricVerified"`
	DecidedByDevice   string  `json:"decidedByDevice"`
	Signature         *string `json:"signature,omitempty"`
	Note              *string `json:"note,omitempty"`
}

type approvalDecisionResponse struct {
	ID                string `json:"id"`
	Status            string `json:"status"`
	DecidedAt         string `json:"decidedAt"`
	BiometricVerified bool   `json:"biometricVerified"`
}

func (s *server) nowTime() time.Time {
	if s.clock != nil {
		return s.clock().UTC()
	}
	return time.Now().UTC()
}

func (s *server) sweepExpiredApprovalsLocked(now time.Time) bool {
	changed := false
	for i := range s.store.data.Approvals {
		if rec := &s.store.data.Approvals[i]; rec.Status == "pending" {
			if exp, err := time.Parse(time.RFC3339, rec.ExpiresAt); err != nil || !now.Before(exp) {
				rec.Status, changed = "expired", true
			}
		}
	}
	return changed
}

func (s *server) sweepAndSaveApprovalsLocked(now time.Time) {
	if s.sweepExpiredApprovalsLocked(now) {
		_ = s.store.save(s.store.data)
	}
}

func findApproval(list []approvalRecord, id string) int {
	return slices.IndexFunc(list, func(r approvalRecord) bool { return strings.EqualFold(r.ID, id) })
}

func (s *server) createApprovalLocked(in *approvalCreateInput) (*approvalRecord, error) {
	switch {
	case in == nil:
		return nil, errors.New("missing approval payload")
	case !uuid.MatchString(in.ID):
		return nil, errors.New("invalid approval ID")
	case !allowedApprovalKinds[in.Kind]:
		return nil, errors.New("unsupported approval kind")
	case !nonEmptyBounded(in.Title, 160) || !nonEmptyBounded(in.Summary, 512) ||
		!nonEmptyBounded(in.FormattedAmount, 64) || !nonEmptyBounded(in.SourceRail, 64) ||
		!nonEmptyBounded(in.DestinationRail, 64) || !nonEmptyBounded(in.Reason, 256):
		return nil, errors.New("invalid approval fields")
	case !validOptionalAddress(in.DestinationAddress):
		return nil, errors.New("invalid destination address")
	}
	ttl := in.TTLSeconds
	if ttl == 0 {
		ttl = 300
	}
	if ttl < 30 || ttl > 900 {
		return nil, errors.New("approval TTL must be between 30 and 900 seconds")
	}
	now := s.nowTime()
	s.sweepExpiredApprovalsLocked(now)
	idLower := strings.ToLower(in.ID)
	if findApproval(s.store.data.Approvals, idLower) >= 0 {
		return nil, errors.New("approval ID already exists")
	}
	rec := approvalRecord{
		ID: idLower, Kind: in.Kind, Title: strings.TrimSpace(in.Title), Summary: strings.TrimSpace(in.Summary),
		AmountMicroUSD: in.AmountMicroUSD, FormattedAmount: strings.TrimSpace(in.FormattedAmount),
		SourceRail: strings.TrimSpace(in.SourceRail), DestinationRail: strings.TrimSpace(in.DestinationRail),
		DestinationAddress: in.DestinationAddress, Reason: strings.TrimSpace(in.Reason),
		DeviceName: s.desktop, Status: "pending", CreatedAt: now.Format(time.RFC3339),
		ExpiresAt: now.Add(time.Duration(ttl) * time.Second).Format(time.RFC3339), ChallengeNonce: token(),
	}
	if _, err := marshalRedacted(rec, "approval failed redaction check"); err != nil {
		return nil, err
	}
	db := s.store.data
	approvals := append(slices.Clone(db.Approvals), rec)
	if len(approvals) > 64 {
		approvals = approvals[len(approvals)-64:]
	}
	db.Approvals = approvals
	if err := s.store.save(db); err != nil {
		return nil, err
	}
	return &rec, nil
}

func (s *server) cancelApprovalLocked(id string) error {
	if !uuid.MatchString(id) {
		return errors.New("invalid approval ID")
	}
	now := s.nowTime()
	s.sweepExpiredApprovalsLocked(now)
	db := s.store.data
	approvals := slices.Clone(db.Approvals)
	idx := findApproval(approvals, id)
	if idx < 0 {
		return errors.New("approval not found")
	}
	if approvals[idx].Status != "pending" {
		return errors.New("approval is no longer pending")
	}
	ts := now.Format(time.RFC3339)
	approvals[idx].Status, approvals[idx].DecidedAt = "cancelled", &ts
	db.Approvals = approvals
	return s.store.save(db)
}

func (s *server) serveApprovals(w http.ResponseWriter, r *http.Request, subpath string) {
	if r.Method == "GET" && subpath == "pending" {
		if _, ok := s.requirePairedLocked(w, r); !ok {
			return
		}
		defer s.mu.Unlock()
		s.sweepAndSaveApprovalsLocked(s.nowTime())
		pendingList := []approvalRecord{}
		for _, rec := range s.store.data.Approvals {
			if rec.Status == "pending" {
				pendingList = append(pendingList, rec)
			}
		}
		reply(w, 200, map[string]any{"approvals": pendingList})
		return
	}

	parts := strings.Split(subpath, "/")
	if r.Method != "POST" || len(parts) != 2 || parts[1] != "decision" || !uuid.MatchString(parts[0]) {
		http.NotFound(w, r)
		return
	}
	if !s.requirePaired(w, r) {
		return
	}
	var req approvalDecisionRequest
	if !decode(w, r, &req) {
		return
	}
	switch {
	case req.Decision != "approved" && req.Decision != "rejected":
		http.Error(w, "decision must be approved or rejected", 400)
		return
	case req.Decision == "approved" && !req.BiometricVerified:
		http.Error(w, "biometric verification required to approve", 400)
		return
	case !validToken(req.ChallengeNonce):
		http.Error(w, "invalid challenge nonce", 400)
		return
	case req.DecidedByDevice != "" && !validName(req.DecidedByDevice):
		http.Error(w, "invalid deciding device name", 400)
		return
	case req.Note != nil && len(*req.Note) > 256:
		http.Error(w, "note too long", 400)
		return
	case req.Signature != nil && len(*req.Signature) > 1024:
		http.Error(w, "signature too long", 400)
		return
	}

	if _, ok := s.requirePairedLocked(w, r); !ok {
		return
	}
	defer s.mu.Unlock()
	now := s.nowTime()
	s.sweepAndSaveApprovalsLocked(now)
	approvals := slices.Clone(s.store.data.Approvals)
	idx := findApproval(approvals, parts[0])
	if idx < 0 {
		http.Error(w, "approval not found", 404)
		return
	}
	target := &approvals[idx]
	switch {
	case target.Status == "expired":
		http.Error(w, "approval expired", 410)
		return
	case target.Status != "pending":
		http.Error(w, "approval already finalized", 409)
		return
	case subtle.ConstantTimeCompare([]byte(req.ChallengeNonce), []byte(target.ChallengeNonce)) != 1:
		http.Error(w, "challenge nonce mismatch", 403)
		return
	}
	if dev := s.store.data.Device; dev != nil && dev.PublicKey != "" {
		if req.Signature == nil || strings.TrimSpace(*req.Signature) == "" {
			http.Error(w, "approval signature required", 403)
			return
		}
		if !verifyApprovalSignature(dev.PublicKey, *req.Signature, target.ID, target.ChallengeNonce, req.Decision) {
			http.Error(w, "invalid approval signature", 403)
			return
		}
	}
	decidedAt, deviceName := now.Format(time.RFC3339), req.DecidedByDevice
	if deviceName == "" {
		deviceName = s.store.data.Device.Name
	}
	target.Status, target.DecidedAt, target.DecidedByDevice = req.Decision, &decidedAt, &deviceName
	target.BiometricVerified, target.Signature, target.Note = req.BiometricVerified, req.Signature, req.Note
	nextDB := s.store.data
	nextDB.Approvals = approvals
	if err := s.store.save(nextDB); err != nil {
		http.Error(w, "could not save approval decision", 500)
		return
	}
	wakeDesktop()
	reply(w, 200, approvalDecisionResponse{ID: target.ID, Status: target.Status, DecidedAt: decidedAt, BiometricVerified: target.BiometricVerified})
}

// --- .cloakvault Guardian Protocol ---

const (
	vaultFormatName   = "regents-cloak-wallet-vault"
	vaultKDFName      = "pbkdf2-hmac-sha512"
	vaultMinRounds    = 100_000
	vaultMaxRounds    = 5_000_000
	vaultMinCipherLen = 28 // 12-byte nonce + 16-byte Poly1305 tag
)

type vaultEnvelope struct {
	Format           string `json:"format"`
	Version          int    `json:"version"`
	KDF              string `json:"kdf"`
	Rounds           uint32 `json:"rounds"`
	SaltBase64       string `json:"saltBase64"`
	CiphertextBase64 string `json:"ciphertextBase64"`
}

type guardianBundle struct {
	SchemaVersion   int               `json:"schemaVersion"`
	BundleID        string            `json:"bundleID"`
	DeviceName      string            `json:"deviceName"`
	CreatedAt       string            `json:"createdAt"`
	WalletKinds     []string          `json:"walletKinds"`
	WalletAddresses map[string]string `json:"walletAddresses"`
	EnvelopeSHA256  string            `json:"envelopeSHA256"`
	Envelope        vaultEnvelope     `json:"envelope"`
}

func computeVaultEnvelopeSHA256(env vaultEnvelope) string {
	sum := sha256.Sum256([]byte(fmt.Sprintf("%s|%d|%s|%d|%s|%s",
		env.Format, env.Version, env.KDF, env.Rounds, env.SaltBase64, env.CiphertextBase64)))
	return hex.EncodeToString(sum[:])
}

func validateGuardianBundle(b *guardianBundle) ([]byte, error) {
	switch {
	case b == nil:
		return nil, errors.New("missing guardian bundle")
	case b.SchemaVersion != 1:
		return nil, errors.New("unsupported guardian bundle schemaVersion")
	case !uuid.MatchString(b.BundleID):
		return nil, errors.New("invalid bundleID")
	case !validName(b.DeviceName):
		return nil, errors.New("invalid deviceName")
	case func() bool { _, err := time.Parse(time.RFC3339, b.CreatedAt); return err != nil }():
		return nil, errors.New("invalid createdAt timestamp")
	case len(b.WalletKinds) == 0 || len(b.WalletKinds) > 8:
		return nil, errors.New("guardian bundle must list 1..8 wallet kinds")
	}
	seen := map[string]bool{}
	for _, k := range b.WalletKinds {
		if !allowedVaultWalletKinds[k] || seen[k] {
			return nil, errors.New("invalid or duplicate wallet kind")
		}
		seen[k] = true
		if addr, ok := b.WalletAddresses[k]; !ok || !evmAddressPattern.MatchString(addr) {
			return nil, errors.New("missing or invalid wallet address for kind " + k)
		}
	}
	env := b.Envelope
	salt, saltErr := base64.StdEncoding.DecodeString(env.SaltBase64)
	ct, ctErr := base64.StdEncoding.DecodeString(env.CiphertextBase64)
	expectedHash := computeVaultEnvelopeSHA256(env)
	switch {
	case len(b.WalletAddresses) != len(b.WalletKinds):
		return nil, errors.New("walletAddresses keys must match walletKinds")
	case env.Format != vaultFormatName || env.Version != 1 || env.KDF != vaultKDFName:
		return nil, errors.New("unsupported .cloakvault envelope header")
	case env.Rounds < vaultMinRounds || env.Rounds > vaultMaxRounds:
		return nil, errors.New("invalid PBKDF2 rounds")
	case saltErr != nil || len(salt) != 32:
		return nil, errors.New("invalid vault salt")
	case ctErr != nil || len(ct) < vaultMinCipherLen:
		return nil, errors.New("invalid vault ciphertext")
	case !sha256HexRegex.MatchString(b.EnvelopeSHA256) || subtle.ConstantTimeCompare([]byte(b.EnvelopeSHA256), []byte(expectedHash)) != 1:
		return nil, errors.New("guardian envelope SHA-256 checksum mismatch")
	}
	return marshalRedacted(b, "guardian bundle failed redaction check")
}

func (s *server) serveGuardianBundle(w http.ResponseWriter, r *http.Request) {
	if r.Method != "GET" {
		http.NotFound(w, r)
		return
	}
	deviceHash, ok := s.requirePairedLocked(w, r)
	if !ok {
		return
	}
	bundle := s.store.data.GuardianBundle
	s.mu.Unlock()
	if bundle == nil {
		reply(w, 404, map[string]string{
			"error":   "no_guardian_bundle",
			"message": "Create an encrypted .cloakvault backup on Cloak Mac to enable iPhone Guardian recovery.",
		})
		return
	}
	raw, err := validateGuardianBundle(bundle)
	if err != nil {
		http.Error(w, "guardian bundle unavailable", 500)
		return
	}
	writeSignedJSON(w, 200, deviceHash, raw)
}

// --- Companion Live Broker (wallets/summary & chat/turn) ---

type chatHistoryMessage struct {
	Role string `json:"role"`
	Text string `json:"text"`
}

type chatTurnRequest struct {
	TurnID          string               `json:"turnID"`
	ThreadID        string               `json:"threadID,omitempty"`
	Prompt          string               `json:"prompt"`
	History         []chatHistoryMessage `json:"history,omitempty"`
	Model           *string              `json:"model,omitempty"`
	SharedFolderIDs []string             `json:"sharedFolderIDs,omitempty"`
	MaxTokens       *int                 `json:"maxTokens,omitempty"`
}

type chatTurnResponse struct {
	TurnID              string   `json:"turnID"`
	ThreadID            string   `json:"threadID"`
	Answer              string   `json:"answer"`
	Model               string   `json:"model"`
	Route               string   `json:"route"`
	SecurityProfile     string   `json:"securityProfile"`
	GroundedFolderNames []string `json:"groundedFolderNames"`
	LatencyMs           int64    `json:"latencyMs"`
	CompletedAt         string   `json:"completedAt"`
}

type companionRequest struct {
	Ticket                 string                         `json:"ticket"`
	Operation              string                         `json:"operation"`
	ChatTurn               *chatTurnRequest               `json:"chatTurn,omitempty"`
	ControlApps            *controlAppsRequest            `json:"controlApps,omitempty"`
	ControlEarn            *controlEarnRequest            `json:"controlEarn,omitempty"`
	ControlSecurityProfile *controlSecurityProfileRequest `json:"controlSecurityProfile,omitempty"`
}

type companionResponse struct {
	Code int    `json:"code"`
	Body []byte `json:"body,omitempty"`
}

func (s *server) resetCompanionLocked() {
	s.walletCache = nil
	s.companion.reset(companionResponse{Code: 403})
}

func (s *server) serveWalletsSummary(w http.ResponseWriter, r *http.Request) {
	if r.Method != "GET" {
		http.NotFound(w, r)
		return
	}
	deviceHash, ok := s.requirePairedLocked(w, r)
	if !ok {
		return
	}
	if len(s.walletCache) > 0 {
		cached := append([]byte(nil), s.walletCache...)
		s.mu.Unlock()
		writeSignedJSON(w, 200, deviceHash, cached)
		return
	}
	ticket := token()
	res, ok := dispatchCallLocked(s, &s.companion, w, r, 4, 8*time.Second, 503, "Cloak is unavailable", "companion session changed",
		ticket, companionRequest{Ticket: ticket, Operation: "wallets-summary"})
	if !ok {
		return
	}
	if res.Code != 200 {
		http.Error(w, http.StatusText(res.Code), res.Code)
		return
	}
	var summary walletSummary
	if strict(strings.NewReader(string(res.Body)), &summary) != nil {
		http.Error(w, "wallet summary invalid", 500)
		return
	}
	clean, err := validateWalletSummary(&summary)
	if err != nil {
		http.Error(w, "wallet summary failed redaction", 500)
		return
	}
	writeSignedJSON(w, 200, deviceHash, clean)
}

func validateChatTurnRequest(req *chatTurnRequest) error {
	if req == nil || !uuid.MatchString(req.TurnID) {
		return errors.New("invalid turnID")
	}
	req.TurnID = strings.ToLower(req.TurnID)
	if req.ThreadID == "" {
		req.ThreadID = req.TurnID
	} else if !uuid.MatchString(req.ThreadID) {
		return errors.New("invalid threadID")
	} else {
		req.ThreadID = strings.ToLower(req.ThreadID)
	}
	switch {
	case !nonEmptyBounded(req.Prompt, 32768):
		return errors.New("invalid prompt")
	case len(req.History) > 64:
		return errors.New("too many history messages")
	case req.Model != nil && (len(*req.Model) > 128 || strings.ContainsAny(*req.Model, "\r\n")):
		return errors.New("invalid model name")
	case req.MaxTokens != nil && (*req.MaxTokens < 64 || *req.MaxTokens > 8192):
		return errors.New("maxTokens must be between 64 and 8192")
	case len(req.SharedFolderIDs) > 16:
		return errors.New("too many sharedFolderIDs")
	}
	for _, h := range req.History {
		if (h.Role != "user" && h.Role != "assistant") || !nonEmptyBounded(h.Text, 16384) {
			return errors.New("invalid history message")
		}
	}
	for _, id := range req.SharedFolderIDs {
		if !folderIDPattern.MatchString(id) {
			return errors.New("invalid shared folder identifier")
		}
	}
	return nil
}

func validateChatTurnResponse(body []byte, expectedTurnID string) ([]byte, error) {
	var resp chatTurnResponse
	if err := strict(strings.NewReader(string(body)), &resp); err != nil {
		return nil, err
	}
	switch {
	case !strings.EqualFold(resp.TurnID, expectedTurnID) || !uuid.MatchString(resp.ThreadID):
		return nil, errors.New("turn response identifier mismatch")
	case !allowedLocalChatRoutes[resp.Route] || !allowedSecurityProfiles[resp.SecurityProfile]:
		return nil, errors.New("chat turn must execute strictly on Cloak Desktop local route")
	case containsForbiddenLeak(resp.Model):
		return nil, errors.New("model name must not contain local paths")
	}
	if resp.GroundedFolderNames == nil {
		resp.GroundedFolderNames = []string{}
	}
	for _, name := range resp.GroundedFolderNames {
		if strings.ContainsAny(name, `/\`) || strings.Contains(name, "..") {
			return nil, errors.New("grounded folder name must not contain path separators")
		}
	}
	return json.Marshal(resp)
}

func (s *server) serveChatTurn(w http.ResponseWriter, r *http.Request) {
	if r.Method != "POST" {
		http.NotFound(w, r)
		return
	}
	var req chatTurnRequest
	if !decode(w, r, &req) {
		return
	}
	if err := validateChatTurnRequest(&req); err != nil {
		http.Error(w, err.Error(), 400)
		return
	}
	if _, ok := s.requirePairedLocked(w, r); !ok {
		return
	}
	for _, fid := range req.SharedFolderIDs {
		if !slices.Contains(s.store.data.ScreenshotFolders, fid) {
			s.mu.Unlock()
			http.Error(w, "folder unavailable", 403)
			return
		}
	}
	ticket := token()
	res, ok := dispatchCallLocked(s, &s.companion, w, r, 4, 75*time.Second, 504, "Cloak local model timed out", "companion session changed",
		ticket, companionRequest{Ticket: ticket, Operation: "chat-turn", ChatTurn: &req})
	if !ok {
		return
	}
	if res.Code != 200 {
		if len(res.Body) > 0 && res.Code >= 400 && res.Code < 600 {
			writeSignedJSON(w, res.Code, "", res.Body)
			return
		}
		http.Error(w, http.StatusText(res.Code), res.Code)
		return
	}
	clean, err := validateChatTurnResponse(res.Body, req.TurnID)
	if err != nil {
		http.Error(w, "local model reply invalid", 500)
		return
	}
	writeSignedJSON(w, 200, "", clean)
}

// --- Remote Desktop Control & Idle Earn (CloakDoor Pause, Darkbloom/Antseed, Emergency Lock) ---

var (
	allowedDesktopPlatforms = map[string]bool{"macos": true, "windows": true, "linux": true, "unknown": true}
	allowedEarnProviders    = map[string]bool{"darkbloom": true, "antseed": true}
	allowedEarnActions      = map[string]bool{"start": true, "stop": true}
	allowedEarnStatuses     = map[string]bool{
		"serving": true, "starting": true, "stopping": true, "stopped": true,
		"paused_qos": true, "not_set_up": true, "coming_soon": true, "unavailable": true, "error": true,
	}
)

type earnProviderStatus struct {
	ID                 string  `json:"id"`
	Name               string  `json:"name"`
	Status             string  `json:"status"`
	CanControl         bool    `json:"canControl"`
	ActiveModel        *string `json:"activeModel,omitempty"`
	PausedByQoS        bool    `json:"pausedByQoS"`
	RequestsServed     int     `json:"requestsServed"`
	FormattedEarnedUSD *string `json:"formattedEarnedUSD,omitempty"`
	Settlement         string  `json:"settlement"`
	Detail             string  `json:"detail"`
}

type earnStatus struct {
	Providers []earnProviderStatus `json:"providers"`
}

type remoteControlStatus struct {
	Version           int        `json:"version"`
	Platform          string     `json:"platform"`
	DeviceName        string     `json:"deviceName"`
	SecurityProfile   string     `json:"securityProfile"`
	AppsPaused        bool       `json:"appsPaused"`
	ConnectedAppCount int        `json:"connectedAppCount"`
	Earn              earnStatus `json:"earn"`
	UpdatedAt         string     `json:"updatedAt"`
}

type controlAppsRequest struct {
	Paused bool `json:"paused"`
}

type controlEarnRequest struct {
	Provider string `json:"provider"`
	Action   string `json:"action"`
}

type controlSecurityProfileRequest struct {
	SecurityProfile string `json:"securityProfile"`
}

func validateControlStatus(body []byte) ([]byte, error) {
	var st remoteControlStatus
	if err := strict(strings.NewReader(string(body)), &st); err != nil {
		return nil, err
	}
	if st.Version == 0 {
		st.Version = 1
	}
	if st.Platform == "" {
		st.Platform = desktopPlatform()
	}
	switch {
	case st.Version != 1:
		return nil, errors.New("unsupported control status version")
	case !allowedDesktopPlatforms[st.Platform]:
		return nil, errors.New("invalid desktop platform")
	case !nonEmptyBounded(st.DeviceName, 128):
		return nil, errors.New("invalid deviceName")
	case !allowedSecurityProfiles[st.SecurityProfile]:
		return nil, errors.New("invalid securityProfile")
	case st.ConnectedAppCount < 0 || st.ConnectedAppCount > 1000:
		return nil, errors.New("invalid connectedAppCount")
	case func() bool { _, err := time.Parse(time.RFC3339, st.UpdatedAt); return err != nil }():
		return nil, errors.New("invalid updatedAt timestamp")
	case len(st.Earn.Providers) > 8:
		return nil, errors.New("too many earn providers")
	}
	if st.Earn.Providers == nil {
		st.Earn.Providers = []earnProviderStatus{}
	}
	for _, p := range st.Earn.Providers {
		switch {
		case !allowedEarnProviders[p.ID]:
			return nil, errors.New("unsupported earn provider id")
		case !nonEmptyBounded(p.Name, 64) || !allowedEarnStatuses[p.Status]:
			return nil, errors.New("invalid earn provider state")
		case p.RequestsServed < 0 || len(p.Settlement) > 128 || len(p.Detail) > 256:
			return nil, errors.New("invalid earn provider metadata")
		case p.ActiveModel != nil && len(*p.ActiveModel) > 128:
			return nil, errors.New("invalid activeModel")
		case p.FormattedEarnedUSD != nil && len(*p.FormattedEarnedUSD) > 32:
			return nil, errors.New("invalid formattedEarnedUSD")
		}
	}
	return marshalRedacted(st, "control status failed redaction check")
}

func (s *server) serveControl(w http.ResponseWriter, r *http.Request, subpath string) {
	if !s.requirePaired(w, r) {
		return
	}
	var op string
	var reqPayload companionRequest

	switch {
	case r.Method == "GET" && subpath == "status":
		op = "control-status"
	case r.Method == "POST" && subpath == "apps":
		var body controlAppsRequest
		if !decode(w, r, &body) {
			return
		}
		op = "control-apps"
		reqPayload.ControlApps = &body
	case r.Method == "POST" && subpath == "earn":
		var body controlEarnRequest
		if !decode(w, r, &body) {
			return
		}
		body.Provider = strings.ToLower(strings.TrimSpace(body.Provider))
		body.Action = strings.ToLower(strings.TrimSpace(body.Action))
		if !allowedEarnProviders[body.Provider] || !allowedEarnActions[body.Action] {
			http.Error(w, "invalid earn control request", 400)
			return
		}
		op = "control-earn"
		reqPayload.ControlEarn = &body
	case r.Method == "POST" && subpath == "security-profile":
		var body controlSecurityProfileRequest
		if !decode(w, r, &body) {
			return
		}
		if body.SecurityProfile != "localOnly" {
			reply(w, 403, map[string]string{
				"error":   "security_profile_escalation_blocked",
				"message": "Remote mobile control can only lock Cloak Desktop to Local only.",
			})
			return
		}
		op = "control-security-profile"
		reqPayload.ControlSecurityProfile = &body
	default:
		http.NotFound(w, r)
		return
	}

	deviceHash, ok := s.requirePairedLocked(w, r)
	if !ok {
		return
	}
	ticket := token()
	reqPayload.Ticket = ticket
	reqPayload.Operation = op
	res, ok := dispatchCallLocked(s, &s.companion, w, r, 4, 10*time.Second, 503, "Cloak Desktop is unavailable", "companion session changed",
		ticket, reqPayload)
	if !ok {
		return
	}
	if res.Code != 200 {
		if len(res.Body) > 0 && res.Code >= 400 && res.Code < 600 && !containsForbiddenLeak(string(res.Body)) {
			writeSignedJSON(w, res.Code, deviceHash, res.Body)
			return
		}
		http.Error(w, http.StatusText(res.Code), res.Code)
		return
	}
	clean, err := validateControlStatus(res.Body)
	if err != nil {
		http.Error(w, "control status invalid", 500)
		return
	}
	writeSignedJSON(w, 200, deviceHash, clean)
}
