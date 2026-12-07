package main

import (
	"crypto/hmac"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/url"
	"regexp"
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

// --- Cryptographic Response Attestation ---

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

// --- Zero-Config Pairing URL & Origin Validation ---

func validTailscaleOrigin(raw string) bool {
	if raw == "" || len(raw) > 512 {
		return false
	}
	origin, err := url.Parse(raw)
	if err != nil || origin.Scheme != "https" || !strings.HasSuffix(strings.ToLower(origin.Hostname()), ".ts.net") {
		return false
	}
	return origin.User == nil && (origin.Path == "/" || origin.Path == "") && origin.RawQuery == "" && origin.Fragment == ""
}

func validLANOrigin(raw string) bool {
	if raw == "" || len(raw) > 256 {
		return false
	}
	origin, err := url.Parse(raw)
	if err != nil || (origin.Scheme != "http" && origin.Scheme != "https") {
		return false
	}
	if origin.User != nil || (origin.Path != "/" && origin.Path != "") || origin.RawQuery != "" || origin.Fragment != "" {
		return false
	}
	host := strings.ToLower(origin.Hostname())
	if host == "" {
		return false
	}
	if strings.HasSuffix(host, ".local") && len(host) > len(".local") && !strings.ContainsAny(host, " \t\r\n") {
		return true
	}
	ip := net.ParseIP(host)
	if ip == nil {
		return false
	}
	return ip.IsPrivate() || ip.IsLinkLocalUnicast() || ip.IsLoopback()
}

func validFingerprint(fp string) bool {
	return fingerprintRegex.MatchString(fp)
}

func buildPairingURL(invite, lan, serverOrigin, bonjour, desktopName, fp string) string {
	q := url.Values{}
	q.Set("v", "2")
	q.Set("invite", invite)
	if lan != "" {
		q.Set("lan", strings.TrimRight(lan, "/"))
	}
	if serverOrigin != "" {
		q.Set("server", strings.TrimRight(serverOrigin, "/"))
	}
	if bonjour != "" {
		q.Set("bonjour", bonjour)
	}
	if desktopName != "" {
		q.Set("name", desktopName)
	}
	if fp != "" {
		q.Set("fp", fp)
	}
	u := url.URL{Scheme: "regentsmobile", Host: "cloak-pair", RawQuery: q.Encode()}
	return u.String()
}

// --- Secret / Filesystem Path Redaction Guard ---

var forbiddenLeakFragments = []string{
	"/users/",
	"/library/",
	"/volumes/",
	"/private/var/",
	"c:/users/",
	"/appdata/",
	"c:/programdata/",
	"/home/",
	"/root/",
	"file://",
	"privatekeyhex",
	"private_key",
	"seedphrase",
	"seed_phrase",
	"mnemonic",
	"nsec1",
	"xprv",
}

var forbiddenTokenPrefixes = []string{
	"\"sk-",
	"\"inf_",
	"\"vk-",
}

func containsForbiddenLeak(raw string) bool {
	lower := strings.ReplaceAll(strings.ToLower(raw), `\/`, "/")
	lower = strings.ReplaceAll(lower, `\\`, "/")
	lower = strings.ReplaceAll(lower, `\`, "/")
	for _, frag := range forbiddenLeakFragments {
		if strings.Contains(lower, frag) {
			return true
		}
	}
	for _, pref := range forbiddenTokenPrefixes {
		if strings.Contains(lower, pref) {
			return true
		}
	}
	if strings.Contains(lower, "~/") {
		return true
	}
	return privKeyHexPattern.MatchString(raw)
}

func validOptionalAddress(addr *string) bool {
	if addr == nil {
		return true
	}
	return evmAddressPattern.MatchString(*addr)
}

// --- Deliverable 2: Signed, Read-Only Local Wallets Summary ---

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

var allowedWalletStatuses = map[string]bool{
	"ready": true, "low": true, "not_created": true, "checking": true, "error": true, "disabled": true,
}
var allowedArcStatuses = map[string]bool{
	"idle": true, "bridging": true, "pending_attestation": true, "not_created": true, "disabled": true,
}
var allowedShieldedStatuses = map[string]bool{
	"ready": true, "locked": true, "not_configured": true, "disabled": true,
}
var allowedTorPostures = map[string]bool{
	"offline": true, "bootstrapping": true, "connected": true, "direct": true,
}
var allowedSecurityProfiles = map[string]bool{
	"localOnly": true, "anonCloud": true, "privateCloud": true,
}

func validateWalletSummary(w *walletSummary) ([]byte, error) {
	if w == nil {
		return nil, errors.New("missing wallet summary")
	}
	if w.Version != 1 {
		return nil, errors.New("unsupported wallet summary version")
	}
	if _, err := time.Parse(time.RFC3339, w.GeneratedAt); err != nil {
		return nil, errors.New("invalid wallet summary timestamp")
	}
	if !validName(w.DeviceName) {
		return nil, errors.New("invalid device name")
	}
	if !allowedSecurityProfiles[w.SecurityProfile] {
		return nil, errors.New("invalid security profile")
	}
	if !allowedWalletStatuses[w.Boundless.Status] || !allowedWalletStatuses[w.Surplus.Status] || !allowedWalletStatuses[w.Venice.Status] {
		return nil, errors.New("invalid wallet status")
	}
	if !allowedArcStatuses[w.Arc.Status] || !allowedShieldedStatuses[w.Shielded.Status] || !allowedTorPostures[w.Shielded.TorPosture] {
		return nil, errors.New("invalid bridge or shielded wallet status")
	}
	if (w.Surplus.BillingMode != "wallet" && w.Surplus.BillingMode != "api_key") ||
		(w.Venice.BillingMode != "wallet" && w.Venice.BillingMode != "api_key") {
		return nil, errors.New("invalid billing mode")
	}
	if !validOptionalAddress(w.Boundless.DepositAddress) ||
		!validOptionalAddress(w.Surplus.DepositAddress) ||
		!validOptionalAddress(w.Venice.DepositAddress) ||
		!validOptionalAddress(w.Arc.DepositAddress) {
		return nil, errors.New("invalid deposit address format")
	}
	if w.Arc.PendingCCTPBurns < 0 || w.Shielded.NoteCount < 0 {
		return nil, errors.New("invalid negative count")
	}
	// Fail-closed enforcement of SecurityProfile isolation.
	if w.SecurityProfile == "localOnly" || w.SecurityProfile == "anonCloud" {
		if w.Boundless.Status != "disabled" || w.Boundless.DepositAddress != nil || w.Boundless.TotalMicroUSD != 0 ||
			w.Surplus.Status != "disabled" || w.Surplus.DepositAddress != nil || w.Surplus.TotalMicroUSD != 0 ||
			w.Venice.Status != "disabled" || w.Venice.DepositAddress != nil || w.Venice.TotalMicroUSD != 0 ||
			w.Arc.Status != "disabled" || w.Arc.DepositAddress != nil || w.Arc.TotalMicroUSD != 0 {
			return nil, errors.New("cloud wallets must be disabled under restricted security profile")
		}
	}
	raw, err := json.Marshal(w)
	if err != nil {
		return nil, err
	}
	if len(raw) > maxBody || containsForbiddenLeak(string(raw)) {
		return nil, errors.New("wallet summary failed redaction check")
	}
	return raw, nil
}

// --- Deliverable 3A: Remote Face ID Co-Sign Approval Queue ---

var allowedApprovalKinds = map[string]bool{
	"arc_bridge":          true,
	"shielded_withdrawal": true,
	"spend_cap_override":  true,
	"wallet_transfer":     true,
}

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
		rec := &s.store.data.Approvals[i]
		if rec.Status != "pending" {
			continue
		}
		exp, err := time.Parse(time.RFC3339, rec.ExpiresAt)
		if err != nil || !now.Before(exp) {
			rec.Status = "expired"
			changed = true
		}
	}
	return changed
}

func (s *server) createApprovalLocked(in *approvalCreateInput) (*approvalRecord, error) {
	if in == nil {
		return nil, errors.New("missing approval payload")
	}
	if !uuid.MatchString(in.ID) {
		return nil, errors.New("invalid approval ID")
	}
	if !allowedApprovalKinds[in.Kind] {
		return nil, errors.New("unsupported approval kind")
	}
	if len(strings.TrimSpace(in.Title)) == 0 || len(in.Title) > 160 ||
		len(strings.TrimSpace(in.Summary)) == 0 || len(in.Summary) > 512 ||
		len(strings.TrimSpace(in.FormattedAmount)) == 0 || len(in.FormattedAmount) > 64 ||
		len(strings.TrimSpace(in.SourceRail)) == 0 || len(in.SourceRail) > 64 ||
		len(strings.TrimSpace(in.DestinationRail)) == 0 || len(in.DestinationRail) > 64 ||
		len(strings.TrimSpace(in.Reason)) == 0 || len(in.Reason) > 256 {
		return nil, errors.New("invalid approval fields")
	}
	if !validOptionalAddress(in.DestinationAddress) {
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
	for _, existing := range s.store.data.Approvals {
		if strings.EqualFold(existing.ID, idLower) {
			return nil, errors.New("approval ID already exists")
		}
	}
	rec := approvalRecord{
		ID:                 idLower,
		Kind:               in.Kind,
		Title:              strings.TrimSpace(in.Title),
		Summary:            strings.TrimSpace(in.Summary),
		AmountMicroUSD:     in.AmountMicroUSD,
		FormattedAmount:    strings.TrimSpace(in.FormattedAmount),
		SourceRail:         strings.TrimSpace(in.SourceRail),
		DestinationRail:    strings.TrimSpace(in.DestinationRail),
		DestinationAddress: in.DestinationAddress,
		Reason:             strings.TrimSpace(in.Reason),
		DeviceName:         s.desktop,
		Status:             "pending",
		CreatedAt:          now.Format(time.RFC3339),
		ExpiresAt:          now.Add(time.Duration(ttl) * time.Second).Format(time.RFC3339),
		ChallengeNonce:     token(),
	}
	raw, err := json.Marshal(rec)
	if err != nil || containsForbiddenLeak(string(raw)) {
		return nil, errors.New("approval failed redaction check")
	}
	db := s.store.data
	approvals := append([]approvalRecord{}, db.Approvals...)
	approvals = append(approvals, rec)
	// Keep at most 64 most recent approval records.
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
	approvals := append([]approvalRecord{}, db.Approvals...)
	found := false
	for i := range approvals {
		if strings.EqualFold(approvals[i].ID, id) {
			if approvals[i].Status != "pending" {
				return errors.New("approval is no longer pending")
			}
			approvals[i].Status = "cancelled"
			ts := now.Format(time.RFC3339)
			approvals[i].DecidedAt = &ts
			found = true
			break
		}
	}
	if !found {
		return errors.New("approval not found")
	}
	db.Approvals = approvals
	return s.store.save(db)
}

func (s *server) serveApprovals(w http.ResponseWriter, r *http.Request, subpath string) {
	if r.Method == "GET" && subpath == "pending" {
		s.mu.Lock()
		defer s.mu.Unlock()
		db := s.store.data
		if db.Device == nil || !auth(r, db.Device.Hash) {
			http.Error(w, "device not paired", 401)
			return
		}
		if s.sweepExpiredApprovalsLocked(s.nowTime()) {
			_ = s.store.save(s.store.data)
		}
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
	if r.Method == "POST" && len(parts) == 2 && parts[1] == "decision" && uuid.MatchString(parts[0]) {
		var req approvalDecisionRequest
		if !decode(w, r, &req) {
			return
		}
		if req.Decision != "approved" && req.Decision != "rejected" {
			http.Error(w, "decision must be approved or rejected", 400)
			return
		}
		if req.Decision == "approved" && !req.BiometricVerified {
			http.Error(w, "biometric verification required to approve", 400)
			return
		}
		if !validToken(req.ChallengeNonce) {
			http.Error(w, "invalid challenge nonce", 400)
			return
		}
		if req.DecidedByDevice != "" && !validName(req.DecidedByDevice) {
			http.Error(w, "invalid deciding device name", 400)
			return
		}
		if req.Note != nil && len(*req.Note) > 256 {
			http.Error(w, "note too long", 400)
			return
		}
		if req.Signature != nil && len(*req.Signature) > 1024 {
			http.Error(w, "signature too long", 400)
			return
		}

		s.mu.Lock()
		defer s.mu.Unlock()
		db := s.store.data
		if db.Device == nil || !auth(r, db.Device.Hash) {
			http.Error(w, "device not paired", 401)
			return
		}
		now := s.nowTime()
		if s.sweepExpiredApprovalsLocked(now) {
			_ = s.store.save(s.store.data)
		}
		approvals := append([]approvalRecord{}, s.store.data.Approvals...)
		idx := -1
		for i := range approvals {
			if strings.EqualFold(approvals[i].ID, parts[0]) {
				idx = i
				break
			}
		}
		if idx < 0 {
			http.Error(w, "approval not found", 404)
			return
		}
		target := approvals[idx]
		if target.Status == "expired" {
			http.Error(w, "approval expired", 410)
			return
		}
		if target.Status != "pending" {
			http.Error(w, "approval already finalized", 409)
			return
		}
		if subtle.ConstantTimeCompare([]byte(req.ChallengeNonce), []byte(target.ChallengeNonce)) != 1 {
			http.Error(w, "challenge nonce mismatch", 403)
			return
		}
		decidedAt := now.Format(time.RFC3339)
		deviceName := req.DecidedByDevice
		if deviceName == "" {
			deviceName = db.Device.Name
		}
		approvals[idx].Status = req.Decision
		approvals[idx].DecidedAt = &decidedAt
		approvals[idx].DecidedByDevice = &deviceName
		approvals[idx].BiometricVerified = req.BiometricVerified
		approvals[idx].Signature = req.Signature
		approvals[idx].Note = req.Note

		nextDB := s.store.data
		nextDB.Approvals = approvals
		if err := s.store.save(nextDB); err != nil {
			http.Error(w, "could not save approval decision", 500)
			return
		}
		wakeDesktop()
		reply(w, 200, approvalDecisionResponse{
			ID:                approvals[idx].ID,
			Status:            approvals[idx].Status,
			DecidedAt:         decidedAt,
			BiometricVerified: approvals[idx].BiometricVerified,
		})
		return
	}

	http.NotFound(w, r)
}

// --- Deliverable 3B: .cloakvault Guardian Protocol ---

const (
	vaultFormatName   = "regents-cloak-wallet-vault"
	vaultKDFName      = "pbkdf2-hmac-sha512"
	vaultMinRounds    = 100_000
	vaultMaxRounds    = 5_000_000
	vaultMinCipherLen = 28 // 12-byte nonce + 16-byte Poly1305 tag
)

var allowedVaultWalletKinds = map[string]bool{
	"venice": true, "surplus": true, "tempo": true, "arc": true,
}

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
	canonical := fmt.Sprintf("%s|%d|%s|%d|%s|%s",
		env.Format, env.Version, env.KDF, env.Rounds, env.SaltBase64, env.CiphertextBase64)
	sum := sha256.Sum256([]byte(canonical))
	return hex.EncodeToString(sum[:])
}

func validateGuardianBundle(b *guardianBundle) ([]byte, error) {
	if b == nil {
		return nil, errors.New("missing guardian bundle")
	}
	if b.SchemaVersion != 1 {
		return nil, errors.New("unsupported guardian bundle schemaVersion")
	}
	if !uuid.MatchString(b.BundleID) {
		return nil, errors.New("invalid bundleID")
	}
	if !validName(b.DeviceName) {
		return nil, errors.New("invalid deviceName")
	}
	if _, err := time.Parse(time.RFC3339, b.CreatedAt); err != nil {
		return nil, errors.New("invalid createdAt timestamp")
	}
	if len(b.WalletKinds) == 0 || len(b.WalletKinds) > 8 {
		return nil, errors.New("guardian bundle must list 1..8 wallet kinds")
	}
	seen := map[string]bool{}
	for _, k := range b.WalletKinds {
		if !allowedVaultWalletKinds[k] || seen[k] {
			return nil, errors.New("invalid or duplicate wallet kind")
		}
		seen[k] = true
		addr, ok := b.WalletAddresses[k]
		if !ok || !evmAddressPattern.MatchString(addr) {
			return nil, errors.New("missing or invalid wallet address for kind " + k)
		}
	}
	if len(b.WalletAddresses) != len(b.WalletKinds) {
		return nil, errors.New("walletAddresses keys must match walletKinds")
	}
	env := b.Envelope
	if env.Format != vaultFormatName || env.Version != 1 || env.KDF != vaultKDFName {
		return nil, errors.New("unsupported .cloakvault envelope header")
	}
	if env.Rounds < vaultMinRounds || env.Rounds > vaultMaxRounds {
		return nil, errors.New("invalid PBKDF2 rounds")
	}
	salt, err := base64.StdEncoding.DecodeString(env.SaltBase64)
	if err != nil || len(salt) != 32 {
		return nil, errors.New("invalid vault salt")
	}
	ciphertext, err := base64.StdEncoding.DecodeString(env.CiphertextBase64)
	if err != nil || len(ciphertext) < vaultMinCipherLen {
		return nil, errors.New("invalid vault ciphertext")
	}
	expectedHash := computeVaultEnvelopeSHA256(env)
	if !sha256HexRegex.MatchString(b.EnvelopeSHA256) || subtle.ConstantTimeCompare([]byte(b.EnvelopeSHA256), []byte(expectedHash)) != 1 {
		return nil, errors.New("guardian envelope SHA-256 checksum mismatch")
	}
	raw, err := json.Marshal(b)
	if err != nil {
		return nil, err
	}
	if len(raw) > maxBody || containsForbiddenLeak(string(raw)) {
		return nil, errors.New("guardian bundle failed redaction check")
	}
	return raw, nil
}

func (s *server) serveGuardianBundle(w http.ResponseWriter, r *http.Request) {
	if r.Method != "GET" {
		http.NotFound(w, r)
		return
	}
	s.mu.Lock()
	db := s.store.data
	if db.Device == nil || !auth(r, db.Device.Hash) {
		s.mu.Unlock()
		http.Error(w, "device not paired", 401)
		return
	}
	deviceHash := db.Device.Hash
	bundle := db.GuardianBundle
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

// --- Deliverable 3C & Live Broker: Companion Requests (wallets/summary & chat/turn) ---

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
	Ticket    string           `json:"ticket"`
	Operation string           `json:"operation"`
	ChatTurn  *chatTurnRequest `json:"chatTurn,omitempty"`
}

type companionResponse struct {
	Code int    `json:"code"`
	Body []byte `json:"body,omitempty"`
}

type pendingCompanion struct {
	request companionRequest
	sent    bool
	done    chan companionResponse
}

type companionBroker struct {
	epoch       string
	calls       []*pendingCompanion
	walletCache []byte
}

func (s *server) resetCompanionLocked() {
	s.companion.epoch = token()
	s.companion.walletCache = nil
	for _, call := range s.companion.calls {
		call.done <- companionResponse{Code: 403}
	}
	s.companion.calls = nil
	wakeDesktop()
}

func (s *server) nextCompanionLocked() any {
	out := struct {
		Epoch   string            `json:"epoch"`
		Shared  []string          `json:"shared"`
		Request *companionRequest `json:"request,omitempty"`
	}{
		Epoch:  s.companion.epoch,
		Shared: append([]string{}, s.store.data.ScreenshotFolders...),
	}
	for _, call := range s.companion.calls {
		if !call.sent {
			call.sent = true
			out.Request = &call.request
			break
		}
	}
	return out
}

func (s *server) finishCompanionLocked(c command) {
	for i, call := range s.companion.calls {
		if call.request.Ticket == c.ID && call.sent && c.CompanionResponse != nil {
			s.companion.calls = slices.Delete(s.companion.calls, i, i+1)
			call.done <- *c.CompanionResponse
			return
		}
	}
}

func (s *server) serveWalletsSummary(w http.ResponseWriter, r *http.Request) {
	if r.Method != "GET" {
		http.NotFound(w, r)
		return
	}
	s.mu.Lock()
	device := s.store.data.Device
	if device == nil || !auth(r, device.Hash) {
		s.mu.Unlock()
		http.Error(w, "device not paired", 401)
		return
	}
	deviceHash := device.Hash
	if len(s.companion.walletCache) > 0 {
		cached := append([]byte(nil), s.companion.walletCache...)
		s.mu.Unlock()
		writeSignedJSON(w, 200, deviceHash, cached)
		return
	}
	if len(s.companion.calls) >= 4 {
		s.mu.Unlock()
		http.Error(w, "Mac is busy", 429)
		return
	}
	epoch := s.companion.epoch
	req := companionRequest{Ticket: token(), Operation: "wallets-summary"}
	call := &pendingCompanion{request: req, done: make(chan companionResponse, 1)}
	s.companion.calls = append(s.companion.calls, call)
	wakeDesktop()
	s.mu.Unlock()
	defer func() {
		s.mu.Lock()
		s.companion.calls = slices.DeleteFunc(s.companion.calls, func(p *pendingCompanion) bool { return p == call })
		s.mu.Unlock()
	}()

	select {
	case res := <-call.done:
		s.mu.Lock()
		cur := s.store.data.Device
		paired := cur != nil && auth(r, cur.Hash)
		sameEpoch := s.companion.epoch == epoch
		s.mu.Unlock()
		if !paired {
			http.Error(w, "device not paired", 401)
			return
		}
		if !sameEpoch {
			http.Error(w, "companion session changed", 403)
			return
		}
		if res.Code != 200 {
			http.Error(w, http.StatusText(res.Code), res.Code)
			return
		}
		var summary walletSummary
		if err := strict(strings.NewReader(string(res.Body)), &summary); err != nil {
			http.Error(w, "wallet summary invalid", 500)
			return
		}
		clean, err := validateWalletSummary(&summary)
		if err != nil {
			http.Error(w, "wallet summary failed redaction", 500)
			return
		}
		writeSignedJSON(w, 200, deviceHash, clean)
	case <-r.Context().Done():
	case <-time.After(8 * time.Second):
		http.Error(w, "Cloak is unavailable", 503)
	}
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
	if strings.TrimSpace(req.Prompt) == "" || len(req.Prompt) > 32768 {
		return errors.New("invalid prompt")
	}
	if len(req.History) > 64 {
		return errors.New("too many history messages")
	}
	for _, h := range req.History {
		if (h.Role != "user" && h.Role != "assistant") || strings.TrimSpace(h.Text) == "" || len(h.Text) > 16384 {
			return errors.New("invalid history message")
		}
	}
	if req.Model != nil && (len(*req.Model) > 128 || strings.ContainsAny(*req.Model, "\r\n")) {
		return errors.New("invalid model name")
	}
	if req.MaxTokens != nil && (*req.MaxTokens < 64 || *req.MaxTokens > 8192) {
		return errors.New("maxTokens must be between 64 and 8192")
	}
	if len(req.SharedFolderIDs) > 16 {
		return errors.New("too many sharedFolderIDs")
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
	if !strings.EqualFold(resp.TurnID, expectedTurnID) || !uuid.MatchString(resp.ThreadID) {
		return nil, errors.New("turn response identifier mismatch")
	}
	if resp.Route != "cloak_mac_local" || !allowedSecurityProfiles[resp.SecurityProfile] {
		return nil, errors.New("chat turn must execute strictly on Cloak Mac local route")
	}
	if resp.GroundedFolderNames == nil {
		resp.GroundedFolderNames = []string{}
	}
	for _, name := range resp.GroundedFolderNames {
		if strings.Contains(name, "/") || strings.Contains(name, "\\") || strings.Contains(name, "..") {
			return nil, errors.New("grounded folder name must not contain path separators")
		}
	}
	if containsForbiddenLeak(resp.Model) {
		return nil, errors.New("model name must not contain local paths")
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
	s.mu.Lock()
	device := s.store.data.Device
	if device == nil || !auth(r, device.Hash) {
		s.mu.Unlock()
		http.Error(w, "device not paired", 401)
		return
	}
	for _, fid := range req.SharedFolderIDs {
		if !slices.Contains(s.store.data.ScreenshotFolders, fid) {
			s.mu.Unlock()
			http.Error(w, "folder unavailable", 403)
			return
		}
	}
	if len(s.companion.calls) >= 4 {
		s.mu.Unlock()
		http.Error(w, "Mac is busy", 429)
		return
	}
	epoch := s.companion.epoch
	creq := companionRequest{Ticket: token(), Operation: "chat-turn", ChatTurn: &req}
	call := &pendingCompanion{request: creq, done: make(chan companionResponse, 1)}
	s.companion.calls = append(s.companion.calls, call)
	wakeDesktop()
	s.mu.Unlock()
	defer func() {
		s.mu.Lock()
		s.companion.calls = slices.DeleteFunc(s.companion.calls, func(p *pendingCompanion) bool { return p == call })
		s.mu.Unlock()
	}()

	select {
	case res := <-call.done:
		s.mu.Lock()
		cur := s.store.data.Device
		paired := cur != nil && auth(r, cur.Hash)
		sameEpoch := s.companion.epoch == epoch
		s.mu.Unlock()
		if !paired {
			http.Error(w, "device not paired", 401)
			return
		}
		if !sameEpoch {
			http.Error(w, "companion session changed", 403)
			return
		}
		if res.Code != 200 {
			if len(res.Body) > 0 && res.Code >= 400 && res.Code < 600 {
				w.Header().Set("Content-Type", "application/json")
				w.WriteHeader(res.Code)
				_, _ = w.Write(res.Body)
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
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(200)
		_, _ = w.Write(clean)
	case <-r.Context().Done():
	case <-time.After(75 * time.Second):
		http.Error(w, "Cloak local model timed out", 504)
	}
}
