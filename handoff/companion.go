package main

import (
	"bytes"
	"context"
	"crypto/ecdsa"
	"crypto/ed25519"
	"crypto/elliptic"
	"crypto/hmac"
	crand "crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"math/big"
	"net"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"slices"
	"strings"
	"time"
)

var (
	evmAddressPattern       = regexp.MustCompile(`^0x[0-9a-fA-F]{40}$`)
	privKeyHexPattern       = regexp.MustCompile(`0x[0-9a-fA-F]{64}`)
	fingerprintRegex        = regexp.MustCompile(`^[0-9a-f]{16}$`)
	sha256HexRegex          = regexp.MustCompile(`^[0-9a-f]{64}$`)
	defaultMeshCapabilities = []string{"chat", "stream", "models", "embeddings", "decisions"}
	allowedDeviceKinds      = map[string]bool{"phone": true, "desktop": true}
	allowedApprovalStages = map[string]bool{
		"claimOrFund": true, "finalPublish": true, "execute": true, "configure": true,
	}
	allowedCapabilities = map[string]bool{
		"chat": true, "stream": true, "models": true, "embeddings": true, "decisions": true,
		"wallets": true, "approvals": true, "control": true, "screenshots": true, "transfers": true,
		"aztec-zktls": true,
	}
	errStreamLeakBlocked = errors.New("response blocked by privacy leak guard")
)

func companionSignatureHex(deviceHashHex string, body []byte) string {
	key := sha256.Sum256([]byte("cloak-companion-sig-v1:" + deviceHashHex))
	mac := hmac.New(sha256.New, key[:])
	_, _ = mac.Write(body)
	return hex.EncodeToString(mac.Sum(nil))
}

func companionSignature(deviceHashHex string, body []byte) string {
	return "hmac-sha256=" + companionSignatureHex(deviceHashHex, body)
}

func normLower(s string) string { return strings.ToLower(strings.TrimSpace(s)) }
func trimSlash(s string) string { return strings.TrimRight(strings.TrimSpace(s), "/") }

func decodeStrictBytes(body []byte, dst any) error { return strict(bytes.NewReader(body), dst) }

func normalizeDeviceKind(raw string) (string, bool) {
	k := normLower(raw)
	if k == "" {
		return "phone", true
	}
	return k, allowedDeviceKinds[k]
}

func normalizeCapabilities(raw []string) ([]string, bool) {
	if len(raw) == 0 {
		return append([]string(nil), defaultMeshCapabilities...), true
	}
	if len(raw) > 16 {
		return nil, false
	}
	out := make([]string, 0, len(raw))
	seen := make(map[string]bool, len(raw))
	for _, c := range raw {
		norm := normLower(c)
		if !allowedCapabilities[norm] {
			return nil, false
		}
		if !seen[norm] {
			seen[norm] = true
			out = append(out, norm)
		}
	}
	return out, true
}

func requireMethod(w http.ResponseWriter, r *http.Request, method string) bool {
	if r.Method != method {
		http.NotFound(w, r)
		return false
	}
	return true
}

func (s *server) requireUnlockedPairedLocked(w http.ResponseWriter, r *http.Request) (string, bool) {
	deviceHash, ok := s.requirePairedLocked(w, r)
	if !ok {
		return "", false
	}
	if s.meshLocked {
		s.mu.Unlock()
		writeMeshLockedError(w)
		return "", false
	}
	return deviceHash, true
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
	if !ok || u.Scheme != "https" {
		return false
	}
	host := strings.ToLower(u.Hostname())
	return len(host) > len(".ts.net") &&
		strings.HasSuffix(host, ".ts.net") &&
		!strings.HasPrefix(host, ".") &&
		!strings.Contains(host, "..") &&
		!strings.ContainsAny(host, " \t\r\n")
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
	if strings.HasSuffix(host, ".local") && len(host) > len(".local") &&
		!strings.HasPrefix(host, ".") && !strings.Contains(host, "..") && !strings.ContainsAny(host, " \t\r\n") {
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

func currentHandoffSANIPs() []net.IP {
	seen := map[string]bool{"127.0.0.1": true, "::1": true}
	ips := []net.IP{net.ParseIP("127.0.0.1"), net.ParseIP("::1")}
	if addrs, err := net.InterfaceAddrs(); err == nil {
		for _, a := range addrs {
			if ipNet, ok := a.(*net.IPNet); ok && ipNet.IP != nil && !ipNet.IP.IsMulticast() && !ipNet.IP.IsUnspecified() {
				ip := ipNet.IP
				if ip4 := ip.To4(); ip4 != nil { ip = ip4 }
				if k := ip.String(); !seen[k] { seen[k] = true; ips = append(ips, ip) }
			}
		}
	}
	return ips
}

func writePrivateFileAtomic(path string, data []byte) error {
	dir := filepath.Dir(path)
	if err := os.MkdirAll(dir, 0o700); err != nil { return err }
	f, err := os.CreateTemp(dir, ".cloak-tls-*")
	if err != nil { return err }
	defer os.Remove(f.Name())
	if err = f.Chmod(0o600); err == nil { _, err = f.Write(data) }
	if err == nil { err = f.Sync() }
	if closeErr := f.Close(); err == nil { err = closeErr }
	if err != nil { return err }
	return os.Rename(f.Name(), path)
}

func loadOrCreateTLSConfig(storagePath, certPath, keyPath string) (*tls.Config, string, error) {
	if strings.TrimSpace(certPath) != "" || strings.TrimSpace(keyPath) != "" {
		return loadOptionalTLSConfig(certPath, keyPath)
	}
	keyFile, certFile := storagePath+".tls.key", storagePath+".tls.crt"
	var priv *ecdsa.PrivateKey
	if raw, err := os.ReadFile(keyFile); err == nil {
		if blk, _ := pem.Decode(raw); blk != nil {
			if k, err := x509.ParseECPrivateKey(blk.Bytes); err == nil { priv = k }
		}
	}
	if priv == nil {
		var err error
		if priv, err = ecdsa.GenerateKey(elliptic.P256(), crand.Reader); err != nil { return nil, "", err }
		der, err := x509.MarshalECPrivateKey(priv)
		if err != nil { return nil, "", err }
		if err := writePrivateFileAtomic(keyFile, pem.EncodeToMemory(&pem.Block{Type: "EC PRIVATE KEY", Bytes: der})); err != nil { return nil, "", err }
	}
	ips := currentHandoffSANIPs()
	reuse := false
	if cert, err := tls.LoadX509KeyPair(certFile, keyFile); err == nil && len(cert.Certificate) > 0 {
		if leaf, err := x509.ParseCertificate(cert.Certificate[0]); err == nil && time.Now().Add(30*24*time.Hour).Before(leaf.NotAfter) {
			have := map[string]bool{}
			for _, ip := range leaf.IPAddresses { have[ip.String()] = true }
			reuse = true
			for _, ip := range ips { if !have[ip.String()] { reuse = false; break } }
		}
	}
	if !reuse {
		serial, err := crand.Int(crand.Reader, new(big.Int).Lsh(big.NewInt(1), 128))
		if err != nil { return nil, "", err }
		tmpl := &x509.Certificate{
			SerialNumber: serial, Subject: pkix.Name{CommonName: "cloak-handoff"},
			NotBefore: time.Now().Add(-5 * time.Minute), NotAfter: time.Now().Add(730 * 24 * time.Hour),
			KeyUsage: x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
			DNSNames: []string{"localhost", "cloak.local"}, IPAddresses: ips,
		}
		der, err := x509.CreateCertificate(crand.Reader, tmpl, tmpl, &priv.PublicKey, priv)
		if err != nil { return nil, "", err }
		if err := writePrivateFileAtomic(certFile, pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})); err != nil { return nil, "", err }
	}
	return loadOptionalTLSConfig(certFile, keyFile)
}

func decodeKeyOrSigBytes(raw string) ([]byte, error) {
	trimmed := strings.TrimSpace(raw)
	prefixes := []string{
		"p256-der-base64:", "p256-raw-base64:", "p256-x963-base64:", "p256-spki-base64:",
		"ed25519-base64:", "ecdsa-p256-sha256=", "ed25519=",
	}
	for _, prefix := range prefixes {
		if strings.HasPrefix(strings.ToLower(trimmed), prefix) {
			trimmed = strings.TrimSpace(trimmed[len(prefix):])
			break
		}
	}
	if trimmed == "" {
		return nil, errors.New("empty")
	}
	for _, enc := range []*base64.Encoding{base64.StdEncoding, base64.RawStdEncoding, base64.RawURLEncoding} {
		if b, err := enc.DecodeString(trimmed); err == nil && len(b) > 0 {
			return b, nil
		}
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

// approvalBindingV3 mirrors Rust `approval_contract::ApprovalBindingV3` with fields
// ordered strictly by RFC 8785 UTF-16 key order for deterministic canonical JCS serialization.
type approvalBindingV3 struct {
	ApprovalID           string `json:"approvalId"`
	ApprovingDeviceID    string `json:"approvingDeviceId"`
	ApprovingPrincipalID string `json:"approvingPrincipalId"`
	ArtifactOrArgsSha256 string `json:"artifactOrArgsSha256"`
	ChallengeNonce       string `json:"challengeNonce"`
	Currency             string `json:"currency"`
	Destination          string `json:"destination"`
	ExpiresAtRfc3339     string `json:"expiresAtRfc3339"`
	MaxCostMicroUsd      uint64 `json:"maxCostMicroUsd"`
	OperationKind        string `json:"operationKind"`
	PolicyEpoch          uint64 `json:"policyEpoch"`
	PostureHash          string `json:"postureHash"`
	SchemaVersion        uint32 `json:"schemaVersion"`
	Stage                string `json:"stage"`
}

func canonicalApprovalBindingV3Bytes(b approvalBindingV3) ([]byte, error) {
	return canonicalJCSFromStruct(b)
}

func verifyPayloadWithPublicKey(pubKeyStr, sigStr string, payloads [][]byte) bool {
	pub, err := parseDevicePublicKey(pubKeyStr)
	if err != nil {
		return false
	}
	sig, err := decodeKeyOrSigBytes(sigStr)
	if err != nil {
		return false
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

func verifyApprovalBindingV3Signature(pubKeyStr, sigStr string, binding approvalBindingV3, decision string) bool {
	canon, err := canonicalApprovalBindingV3Bytes(binding)
	if err != nil {
		return false
	}
	// Strictly require decision-bound payload ("v3|<decision>|<jcs>") — never accept bare `canon`,
	// which would allow replaying a "rejected" signature as "approved".
	prefixed := append([]byte("v3|"+strings.ToLower(strings.TrimSpace(decision))+"|"), canon...)
	return verifyPayloadWithPublicKey(pubKeyStr, sigStr, [][]byte{prefixed})
}

func verifyApprovalSignature(pubKeyStr, sigStr, approvalID, challengeNonce, decision string) bool {
	idLower := strings.ToLower(approvalID)
	payloads := [][]byte{
		[]byte(idLower + "|" + challengeNonce + "|" + decision),
		[]byte(idLower + challengeNonce + decision),
	}
	return verifyPayloadWithPublicKey(pubKeyStr, sigStr, payloads)
}

var (
	goosPlatforms  = map[string]string{"darwin": "macos", "windows": "windows", "linux": "linux"}
	platformRoutes = map[string]string{
		"macos": "cloak_mac_local", "windows": "cloak_windows_local", "linux": "cloak_linux_local",
	}
)

func desktopPlatform() string {
	if p, ok := goosPlatforms[runtime.GOOS]; ok {
		return p
	}
	return "unknown"
}

func desktopLocalRoute() string {
	if r, ok := platformRoutes[desktopPlatform()]; ok {
		return r
	}
	return "cloak_desktop_local"
}

func buildPairingURL(invite, lan, serverOrigin, bonjour, desktopName, fp, spkiPin string) string {
	q := url.Values{"v": {"2"}, "invite": {invite}, "platform": {desktopPlatform()}}
	for _, kv := range [][2]string{
		{"lan", trimSlash(lan)}, {"server", trimSlash(serverOrigin)},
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

func streamDeltaContainsLeak(accumulated, delta string) bool {
	if containsForbiddenLeak(delta) {
		return true
	}
	if accumulated == "" {
		return false
	}
	const overlap = 128
	if len(accumulated) > overlap {
		accumulated = accumulated[len(accumulated)-overlap:]
	}
	return containsForbiddenLeak(accumulated + delta)
}

func marshalRedactedChecked(v any, errMsg string, allowTxHash bool) ([]byte, error) {
	raw, err := json.Marshal(v)
	if err != nil {
		return nil, err
	}
	check := string(raw)
	if allowTxHash {
		check = txHashFieldRegex.ReplaceAllString(check, `"txHash":"<tx>"`)
	}
	if len(raw) > maxBody || containsForbiddenLeak(check) {
		return nil, errors.New(errMsg)
	}
	return raw, nil
}

func marshalRedacted(v any, errMsg string) ([]byte, error) {
	return marshalRedactedChecked(v, errMsg, false)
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

type aztecWalletSummary struct {
	Status              string  `json:"status"`
	Network             string  `json:"network"`
	IsPreviewNetwork    bool    `json:"isPreviewNetwork"`
	PxeReady            bool    `json:"pxeReady"`
	TorPosture          string  `json:"torPosture"`
	NoteCount           int     `json:"noteCount"`
	ShieldedBalanceText *string `json:"shieldedBalanceText,omitempty"`
	AssetSymbol         *string `json:"assetSymbol,omitempty"`
	AztecAddressShort   *string `json:"aztecAddressShort,omitempty"`
	RevolutRailEnabled  bool    `json:"revolutRailEnabled"`
	PendingHandoffCount int     `json:"pendingHandoffCount"`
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
	Aztec                  *aztecWalletSummary    `json:"aztec,omitempty"`
}

var (
	allowedWalletStatuses   = map[string]bool{"ready": true, "low": true, "not_created": true, "checking": true, "error": true, "disabled": true}
	allowedArcStatuses      = map[string]bool{"idle": true, "bridging": true, "pending_attestation": true, "not_created": true, "disabled": true}
	allowedShieldedStatuses = map[string]bool{"ready": true, "locked": true, "not_configured": true, "disabled": true}
	allowedAztecStatuses    = map[string]bool{"ready": true, "locked": true, "pack_pending": true, "not_configured": true, "offline": true}
	allowedAztecNetworks    = map[string]bool{"aztec-sandbox": true, "aztec-testnet": true}
	allowedTorPostures      = map[string]bool{"offline": true, "bootstrapping": true, "connected": true, "direct": true}
	allowedSecurityProfiles = map[string]bool{"localOnly": true, "anonCloud": true, "privateCloud": true}
	allowedApprovalKinds    = map[string]bool{
		"arc_bridge": true, "shielded_withdrawal": true, "spend_cap_override": true, "wallet_transfer": true,
		"railgun_shielded": true, "privacy_pools_v2": true, "zkapi_credential": true, "pq_frame_tx": true,
		"taskmarket_action": true, "aztec_zktls_fund": true, "aztec_zktls_claim": true,
	}
	allowedASPStatuses = map[string]bool{"": true, "verified": true, "pending": true, "not_applicable": true}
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
	case !validRFC3339(w.GeneratedAt):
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
	case w.Aztec != nil && (!allowedAztecStatuses[w.Aztec.Status] || !allowedAztecNetworks[w.Aztec.Network] ||
		!allowedTorPostures[w.Aztec.TorPosture] || w.Aztec.NoteCount < 0 || w.Aztec.PendingHandoffCount < 0 ||
		(w.Aztec.AztecAddressShort != nil && len(*w.Aztec.AztecAddressShort) > 16)):
		return nil, errors.New("invalid aztec wallet summary")
	}
	return marshalRedacted(w, "wallet summary failed redaction check")
}

// --- Remote Face ID Co-Sign Approval Queue ---

type approvalPrivacyMetadata struct {
	ProtocolBadge       *string `json:"protocolBadge,omitempty"`
	ASPStatus           *string `json:"aspStatus,omitempty"`
	ASPRoot             *string `json:"aspRoot,omitempty"`
	ProofCommitment     *string `json:"proofCommitment,omitempty"`
	RelayerFeeFormatted *string `json:"relayerFeeFormatted,omitempty"`
	PQScheme            *string `json:"pqScheme,omitempty"`
	FrameNonce          *uint64 `json:"frameNonce,omitempty"`
	TorRouted           *bool   `json:"torRouted,omitempty"`
	SpendGuardrailCap   *string `json:"spendGuardrailCap,omitempty"`
	FormalModelRef      *string `json:"formalModelRef,omitempty"`
}

func validateOptionalPrivacyMetadata(kind string, meta *approvalPrivacyMetadata) error {
	if meta == nil {
		return nil
	}
	for _, field := range []*string{
		meta.ProtocolBadge, meta.ASPStatus, meta.ASPRoot, meta.ProofCommitment,
		meta.RelayerFeeFormatted, meta.PQScheme, meta.SpendGuardrailCap, meta.FormalModelRef,
	} {
		if field != nil && len(strings.TrimSpace(*field)) > 128 {
			return errors.New("privacy metadata field exceeds length limit")
		}
	}
	if meta.ASPStatus != nil {
		status := strings.ToLower(strings.TrimSpace(*meta.ASPStatus))
		if !allowedASPStatuses[status] {
			return errors.New("invalid ASP status")
		}
		if kind == "privacy_pools_v2" && status == "pending" {
			return errors.New("privacy pools v2 approval blocked: ASP association set is pending")
		}
	}
	if kind == "pq_frame_tx" && meta.TorRouted != nil && !*meta.TorRouted {
		return errors.New("post-quantum frame clearnet bypass blocked")
	}
	return nil
}

type aztecZkTlsApprovalMetadata struct {
	ProtocolBadge       string   `json:"protocolBadge"`
	Network             string   `json:"network"`
	IsPreviewNetwork    bool     `json:"isPreviewNetwork"`
	FiatRail            string   `json:"fiatRail"`
	FiatAmountDisplay   string   `json:"fiatAmountDisplay"`
	ZkTlsScheme         string   `json:"zkTlsScheme"`
	NotaryLabel         string   `json:"notaryLabel"`
	ProofCommitment     string   `json:"proofCommitment"`
	NullifierHash       string   `json:"nullifierHash"`
	AztecRecipientShort *string  `json:"aztecRecipientShort,omitempty"`
	TorRouted           bool     `json:"torRouted"`
	LocalProofVerified  bool     `json:"localProofVerified"`
	Warnings            []string `json:"warnings"`
}

func validSha256Prefixed(raw string) bool {
	return strings.HasPrefix(raw, "sha256:") && len(raw) == 71 && sha256HexRegex.MatchString(raw[7:])
}

func validateOptionalAztecZkTlsMetadata(kind string, meta *aztecZkTlsApprovalMetadata) error {
	isAztecKind := kind == "aztec_zktls_fund" || kind == "aztec_zktls_claim"
	if meta == nil {
		if isAztecKind {
			return errors.New("aztec zkTLS approval requires aztecZkTlsMetadata")
		}
		return nil
	}
	if !allowedAztecNetworks[meta.Network] || !meta.IsPreviewNetwork {
		return errors.New("aztec zkTLS approval requires preview network")
	}
	if !validSha256Prefixed(meta.ProofCommitment) || !validSha256Prefixed(meta.NullifierHash) {
		return errors.New("aztec zkTLS approval requires sha256-prefixed proofCommitment and nullifierHash")
	}
	if meta.Network == "aztec-testnet" && !meta.TorRouted {
		return errors.New("aztec testnet zkTLS approval requires Tor routing")
	}
	if meta.AztecRecipientShort != nil && len(strings.TrimSpace(*meta.AztecRecipientShort)) > 16 {
		return errors.New("aztecRecipientShort exceeds 16 chars")
	}
	if len(meta.Warnings) > 8 || !nonEmptyBounded(meta.ProtocolBadge, 128) ||
		!nonEmptyBounded(meta.FiatRail, 32) || !nonEmptyBounded(meta.FiatAmountDisplay, 48) ||
		!nonEmptyBounded(meta.ZkTlsScheme, 48) || !nonEmptyBounded(meta.NotaryLabel, 128) {
		return errors.New("invalid aztec zkTLS metadata fields")
	}
	return nil
}

type approvalCreateInput struct {
	ID                   string                      `json:"id"`
	Kind                 string                      `json:"kind"`
	Title                string                      `json:"title"`
	Summary              string                      `json:"summary"`
	AmountMicroUSD       uint64                      `json:"amountMicroUSD"`
	FormattedAmount      string                      `json:"formattedAmount"`
	SourceRail           string                      `json:"sourceRail"`
	DestinationRail      string                      `json:"destinationRail"`
	DestinationAddress   *string                     `json:"destinationAddress,omitempty"`
	Reason               string                      `json:"reason"`
	TTLSeconds           int                         `json:"ttlSeconds,omitempty"`
	PrivacyMetadata      *approvalPrivacyMetadata    `json:"privacyMetadata,omitempty"`
	AztecZkTlsMetadata   *aztecZkTlsApprovalMetadata `json:"aztecZkTlsMetadata,omitempty"`
	SchemaVersion        uint32                      `json:"schemaVersion,omitempty"`
	Stage                string                      `json:"stage,omitempty"`
	ArtifactOrArgsSha256 string                      `json:"artifactOrArgsSha256,omitempty"`
	Currency             string                      `json:"currency,omitempty"`
	PolicyEpoch          uint64                      `json:"policyEpoch,omitempty"`
	PostureHash          string                      `json:"postureHash,omitempty"`
	ApprovingPrincipalID string                      `json:"approvingPrincipalId,omitempty"`
}

type approvalRecord struct {
	ID                   string                      `json:"id"`
	Kind                 string                      `json:"kind"`
	Title                string                      `json:"title"`
	Summary              string                      `json:"summary"`
	AmountMicroUSD       uint64                      `json:"amountMicroUSD"`
	FormattedAmount      string                      `json:"formattedAmount"`
	SourceRail           string                      `json:"sourceRail"`
	DestinationRail      string                      `json:"destinationRail"`
	DestinationAddress   *string                     `json:"destinationAddress"`
	Reason               string                      `json:"reason"`
	DeviceName           string                      `json:"deviceName"`
	Status               string                      `json:"status"`
	CreatedAt            string                      `json:"createdAt"`
	ExpiresAt            string                      `json:"expiresAt"`
	ChallengeNonce       string                      `json:"challengeNonce"`
	PrivacyMetadata      *approvalPrivacyMetadata    `json:"privacyMetadata,omitempty"`
	AztecZkTlsMetadata   *aztecZkTlsApprovalMetadata `json:"aztecZkTlsMetadata,omitempty"`
	SchemaVersion        uint32                      `json:"schemaVersion,omitempty"`
	Stage                string                      `json:"stage,omitempty"`
	ArtifactOrArgsSha256 string                      `json:"artifactOrArgsSha256,omitempty"`
	Currency             string                      `json:"currency,omitempty"`
	PolicyEpoch          uint64                      `json:"policyEpoch,omitempty"`
	PostureHash          string                      `json:"postureHash,omitempty"`
	ApprovingPrincipalID string                      `json:"approvingPrincipalId,omitempty"`
	DecidedAt            *string                     `json:"decidedAt,omitempty"`
	DecidedByDevice      *string                     `json:"decidedByDevice,omitempty"`
	BiometricVerified    bool                        `json:"biometricVerified,omitempty"`
	Signature            *string                     `json:"signature,omitempty"`
	Note                 *string                     `json:"note,omitempty"`
}

type approvalDecisionRequest struct {
	Decision                string  `json:"decision"`
	ChallengeNonce          string  `json:"challengeNonce"`
	BiometricVerified       bool    `json:"biometricVerified"`
	DecidedByDevice         string  `json:"decidedByDevice"`
	Signature               *string `json:"signature,omitempty"`
	SignaturePayloadVersion int     `json:"signaturePayloadVersion,omitempty"`
	ApprovingDeviceID       string  `json:"approvingDeviceId,omitempty"`
	ExpectedPolicyEpoch     *uint64 `json:"expectedPolicyEpoch,omitempty"`
	Note                    *string `json:"note,omitempty"`
}

type approvalDecisionResponse struct {
	ID                string `json:"id"`
	Status            string `json:"status"`
	DecidedAt         string `json:"decidedAt"`
	BiometricVerified bool   `json:"biometricVerified"`
	DeliveryState     string `json:"deliveryState"`
	PolicyEpoch       uint64 `json:"policyEpoch,omitempty"`
}

func (s *server) nowTime() time.Time {
	if s.clock != nil {
		return s.clock().UTC()
	}
	return time.Now().UTC()
}

func validateApprovalTransition(from, to string) error {
	if from != "pending" {
		return fmt.Errorf("invalid approval transition from %q to %q", from, to)
	}
	switch to {
	case "approved", "rejected", "expired", "cancelled":
		return nil
	default:
		return fmt.Errorf("invalid approval target state %q", to)
	}
}

func sweepExpiredApprovalsCopy(list []approvalRecord, now time.Time) ([]approvalRecord, bool) {
	out := slices.Clone(list)
	changed := false
	for i := range out {
		if rec := &out[i]; rec.Status == "pending" {
			if exp, err := time.Parse(time.RFC3339, rec.ExpiresAt); err != nil || !now.Before(exp) {
				if validateApprovalTransition(rec.Status, "expired") == nil {
					rec.Status, changed = "expired", true
				}
			}
		}
	}
	return out, changed
}

func capApprovals(approvals []approvalRecord, limit int) ([]approvalRecord, error) {
	if len(approvals) <= limit {
		return approvals, nil
	}
	excess := len(approvals) - limit
	kept := make([]approvalRecord, 0, len(approvals))
	for _, rec := range approvals {
		if excess > 0 && rec.Status != "pending" {
			excess--
			continue
		}
		kept = append(kept, rec)
	}
	if len(kept) > limit {
		return nil, errors.New("maximum pending approvals reached")
	}
	return kept, nil
}

func (s *server) saveApprovalsLocked(approvals []approvalRecord) error {
	db := s.store.data
	db.Approvals = approvals
	return s.store.save(db)
}

// sweepAndSaveApprovalsLocked never mutates RAM state unless disk persistence succeeds.
func (s *server) sweepAndSaveApprovalsLocked(now time.Time) error {
	nextApprovals, changed := sweepExpiredApprovalsCopy(s.store.data.Approvals, now)
	if !changed {
		return nil
	}
	return s.saveApprovalsLocked(nextApprovals)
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
	if err := validateOptionalPrivacyMetadata(in.Kind, in.PrivacyMetadata); err != nil {
		return nil, err
	}
	if err := validateOptionalAztecZkTlsMetadata(in.Kind, in.AztecZkTlsMetadata); err != nil {
		return nil, err
	}
	if (in.Kind == "aztec_zktls_fund" || in.Kind == "aztec_zktls_claim") &&
		(in.SchemaVersion != 3 || in.PolicyEpoch == 0) {
		return nil, errors.New("aztec zkTLS approval requires ApprovalBindingV3 (schemaVersion 3) and live policyEpoch")
	}
	ttl := in.TTLSeconds
	if ttl == 0 {
		ttl = 300
	}
	if ttl < 30 || ttl > 900 {
		return nil, errors.New("approval TTL must be between 30 and 900 seconds")
	}
	now := s.nowTime()
	db := s.store.data
	approvals, _ := sweepExpiredApprovalsCopy(db.Approvals, now)
	idLower := strings.ToLower(in.ID)
	if findApproval(approvals, idLower) >= 0 {
		return nil, errors.New("approval ID already exists")
	}
	if in.SchemaVersion == 3 {
		if !allowedApprovalStages[in.Stage] {
			return nil, errors.New("ApprovalBindingV3 requires valid stage (claimOrFund, finalPublish, execute, configure)")
		}
		if !strings.HasPrefix(in.ArtifactOrArgsSha256, "sha256:") || len(in.ArtifactOrArgsSha256) != 71 {
			return nil, errors.New("ApprovalBindingV3 requires valid sha256 artifactOrArgsSha256")
		}
		if !strings.HasPrefix(in.PostureHash, "sha256:") || len(in.PostureHash) != 71 {
			return nil, errors.New("ApprovalBindingV3 requires valid Rust JCS postureHash")
		}
	}
	rec := approvalRecord{
		ID: idLower, Kind: in.Kind, Title: strings.TrimSpace(in.Title), Summary: strings.TrimSpace(in.Summary),
		AmountMicroUSD: in.AmountMicroUSD, FormattedAmount: strings.TrimSpace(in.FormattedAmount),
		SourceRail: strings.TrimSpace(in.SourceRail), DestinationRail: strings.TrimSpace(in.DestinationRail),
		DestinationAddress: in.DestinationAddress, Reason: strings.TrimSpace(in.Reason),
		DeviceName: s.desktop, Status: "pending", CreatedAt: now.Format(time.RFC3339),
		ExpiresAt: now.Add(time.Duration(ttl) * time.Second).Format(time.RFC3339), ChallengeNonce: token(),
		PrivacyMetadata: in.PrivacyMetadata, AztecZkTlsMetadata: in.AztecZkTlsMetadata, SchemaVersion: in.SchemaVersion, Stage: in.Stage,
		ArtifactOrArgsSha256: in.ArtifactOrArgsSha256, Currency: strings.TrimSpace(in.Currency),
		PolicyEpoch: in.PolicyEpoch, PostureHash: in.PostureHash, ApprovingPrincipalID: strings.TrimSpace(in.ApprovingPrincipalID),
	}
	if _, err := marshalRedacted(rec, "approval failed redaction check"); err != nil {
		return nil, err
	}
	capped, err := capApprovals(append(approvals, rec), 64)
	if err != nil {
		return nil, err
	}
	if err := s.saveApprovalsLocked(capped); err != nil {
		return nil, err
	}
	return &rec, nil
}

func (s *server) cancelApprovalLocked(id string) error {
	if !uuid.MatchString(id) {
		return errors.New("invalid approval ID")
	}
	now := s.nowTime()
	approvals, _ := sweepExpiredApprovalsCopy(s.store.data.Approvals, now)
	idx := findApproval(approvals, id)
	if idx < 0 {
		return errors.New("approval not found")
	}
	if err := validateApprovalTransition(approvals[idx].Status, "cancelled"); err != nil {
		return errors.New("approval is no longer pending")
	}
	ts := now.Format(time.RFC3339)
	approvals[idx].Status, approvals[idx].DecidedAt = "cancelled", &ts
	return s.saveApprovalsLocked(approvals)
}

func (s *server) serveApprovals(w http.ResponseWriter, r *http.Request, subpath string) {
	if r.Method == "GET" && subpath == "pending" {
		deviceHash, ok := s.requirePairedLocked(w, r)
		if !ok {
			return
		}
		defer s.mu.Unlock()
		_ = s.sweepAndSaveApprovalsLocked(s.nowTime())
		pendingList := []approvalRecord{}
		for _, rec := range s.store.data.Approvals {
			if rec.Status == "pending" {
				pendingList = append(pendingList, rec)
			}
		}
		raw, err := json.Marshal(map[string]any{"approvals": pendingList})
		if err != nil {
			http.Error(w, "could not encode approvals", 500)
			return
		}
		writeSignedJSON(w, 200, deviceHash, raw)
		return
	}

	if r.Method == "GET" && uuid.MatchString(subpath) {
		deviceHash, ok := s.requirePairedLocked(w, r)
		if !ok {
			return
		}
		defer s.mu.Unlock()
		_ = s.sweepAndSaveApprovalsLocked(s.nowTime())
		idx := findApproval(s.store.data.Approvals, subpath)
		if idx < 0 {
			http.Error(w, "approval not found", 404)
			return
		}
		raw, err := json.Marshal(s.store.data.Approvals[idx])
		if err != nil {
			http.Error(w, "could not encode approval", 500)
			return
		}
		writeSignedJSON(w, 200, deviceHash, raw)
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
	req, ok := decodeJSON[approvalDecisionRequest](w, r)
	if !ok {
		return
	}
	var badReq string
	switch {
	case req.Decision != "approved" && req.Decision != "rejected":
		badReq = "decision must be approved or rejected"
	case req.Decision == "approved" && !req.BiometricVerified:
		badReq = "biometric verification required to approve"
	case !validToken(req.ChallengeNonce):
		badReq = "invalid challenge nonce"
	case req.DecidedByDevice != "" && !validName(req.DecidedByDevice):
		badReq = "invalid deciding device name"
	case req.Note != nil && len(*req.Note) > 256:
		badReq = "note too long"
	case req.Signature != nil && len(*req.Signature) > 1024:
		badReq = "signature too long"
	}
	if badReq != "" {
		http.Error(w, badReq, 400)
		return
	}

	dev, ok := s.requirePairedDeviceLocked(w, r)
	if !ok {
		return
	}
	defer s.mu.Unlock()
	now := s.nowTime()
	_ = s.sweepAndSaveApprovalsLocked(now)
	approvals, _ := sweepExpiredApprovalsCopy(s.store.data.Approvals, now)
	idx := findApproval(approvals, parts[0])
	if idx < 0 {
		http.Error(w, "approval not found", 404)
		return
	}
	target := &approvals[idx]
	var denyCode int
	var denyMsg string
	switch {
	case target.Status == "expired":
		denyCode, denyMsg = 410, "approval expired"
	case validateApprovalTransition(target.Status, req.Decision) != nil:
		denyCode, denyMsg = 409, "approval already finalized"
	case subtle.ConstantTimeCompare([]byte(req.ChallengeNonce), []byte(target.ChallengeNonce)) != 1:
		denyCode, denyMsg = 403, "challenge nonce mismatch"
	case target.PolicyEpoch > 0 && ((s.livePolicyEpoch > 0 && s.livePolicyEpoch != target.PolicyEpoch) || (req.ExpectedPolicyEpoch != nil && *req.ExpectedPolicyEpoch != target.PolicyEpoch)):
		if s.livePolicyEpoch > 0 && s.livePolicyEpoch != target.PolicyEpoch {
			ts, note := now.Format(time.RFC3339), "policy_epoch_drift: Mac security posture changed after this approval was requested."
			target.Status, target.DecidedAt, target.Note = "rejected", &ts, &note
			_ = s.saveApprovalsLocked(approvals)
			wakeDesktop()
		}
		denyCode, denyMsg = 409, "policy_epoch_drift"
	case strings.TrimSpace(dev.PublicKey) == "":
		denyCode, denyMsg = 403, "device public key required for approval decisions"
	case req.Signature == nil || strings.TrimSpace(*req.Signature) == "":
		denyCode, denyMsg = 403, "approval signature required"
	case target.SchemaVersion == 3:
		dest := target.DestinationRail
		if target.DestinationAddress != nil && strings.TrimSpace(*target.DestinationAddress) != "" {
			dest = dest + ":" + strings.TrimSpace(*target.DestinationAddress)
		}
		devID := strings.TrimSpace(req.ApprovingDeviceID)
		if devID == "" {
			devID = dev.Name
		}
		currency := target.Currency
		if currency == "" {
			currency = "USD"
		}
		binding := approvalBindingV3{
			ApprovalID:           target.ID,
			ApprovingDeviceID:    devID,
			ApprovingPrincipalID: target.ApprovingPrincipalID,
			ArtifactOrArgsSha256: target.ArtifactOrArgsSha256,
			ChallengeNonce:       target.ChallengeNonce,
			Currency:             currency,
			Destination:          dest,
			ExpiresAtRfc3339:     target.ExpiresAt,
			MaxCostMicroUsd:      target.AmountMicroUSD,
			OperationKind:        target.Kind,
			PolicyEpoch:          target.PolicyEpoch,
			PostureHash:          target.PostureHash,
			SchemaVersion:        3,
			Stage:                target.Stage,
		}
		if !verifyApprovalBindingV3Signature(dev.PublicKey, *req.Signature, binding, req.Decision) {
			denyCode, denyMsg = 403, "invalid ApprovalBindingV3 signature"
		}
	case !verifyApprovalSignature(dev.PublicKey, *req.Signature, target.ID, target.ChallengeNonce, req.Decision):
		denyCode, denyMsg = 403, "invalid approval signature"
	}
	if denyCode != 0 {
		http.Error(w, denyMsg, denyCode)
		return
	}
	decidedAt, deviceName := now.Format(time.RFC3339), req.DecidedByDevice
	if deviceName == "" {
		deviceName = dev.Name
	}
	target.Status, target.DecidedAt, target.DecidedByDevice = req.Decision, &decidedAt, &deviceName
	target.BiometricVerified, target.Signature, target.Note = req.BiometricVerified, req.Signature, req.Note
	if err := s.saveApprovalsLocked(approvals); err != nil {
		http.Error(w, "could not save approval decision", 500)
		return
	}
	wakeDesktop()
	reply(w, 200, approvalDecisionResponse{
		ID:                target.ID,
		Status:            target.Status,
		DecidedAt:         decidedAt,
		BiometricVerified: target.BiometricVerified,
		DeliveryState:     "acknowledged",
		PolicyEpoch:       target.PolicyEpoch,
	})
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
	case !validRFC3339(b.CreatedAt):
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
	if !requireMethod(w, r, "GET") {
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
			"message": "Create an encrypted .cloakvault backup in Cloak Desktop to enable mobile Guardian recovery.",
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
	Ticket                     string                             `json:"ticket"`
	Operation                  string                             `json:"operation"`
	ChatTurn                   *chatTurnRequest                   `json:"chatTurn,omitempty"`
	ControlApps                *controlAppsRequest                `json:"controlApps,omitempty"`
	ControlEarn                *controlEarnRequest                `json:"controlEarn,omitempty"`
	ControlSecurityProfile     *controlSecurityProfileRequest     `json:"controlSecurityProfile,omitempty"`
	ControlTaskmarket          *controlTaskmarketRequest          `json:"controlTaskmarket,omitempty"`
	ControlTaskmarketTaskAction *controlTaskmarketTaskActionRequest `json:"controlTaskmarketTaskAction,omitempty"`
	ControlTaskmarketTasks     *controlTaskmarketTasksRequest     `json:"controlTaskmarketTasks,omitempty"`
	AztecSessionID             string                             `json:"aztecSessionId,omitempty"`
	RawPayload                 json.RawMessage                    `json:"rawPayload,omitempty"`
	YieldDarkbloom             bool                               `json:"yieldDarkbloom,omitempty"`
}

type companionResponse struct {
	Code int    `json:"code"`
	Body []byte `json:"body,omitempty"`
}

func (s *server) cancelStreamsLocked(deviceHash string) {
	for id, st := range s.activeStreams {
		if deviceHash == "" || st.deviceHash == deviceHash {
			st.cancel()
			delete(s.activeStreams, id)
		}
	}
}

func (s *server) cancelActiveStreamsLocked()                  { s.cancelStreamsLocked("") }
func (s *server) cancelDeviceStreamsLocked(deviceHash string) { s.cancelStreamsLocked(deviceHash) }

func (s *server) registerStreamLocked(parent context.Context, deviceHash string) (context.Context, func()) {
	if s.activeStreams == nil {
		s.activeStreams = make(map[uint64]activeStream)
	}
	ctx, cancel := context.WithCancel(parent)
	s.nextStreamID++
	id := s.nextStreamID
	s.activeStreams[id] = activeStream{deviceHash: deviceHash, cancel: cancel}
	return ctx, func() {
		cancel()
		s.mu.Lock()
		delete(s.activeStreams, id)
		s.mu.Unlock()
	}
}

func (s *server) isMeshLocked() bool {
	s.mu.Lock()
	locked := s.meshLocked
	s.mu.Unlock()
	return locked
}

func (s *server) resetCompanionLocked() {
	s.walletCache = nil
	s.walletCacheAt = time.Time{}
	// Never clear s.meshLocked during unpair/disconnect; only explicit local
	// desktop "mesh-unlock" may lift an active emergency lockdown.
	s.cancelActiveStreamsLocked()
	s.companion.reset(companionResponse{Code: 403})
}

func (s *server) dispatchCompanionLocked(
	w http.ResponseWriter, r *http.Request, timeout time.Duration, timeoutCode int, timeoutMsg string, req companionRequest,
) (companionResponse, bool) {
	req.Ticket = token()
	return dispatchCallLocked(s, &s.companion, w, r, 4, timeout, timeoutCode, timeoutMsg, "companion session changed", req.Ticket, req)
}

func writeValidatedJSON(w http.ResponseWriter, deviceHash string, body []byte, errMsg string, validate func([]byte) ([]byte, error)) {
	clean, err := validate(body)
	if err != nil {
		http.Error(w, errMsg, 500)
		return
	}
	writeSignedJSON(w, 200, deviceHash, clean)
}

func writeCompanionErr(w http.ResponseWriter, deviceHash string, res companionResponse, passBody, checkLeak bool) {
	if passBody && len(res.Body) > 0 && res.Code >= 400 && res.Code < 600 && (!checkLeak || !containsForbiddenLeak(string(res.Body))) {
		writeSignedJSON(w, res.Code, deviceHash, res.Body)
		return
	}
	http.Error(w, http.StatusText(res.Code), res.Code)
}

func (s *server) serveWalletsSummary(w http.ResponseWriter, r *http.Request) {
	if !requireMethod(w, r, "GET") {
		return
	}
	deviceHash, ok := s.requirePairedLocked(w, r)
	if !ok {
		return
	}
	if len(s.walletCache) > 0 {
		if !s.walletCacheAt.IsZero() && s.nowTime().Sub(s.walletCacheAt) < walletCacheTTL {
			cached := append([]byte(nil), s.walletCache...)
			s.mu.Unlock()
			writeSignedJSON(w, 200, deviceHash, cached)
			return
		}
		s.walletCache = nil
		s.walletCacheAt = time.Time{}
	}
	res, ok := s.dispatchCompanionLocked(w, r, 8*time.Second, 503, "Cloak is unavailable", companionRequest{Operation: "wallets-summary"})
	if !ok {
		return
	}
	if res.Code != 200 {
		writeCompanionErr(w, "", res, false, false)
		return
	}
	var summary walletSummary
	if decodeStrictBytes(res.Body, &summary) != nil {
		http.Error(w, "wallet summary invalid", 500)
		return
	}
	writeValidatedJSON(w, deviceHash, nil, "wallet summary failed redaction", func([]byte) ([]byte, error) {
		return validateWalletSummary(&summary)
	})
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
	case req.Model != nil && (len(*req.Model) > 128 || strings.ContainsAny(*req.Model, "\r\n") || containsForbiddenLeak(*req.Model)):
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

func parseValidatedChatTurnResponse(body []byte, expectedTurnID string) (*chatTurnResponse, error) {
	var resp chatTurnResponse
	if err := decodeStrictBytes(body, &resp); err != nil {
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
	return &resp, nil
}

func validateChatTurnResponse(body []byte, expectedTurnID string) ([]byte, error) {
	resp, err := parseValidatedChatTurnResponse(body, expectedTurnID)
	if err != nil {
		return nil, err
	}
	return json.Marshal(resp)
}

func (s *server) prepareChatRequest(w http.ResponseWriter, r *http.Request, allowDefaultTurnID bool) (chatTurnRequest, string, context.Context, func(), DarkbloomYieldCallback, bool) {
	if !requireMethod(w, r, "POST") {
		return chatTurnRequest{}, "", nil, nil, nil, false
	}
	req, ok := decodeJSON[chatTurnRequest](w, r)
	if !ok {
		return chatTurnRequest{}, "", nil, nil, nil, false
	}
	if allowDefaultTurnID && req.TurnID == "" {
		req.TurnID = randomUUIDv4()
	}
	if err := validateChatTurnRequest(req); err != nil {
		http.Error(w, err.Error(), 400)
		return chatTurnRequest{}, "", nil, nil, nil, false
	}
	deviceHash, ok := s.requireUnlockedPairedLocked(w, r)
	if !ok {
		return chatTurnRequest{}, "", nil, nil, nil, false
	}
	for _, fid := range req.SharedFolderIDs {
		if !slices.Contains(s.store.data.ScreenshotFolders, fid) {
			s.mu.Unlock()
			http.Error(w, "folder unavailable", 403)
			return chatTurnRequest{}, "", nil, nil, nil, false
		}
	}
	turnCtx, endStream := s.registerStreamLocked(r.Context(), deviceHash)
	yieldFn := s.YieldDarkbloomForMeshTurn
	s.mu.Unlock()
	return *req, deviceHash, turnCtx, endStream, yieldFn, true
}

func (s *server) serveChatTurn(w http.ResponseWriter, r *http.Request) {
	req, _, turnCtx, endStream, yieldFn, ok := s.prepareChatRequest(w, r, false)
	if !ok {
		return
	}
	defer endStream()

	yielded, releaseDarkbloom := yieldDarkbloomHeader(w, turnCtx, yieldFn, "chat-turn")
	defer releaseDarkbloom()

	if _, ok := s.requireUnlockedPairedLocked(w, r); !ok {
		return
	}
	res, ok := s.dispatchCompanionLocked(w, r.WithContext(turnCtx), 75*time.Second, 504, "Cloak local model timed out",
		companionRequest{Operation: "chat-turn", ChatTurn: &req, YieldDarkbloom: yielded})
	if !ok {
		return
	}
	if res.Code != 200 {
		writeCompanionErr(w, "", res, true, false)
		return
	}
	writeValidatedJSON(w, "", res.Body, "local model reply invalid", func(b []byte) ([]byte, error) {
		return validateChatTurnResponse(b, req.TurnID)
	})
}

// --- Remote Desktop Control & Idle Earn (Cloak Incognito Pause, Darkbloom/Antseed, Emergency Lock) ---

var (
	allowedDesktopPlatforms    = map[string]bool{"macos": true, "windows": true, "linux": true, "unknown": true}
	allowedEarnProviders       = map[string]bool{"darkbloom": true, "antseed": true, "taskmarket": true}
	allowedEarnActions         = map[string]bool{"start": true, "stop": true}
	allowedEarnStatuses        = map[string]bool{
		"serving": true, "starting": true, "stopping": true, "stopped": true,
		"paused_qos": true, "not_set_up": true, "coming_soon": true, "unavailable": true, "error": true,
	}
	allowedTaskmarketStatuses  = map[string]bool{
		"running": true, "starting": true, "stopping": true, "stopped": true,
		"paused_qos": true, "not_set_up": true, "coming_soon": true, "unavailable": true, "error": true,
	}
	allowedTaskmarketTaskStats = map[string]bool{
		"offered": true, "queued": true, "running": true, "verifying": true,
		"completed": true, "paid": true, "failed": true, "cancelled": true, "expired": true,
	}
	allowedTaskmarketActions     = map[string]bool{"": true, "start": true, "stop": true, "pause": true, "resume": true, "configure": true}
	allowedTaskmarketTaskActions = map[string]bool{"accept": true, "decline": true, "cancel": true}
	txHashRegex                  = regexp.MustCompile(`^0x[0-9a-fA-F]{64}$`)
	txHashFieldRegex             = regexp.MustCompile(`"txHash":"0x[0-9a-fA-F]{64}"`)
)

type earnProviderStatus struct {
	ID                 string  `json:"id"`
	Name               string  `json:"name"`
	Status             string  `json:"status"`
	CanControl         bool    `json:"canControl"`
	ActiveModel        *string `json:"activeModel,omitempty"`
	PausedByQoS        bool    `json:"pausedByQoS"`
	RequestsServed     int     `json:"requestsServed"`
	EarnedMicroUSD     *uint64 `json:"earnedMicroUSD,omitempty"`
	FormattedEarnedUSD *string `json:"formattedEarnedUSD,omitempty"`
	Settlement         string  `json:"settlement"`
	Detail             string  `json:"detail"`
}

type earnStatus struct {
	Providers []earnProviderStatus `json:"providers"`
}

type taskmarketTask struct {
	ID                 string   `json:"id"`
	Title              string   `json:"title"`
	Requester          *string  `json:"requester,omitempty"`
	Status             string   `json:"status"`
	RewardMicroUSD     uint64   `json:"rewardMicroUSD"`
	FormattedRewardUSD string   `json:"formattedRewardUSD"`
	Progress           *float64 `json:"progress"`
	CanCancel          bool     `json:"canCancel"`
	CanAccept          bool     `json:"canAccept"`
	CreatedAt          string   `json:"createdAt"`
	ExpiresAt          *string  `json:"expiresAt"`
	TxHash             *string  `json:"txHash"`
	Detail             string   `json:"detail"`
	PendingApprovalID  *string  `json:"pendingApprovalId,omitempty"`
	OpKind             *string  `json:"opKind,omitempty"`
}

type taskmarketStatus struct {
	Status                string           `json:"status"`
	CanControl            bool             `json:"canControl"`
	WorkerEnabled         bool             `json:"workerEnabled"`
	AutoAccept            bool             `json:"autoAccept"`
	PausedByQoS           bool             `json:"pausedByQoS"`
	ActiveTaskCount       int              `json:"activeTaskCount"`
	QueuedTaskCount       int              `json:"queuedTaskCount"`
	CompletedTaskCount    int              `json:"completedTaskCount"`
	TotalEarnedMicroUSD   uint64           `json:"totalEarnedMicroUSD"`
	FormattedEarnedUSD    string           `json:"formattedEarnedUSD"`
	PendingEscrowMicroUSD uint64           `json:"pendingEscrowMicroUSD"`
	FormattedPendingUSD   string           `json:"formattedPendingUSD"`
	Settlement            string           `json:"settlement"`
	ActiveModel           *string          `json:"activeModel,omitempty"`
	Detail                string           `json:"detail"`
	ActiveTasks           []taskmarketTask `json:"activeTasks"`
}

type taskmarketTasksPage struct {
	Tasks      []taskmarketTask `json:"tasks"`
	NextCursor *string          `json:"nextCursor"`
}

type remoteControlStatus struct {
	Version           int               `json:"version"`
	Platform          string            `json:"platform"`
	DeviceName        string            `json:"deviceName"`
	SecurityProfile   string            `json:"securityProfile"`
	AppsPaused        bool              `json:"appsPaused"`
	ConnectedAppCount int               `json:"connectedAppCount"`
	Earn              earnStatus        `json:"earn"`
	Taskmarket        *taskmarketStatus `json:"taskmarket,omitempty"`
	Capabilities      []string          `json:"capabilities,omitempty"`
	UpdatedAt         string            `json:"updatedAt"`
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

type controlTaskmarketRequest struct {
	Action     string `json:"action,omitempty"`
	AutoAccept *bool  `json:"autoAccept,omitempty"`
}

type controlTaskmarketTaskActionRequest struct {
	TaskID string `json:"taskId,omitempty"`
	Action string `json:"action"`
}

type controlTaskmarketTasksRequest struct {
	Limit  int    `json:"limit"`
	Cursor string `json:"cursor,omitempty"`
}

func validTaskmarketID(raw string) bool {
	if raw == "" || len(raw) > 128 || strings.Contains(raw, "..") {
		return false
	}
	return !strings.ContainsAny(raw, `/\?#.`+" \t\r\n")
}

func validRFC3339(s string) bool { _, err := time.Parse(time.RFC3339, s); return err == nil }

func validateTaskmarketTask(t *taskmarketTask) error {
	switch {
	case !validTaskmarketID(t.ID) || !nonEmptyBounded(t.Title, 120) || !allowedTaskmarketTaskStats[t.Status]:
		return errors.New("invalid taskmarket task header")
	case (t.Requester != nil && len(*t.Requester) > 60) || !nonEmptyBounded(t.FormattedRewardUSD, 32) || len(t.Detail) > 240:
		return errors.New("invalid task metadata")
	case (t.Progress != nil && (*t.Progress < 0 || *t.Progress > 1)) || !validRFC3339(t.CreatedAt) || (t.ExpiresAt != nil && !validRFC3339(*t.ExpiresAt)):
		return errors.New("invalid task progress or timestamps")
	case (t.TxHash != nil && !txHashRegex.MatchString(*t.TxHash)) || (t.PendingApprovalID != nil && !uuid.MatchString(*t.PendingApprovalID)) || (t.OpKind != nil && len(*t.OpKind) > 64):
		return errors.New("invalid task hash, approval id, or opKind")
	}
	return nil
}

func validateTaskmarketStatus(tm *taskmarketStatus) error {
	if tm == nil {
		return nil
	}
	switch {
	case !allowedTaskmarketStatuses[tm.Status] || tm.ActiveTaskCount < 0 || tm.QueuedTaskCount < 0 || tm.CompletedTaskCount < 0:
		return errors.New("invalid taskmarket status or counts")
	case !nonEmptyBounded(tm.FormattedEarnedUSD, 32) || !nonEmptyBounded(tm.FormattedPendingUSD, 32) || !nonEmptyBounded(tm.Settlement, 128) || len(tm.Detail) > 240:
		return errors.New("invalid taskmarket summary fields")
	case (tm.ActiveModel != nil && len(*tm.ActiveModel) > 128) || len(tm.ActiveTasks) > 10:
		return errors.New("invalid taskmarket model or activeTasks cap")
	}
	if tm.ActiveTasks == nil {
		tm.ActiveTasks = []taskmarketTask{}
	}
	for i := range tm.ActiveTasks {
		if err := validateTaskmarketTask(&tm.ActiveTasks[i]); err != nil {
			return err
		}
	}
	return nil
}

func validateTaskmarketTasksPage(body []byte) ([]byte, error) {
	var page taskmarketTasksPage
	if err := decodeStrictBytes(body, &page); err != nil {
		return nil, err
	}
	if page.Tasks == nil {
		page.Tasks = []taskmarketTask{}
	}
	if len(page.Tasks) > 100 || (page.NextCursor != nil && len(*page.NextCursor) > 128) {
		return nil, errors.New("invalid taskmarket tasks page")
	}
	for i := range page.Tasks {
		if err := validateTaskmarketTask(&page.Tasks[i]); err != nil {
			return nil, err
		}
	}
	return marshalRedactedChecked(page, "taskmarket tasks failed redaction check", true)
}

func validateControlStatus(body []byte) ([]byte, error) {
	var st remoteControlStatus
	if err := decodeStrictBytes(body, &st); err != nil {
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
	case !validRFC3339(st.UpdatedAt):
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
	if err := validateTaskmarketStatus(st.Taskmarket); err != nil {
		return nil, err
	}
	if len(st.Capabilities) > 32 {
		return nil, errors.New("too many control status capabilities")
	}
	return marshalRedactedChecked(st, "control status failed redaction check", true)
}

func (s *server) serveAztecHandoffs(w http.ResponseWriter, r *http.Request, subpath string) {
	if !s.requirePaired(w, r) {
		return
	}
	s.mu.Lock()
	locked := s.meshLocked
	s.mu.Unlock()
	if locked {
		writeMeshLockedError(w)
		return
	}
	const maxProofBytes = 256 << 10
	var req companionRequest
	switch {
	case r.Method == "GET" && subpath == "handoffs":
		req.Operation = "aztec-handoffs-list"
	case r.Method == "POST" && subpath == "handoffs":
		raw, err := io.ReadAll(http.MaxBytesReader(w, r.Body, 16<<10))
		if err != nil {
			var maxErr *http.MaxBytesError
			if errors.As(err, &maxErr) {
				http.Error(w, "aztec handoff request exceeds 16 KiB limit", 413)
				return
			}
			http.Error(w, "invalid aztec handoff request", 400)
			return
		}
		if !json.Valid(raw) {
			http.Error(w, "invalid aztec handoff request", 400)
			return
		}
		req.Operation, req.RawPayload = "aztec-handoff-create", json.RawMessage(raw)
	case r.Method == "GET" && strings.HasPrefix(subpath, "handoffs/"):
		sid := strings.TrimPrefix(subpath, "handoffs/")
		if !uuid.MatchString(sid) {
			http.NotFound(w, r)
			return
		}
		req.Operation, req.AztecSessionID = "aztec-handoff-get", strings.ToLower(sid)
	case r.Method == "POST" && strings.HasPrefix(subpath, "handoffs/") && strings.HasSuffix(subpath, "/proof"):
		sid := strings.TrimSuffix(strings.TrimPrefix(subpath, "handoffs/"), "/proof")
		if !uuid.MatchString(sid) {
			http.NotFound(w, r)
			return
		}
		raw, err := io.ReadAll(http.MaxBytesReader(w, r.Body, maxProofBytes))
		if err != nil {
			var maxErr *http.MaxBytesError
			if errors.As(err, &maxErr) {
				http.Error(w, "proof payload exceeds 256 KiB limit", 413)
				return
			}
			http.Error(w, "invalid aztec proof payload", 400)
			return
		}
		if !json.Valid(raw) {
			http.Error(w, "invalid aztec proof payload", 400)
			return
		}
		req.Operation, req.AztecSessionID, req.RawPayload = "aztec-handoff-proof", strings.ToLower(sid), json.RawMessage(raw)
	default:
		http.NotFound(w, r)
		return
	}

	deviceHash, ok := s.requireUnlockedPairedLocked(w, r)
	if !ok {
		return
	}
	res, ok := s.dispatchCompanionLocked(w, r, 10*time.Second, 503, "Cloak Desktop is unavailable", req)
	if !ok {
		return
	}
	if res.Code < 200 || res.Code >= 300 {
		writeCompanionErr(w, deviceHash, res, true, true)
		return
	}
	if !json.Valid(res.Body) || len(res.Body) > maxBody ||
		containsForbiddenLeak(txHashFieldRegex.ReplaceAllString(string(res.Body), `"txHash":"<tx>"`)) {
		http.Error(w, "aztec handoff response failed redaction check", 500)
		return
	}
	writeSignedJSON(w, res.Code, deviceHash, res.Body)
}

func (s *server) serveControl(w http.ResponseWriter, r *http.Request, subpath string) {
	if !s.requirePaired(w, r) {
		return
	}
	var reqPayload companionRequest
	emergencyLock := false

	switch {
	case r.Method == "GET" && subpath == "status":
		reqPayload.Operation = "control-status"
	case r.Method == "POST" && subpath == "apps":
		body, ok := decodeJSON[controlAppsRequest](w, r)
		if !ok {
			return
		}
		reqPayload.Operation, reqPayload.ControlApps = "control-apps", body
	case r.Method == "POST" && subpath == "earn":
		body, ok := decodeJSON[controlEarnRequest](w, r)
		if !ok {
			return
		}
		body.Provider, body.Action = normLower(body.Provider), normLower(body.Action)
		if !allowedEarnProviders[body.Provider] || !allowedEarnActions[body.Action] {
			http.Error(w, "invalid earn control request", 400)
			return
		}
		reqPayload.Operation, reqPayload.ControlEarn = "control-earn", body
	case r.Method == "POST" && subpath == "taskmarket":
		body, ok := decodeJSON[controlTaskmarketRequest](w, r)
		if !ok {
			return
		}
		body.Action = normLower(body.Action)
		if !allowedTaskmarketActions[body.Action] || (body.Action == "" && body.AutoAccept == nil) {
			http.Error(w, "invalid taskmarket control request", 400)
			return
		}
		reqPayload.Operation, reqPayload.ControlTaskmarket = "control-taskmarket", body
	case r.Method == "POST" && strings.HasPrefix(subpath, "taskmarket/tasks/") && strings.HasSuffix(subpath, "/action"):
		taskID := strings.TrimSuffix(strings.TrimPrefix(subpath, "taskmarket/tasks/"), "/action")
		if !validTaskmarketID(taskID) {
			http.Error(w, "invalid task id", 400)
			return
		}
		body, ok := decodeJSON[controlTaskmarketTaskActionRequest](w, r)
		if !ok {
			return
		}
		body.Action = normLower(body.Action)
		if !allowedTaskmarketTaskActions[body.Action] {
			http.Error(w, "invalid taskmarket task action", 400)
			return
		}
		body.TaskID = taskID
		reqPayload.Operation, reqPayload.ControlTaskmarketTaskAction = "control-taskmarket-task-action", body
	case r.Method == "GET" && subpath == "taskmarket/tasks":
		limit := 25
		if rawLim := strings.TrimSpace(r.URL.Query().Get("limit")); rawLim != "" {
			var parsed int
			if _, err := fmt.Sscanf(rawLim, "%d", &parsed); err != nil || parsed < 1 || parsed > 100 {
				http.Error(w, "invalid limit", 400)
				return
			}
			limit = parsed
		}
		cursor := strings.TrimSpace(r.URL.Query().Get("cursor"))
		if len(cursor) > 128 || strings.ContainsAny(cursor, `/\?#`+" \t\r\n") {
			http.Error(w, "invalid cursor", 400)
			return
		}
		reqPayload.Operation = "control-taskmarket-tasks"
		reqPayload.ControlTaskmarketTasks = &controlTaskmarketTasksRequest{Limit: limit, Cursor: cursor}
	case r.Method == "POST" && subpath == "security-profile":
		body, ok := decodeJSON[controlSecurityProfileRequest](w, r)
		if !ok {
			return
		}
		if body.SecurityProfile != "localOnly" {
			reply(w, 403, map[string]string{
				"error":   "security_profile_escalation_blocked",
				"message": "Remote mobile control can only lock Cloak Desktop to Local only.",
			})
			return
		}
		emergencyLock = true
		reqPayload.Operation, reqPayload.ControlSecurityProfile = "control-security-profile", body
	default:
		http.NotFound(w, r)
		return
	}

	deviceHash, ok := s.requirePairedLocked(w, r)
	if !ok {
		return
	}
	if emergencyLock {
		s.meshLocked, s.inviteHash, s.pending = true, "", nil
		s.cancelActiveStreamsLocked()
	} else if s.meshLocked && isLockdownBlockedControl(reqPayload) {
		s.mu.Unlock()
		writeMeshLockedError(w)
		return
	}
	res, ok := s.dispatchCompanionLocked(w, r, 10*time.Second, 503, "Cloak Desktop is unavailable", reqPayload)
	if !ok {
		return
	}
	if res.Code != 200 {
		writeCompanionErr(w, deviceHash, res, true, true)
		return
	}
	if reqPayload.Operation == "control-taskmarket-tasks" {
		writeValidatedJSON(w, deviceHash, res.Body, "taskmarket tasks invalid", validateTaskmarketTasksPage)
		return
	}
	clean, err := validateControlStatus(res.Body)
	if err != nil {
		http.Error(w, "control status invalid", 500)
		return
	}
	if reqPayload.Operation == "control-security-profile" {
		var st remoteControlStatus
		if json.Unmarshal(clean, &st) != nil || st.SecurityProfile != "localOnly" {
			http.Error(w, "desktop did not confirm localOnly emergency lock", 502)
			return
		}
	}
	writeSignedJSON(w, 200, deviceHash, clean)
}

// --- Cloak Mesh: Streaming Inference, Model Discovery, Embeddings, Decisions & Tailscale Persistence ---

type ChatStreamMeta struct {
	Route            string   `json:"route"`
	Model            string   `json:"model"`
	SecurityProfile  string   `json:"securityProfile,omitempty"`
	UsedFolderIDs    []string `json:"usedFolderIDs,omitempty"`
	DarkbloomYielded bool     `json:"darkbloomYielded"`
}

type (
	ChatStreamCallback     func(ctx context.Context, req *chatTurnRequest, emit func(delta string) error) (*ChatStreamMeta, error)
	ModelsCallback         func(ctx context.Context) ([]meshModelInfo, error)
	ModelBridgeCallback    func(ctx context.Context, operation string, body []byte) (int, []byte, error)
	DarkbloomYieldCallback func(ctx context.Context, operation string) (yielded bool, release func())
	TailscaleProbe         func(ctx context.Context) (origin string, bindIP string, err error)
)

type chatStreamMetaEvent struct {
	Route            string `json:"route"`
	Model            string `json:"model"`
	DarkbloomYielded bool   `json:"darkbloomYielded"`
}

type chatStreamDoneEvent struct {
	Reply         string   `json:"reply"`
	Route         string   `json:"route"`
	Model         string   `json:"model"`
	UsedFolderIDs []string `json:"usedFolderIDs"`
	LatencyMs     int64    `json:"latencyMs"`
	Signature     string   `json:"signature,omitempty"`
}

type meshModelInfo struct {
	ID           string   `json:"id"`
	Name         string   `json:"name"`
	Family       string   `json:"family"`
	SizeBytes    int64    `json:"sizeBytes"`
	Loaded       bool     `json:"loaded"`
	Pinned       bool     `json:"pinned"`
	Capabilities []string `json:"capabilities"`
	Quant        string   `json:"quant"`
}

type meshModelsResponse struct {
	Models []meshModelInfo `json:"models"`
}

func writeMeshLockedError(w http.ResponseWriter) {
	reply(w, 403, map[string]string{"error": "emergency_local_lock_active", "message": "Cloak Desktop is locked to Local only."})
}

func isLockdownBlockedControl(req companionRequest) bool {
	return (req.ControlApps != nil && !req.ControlApps.Paused) ||
		(req.ControlEarn != nil && req.ControlEarn.Action == "start") ||
		(req.ControlTaskmarket != nil && (req.ControlTaskmarket.Action == "start" || req.ControlTaskmarket.Action == "resume"))
}

func yieldDarkbloomHeader(w http.ResponseWriter, ctx context.Context, fn DarkbloomYieldCallback, op string) (bool, func()) {
	if fn == nil {
		return false, func() {}
	}
	yielded, release := fn(ctx, op)
	if release == nil {
		release = func() {}
	}
	if yielded {
		w.Header().Set("X-Cloak-Darkbloom-Yielded", "true")
	}
	return yielded, release
}

func randomUUIDv4() string {
	var b [16]byte
	_, _ = crand.Read(b[:])
	b[6], b[8] = (b[6]&0x0f)|0x40, (b[8]&0x3f)|0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:16])
}

func writeSSE(w http.ResponseWriter, flusher http.Flusher, event string, payload any) error {
	b, err := json.Marshal(payload)
	if err != nil {
		return err
	}
	if _, err := fmt.Fprintf(w, "event: %s\ndata: %s\n\n", event, b); err != nil {
		return err
	}
	if flusher != nil {
		flusher.Flush()
	}
	return nil
}

func writeSSEErr(w http.ResponseWriter, flusher http.Flusher, msg string) {
	if msg == "" || len(msg) > 256 || containsForbiddenLeak(msg) {
		msg = "local inference error"
	}
	_ = writeSSE(w, flusher, "error", map[string]string{"error": msg})
}

func (s *server) emitCancelOrErr(w http.ResponseWriter, flusher http.Flusher, ctx context.Context, err error) {
	if ctx.Err() != nil {
		if s.isMeshLocked() {
			writeSSEErr(w, flusher, "emergency local lock active")
		}
		return
	}
	if err != nil {
		writeSSEErr(w, flusher, strings.TrimSpace(err.Error()))
	}
}

type streamDeltaEmitter struct {
	w         http.ResponseWriter
	flusher   http.Flusher
	endStream func()
	replyBuf  *strings.Builder
	leaked    bool
}

func (e *streamDeltaEmitter) emit(delta string) error {
	if delta == "" {
		return nil
	}
	if streamDeltaContainsLeak(e.replyBuf.String(), delta) {
		e.leaked = true
		e.endStream()
		return errStreamLeakBlocked
	}
	e.replyBuf.WriteString(delta)
	return writeSSE(e.w, e.flusher, "delta", map[string]string{"text": delta})
}

func (s *server) enqueueCompanionCall(limit int, req companionRequest, streamBuf int) (*pendingCall[companionRequest, companionResponse], string, func(), bool) {
	s.mu.Lock()
	call, epoch, ok := s.companion.enqueueLocked(limit, req.Ticket, req, streamBuf)
	s.mu.Unlock()
	if !ok {
		return nil, "", nil, false
	}
	return call, epoch, func() {
		s.mu.Lock()
		s.companion.removeLocked(call)
		s.mu.Unlock()
	}, true
}

func (s *server) companionEpochCurrent(epoch string) bool {
	s.mu.Lock()
	current := s.companion.epoch == epoch
	s.mu.Unlock()
	return current
}

func (s *server) dispatchBrokerCtx(ctx context.Context, limit int, timeout time.Duration, req companionRequest) (companionResponse, error) {
	call, epoch, cleanup, ok := s.enqueueCompanionCall(limit, req, 0)
	if !ok {
		return companionResponse{Code: 429}, errors.New("desktop host is busy")
	}
	defer cleanup()
	timer := time.NewTimer(timeout)
	defer timer.Stop()
	select {
	case res := <-call.done:
		if !s.companionEpochCurrent(epoch) {
			return companionResponse{Code: 403}, errors.New("companion session changed")
		}
		return res, nil
	case <-ctx.Done():
		return companionResponse{}, ctx.Err()
	case <-timer.C:
		return companionResponse{Code: 504}, errors.New("Cloak Desktop timed out")
	}
}

func (s *server) serveChatStream(w http.ResponseWriter, r *http.Request) {
	if !requireMethod(w, r, "POST") || !s.requirePaired(w, r) {
		return
	}
	req, deviceHash, turnCtx, endStream, yieldFn, ok := s.prepareChatRequest(w, r, true)
	if !ok {
		return
	}
	defer endStream()
	s.mu.Lock()
	cb := s.ChatStreamCallback
	s.mu.Unlock()

	yielded, releaseDarkbloom := yieldDarkbloomHeader(w, turnCtx, yieldFn, "chat-stream")
	defer releaseDarkbloom()

	_ = http.NewResponseController(w).SetWriteDeadline(time.Time{})
	w.Header().Set("Content-Type", "text/event-stream")
	w.Header().Set("Cache-Control", "no-cache")
	w.Header().Set("X-Accel-Buffering", "no")
	w.WriteHeader(200)
	flusher, _ := w.(http.Flusher)

	start, route, model := s.nowTime(), desktopLocalRoute(), "local"
	if req.Model != nil && strings.TrimSpace(*req.Model) != "" {
		model = strings.TrimSpace(*req.Model)
	}
	if writeSSE(w, flusher, "meta", chatStreamMetaEvent{Route: route, Model: model, DarkbloomYielded: yielded}) != nil {
		return
	}
	var replyBuf strings.Builder
	emitter := &streamDeltaEmitter{w: w, flusher: flusher, endStream: endStream, replyBuf: &replyBuf}
	usedFolders := append([]string{}, req.SharedFolderIDs...)

	if cb != nil {
		meta, err := cb(turnCtx, &req, func(delta string) error {
			if err := turnCtx.Err(); err != nil {
				return err
			}
			return emitter.emit(delta)
		})
		if emitter.leaked {
			writeSSEErr(w, flusher, errStreamLeakBlocked.Error())
			return
		}
		if err != nil {
			s.emitCancelOrErr(w, flusher, turnCtx, err)
			return
		}
		if meta != nil {
			var metaErr string
			switch {
			case meta.Route != "" && !allowedLocalChatRoutes[meta.Route]:
				metaErr = "chat stream must execute on local route"
			case meta.SecurityProfile != "" && !allowedSecurityProfiles[meta.SecurityProfile]:
				metaErr = "invalid security profile"
			case meta.Model != "" && containsForbiddenLeak(meta.Model):
				metaErr = errStreamLeakBlocked.Error()
			}
			if metaErr != "" {
				writeSSEErr(w, flusher, metaErr)
				return
			}
			if meta.Route != "" {
				route = meta.Route
			}
			if meta.Model != "" {
				model = meta.Model
			}
			if meta.UsedFolderIDs != nil {
				usedFolders = append([]string{}, meta.UsedFolderIDs...)
			}
		}
	} else {
		streamedRoute, streamedModel, ok := s.serveBrokerChatStream(emitter, turnCtx, &req, yielded)
		if !ok {
			return
		}
		route, model = streamedRoute, streamedModel
	}

	if turnCtx.Err() != nil {
		s.emitCancelOrErr(w, flusher, turnCtx, nil)
		return
	}
	for _, f := range usedFolders {
		if strings.ContainsAny(f, `/\`) || strings.Contains(f, "..") || containsForbiddenLeak(f) {
			writeSSEErr(w, flusher, errStreamLeakBlocked.Error())
			return
		}
	}
	done := chatStreamDoneEvent{
		Reply: replyBuf.String(), Route: route, Model: model,
		UsedFolderIDs: usedFolders, LatencyMs: max(s.nowTime().Sub(start).Milliseconds(), 0),
	}
	unsigned, err := marshalRedacted(done, errStreamLeakBlocked.Error())
	if err != nil {
		writeSSEErr(w, flusher, errStreamLeakBlocked.Error())
		return
	}
	done.Signature = companionSignatureHex(deviceHash, unsigned)
	_ = writeSSE(w, flusher, "done", done)
}

func (s *server) serveBrokerChatStream(
	emitter *streamDeltaEmitter, turnCtx context.Context, req *chatTurnRequest, yielded bool,
) (string, string, bool) {
	fail := func(msg string) (string, string, bool) {
		writeSSEErr(emitter.w, emitter.flusher, msg)
		return "", "", false
	}
	emitChunk := func(delta string) bool {
		err := emitter.emit(delta)
		if errors.Is(err, errStreamLeakBlocked) {
			writeSSEErr(emitter.w, emitter.flusher, errStreamLeakBlocked.Error())
		}
		return err == nil
	}

	ticket := token()
	call, epoch, cleanup, ok := s.enqueueCompanionCall(4, companionRequest{
		Ticket: ticket, Operation: "chat-stream", ChatTurn: req, YieldDarkbloom: yielded,
	}, 256)
	if !ok {
		return fail("desktop host is busy")
	}
	defer cleanup()

	const idleTimeout = 75 * time.Second
	idleTimer := time.NewTimer(idleTimeout)
	defer idleTimer.Stop()
	maxTimer := time.NewTimer(10 * time.Minute)
	defer maxTimer.Stop()

	for {
		select {
		case delta := <-call.chunks:
			if !idleTimer.Stop() {
				select {
				case <-idleTimer.C:
				default:
				}
			}
			idleTimer.Reset(idleTimeout)
			if !emitChunk(delta) {
				return "", "", false
			}
		case res := <-call.done:
			for len(call.chunks) > 0 {
				if !emitChunk(<-call.chunks) {
					return "", "", false
				}
			}
			if !s.companionEpochCurrent(epoch) {
				return fail("companion session changed")
			}
			if res.Code != 200 {
				return fail(fmt.Sprintf("local model returned %d", res.Code))
			}
			resp, err := parseValidatedChatTurnResponse(res.Body, req.TurnID)
			if err != nil {
				return fail("local model reply invalid")
			}
			if containsForbiddenLeak(resp.Answer) {
				return fail(errStreamLeakBlocked.Error())
			}
			// Reconcile streamed chunks against the final answer before marking done:
			// repair any missing suffix (including an empty stream) in 64-rune slices,
			// and fail closed if streamed text diverges from the final answer.
			streamed := emitter.replyBuf.String()
			if !strings.HasPrefix(resp.Answer, streamed) {
				return fail("incomplete companion reply stream")
			}
			if tail := resp.Answer[len(streamed):]; tail != "" {
				for runes, i := []rune(tail), 0; i < len(runes); i += 64 {
					if turnCtx.Err() != nil {
						s.emitCancelOrErr(emitter.w, emitter.flusher, turnCtx, nil)
						return "", "", false
					}
					if !emitChunk(string(runes[i:min(i+64, len(runes))])) {
						return "", "", false
					}
				}
			}
			return resp.Route, resp.Model, true
		case <-turnCtx.Done():
			s.emitCancelOrErr(emitter.w, emitter.flusher, turnCtx, turnCtx.Err())
			return "", "", false
		case <-idleTimer.C:
			return fail("Cloak Desktop timed out")
		case <-maxTimer.C:
			return fail("Cloak Desktop timed out")
		}
	}
}

func validLoopbackDoorURL(raw string) string {
	u, ok := parseBareOrigin(trimSlash(raw), 256)
	if !ok || (u.Scheme != "http" && u.Scheme != "https") {
		return ""
	}
	if h := strings.ToLower(u.Hostname()); h != "127.0.0.1" && h != "localhost" && h != "::1" {
		return ""
	}
	return trimSlash(u.String())
}

func (s *server) doorBaseURL() string {
	if s.doorURL != "" {
		return validLoopbackDoorURL(s.doorURL)
	}
	return validLoopbackDoorURL(os.Getenv("CLOAK_DOOR_URL"))
}

var loopbackDoorHTTPClient = func() *http.Client {
	tr := http.DefaultTransport.(*http.Transport).Clone()
	tr.Proxy = nil
	return &http.Client{
		Timeout:   30 * time.Second,
		Transport: tr,
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}
}()

func proxyLoopbackDoor(ctx context.Context, method, targetURL string, body []byte) (int, []byte, error) {
	var r io.Reader
	if body != nil {
		r = bytes.NewReader(body)
	}
	req, err := http.NewRequestWithContext(ctx, method, targetURL, r)
	if err != nil {
		return 502, nil, err
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if tok := strings.TrimSpace(os.Getenv("CLOAK_DOOR_TOKEN")); tok != "" {
		req.Header.Set("Authorization", "Bearer "+tok)
	}
	resp, err := loopbackDoorHTTPClient.Do(req)
	if err != nil {
		return 502, nil, err
	}
	defer resp.Body.Close()
	if resp.StatusCode >= 300 && resp.StatusCode < 400 {
		return 502, nil, errors.New("loopback door redirect rejected")
	}
	data, err := io.ReadAll(io.LimitReader(resp.Body, maxBody+1))
	if err != nil || len(data) > maxBody {
		return 502, nil, errors.New("upstream response too large")
	}
	return resp.StatusCode, data, nil
}

func (s *server) callBridge(ctx context.Context, method, op string, rawBody []byte, yielded bool, bridgeCB ModelBridgeCallback, door string) (int, []byte, error) {
	switch {
	case bridgeCB != nil:
		return bridgeCB(ctx, op, rawBody)
	case door != "":
		return proxyLoopbackDoor(ctx, method, door+"/v1/"+op, rawBody)
	default:
		res, err := s.dispatchBrokerCtx(ctx, 4, 30*time.Second, companionRequest{
			Ticket: token(), Operation: "mesh-" + op, RawPayload: json.RawMessage(rawBody), YieldDarkbloom: yielded,
		})
		return res.Code, res.Body, err
	}
}

func normalizeModelsResponse(raw []byte) ([]byte, error) {
	if len(raw) > maxBody || containsForbiddenLeak(string(raw)) {
		return nil, errors.New("models response failed redaction")
	}
	var payload struct {
		Models []meshModelInfo `json:"models"`
		Data   []meshModelInfo `json:"data"`
	}
	if err := json.Unmarshal(raw, &payload); err != nil {
		return nil, err
	}
	models := payload.Models
	if models == nil {
		models = payload.Data
	}
	if models == nil {
		models = []meshModelInfo{}
	}
	for i := range models {
		if models[i].Name == "" {
			models[i].Name = models[i].ID
		}
		if len(models[i].Capabilities) == 0 {
			models[i].Capabilities = []string{"chat"}
		}
	}
	return marshalRedacted(meshModelsResponse{Models: models}, "models response failed redaction")
}

func (s *server) serveModels(w http.ResponseWriter, r *http.Request) {
	if !requireMethod(w, r, "GET") {
		return
	}
	deviceHash, ok := s.requireUnlockedPairedLocked(w, r)
	if !ok {
		return
	}
	modelsCB, bridgeCB, door := s.ModelsCallback, s.ModelBridgeCallback, s.doorBaseURL()
	turnCtx, endStream := s.registerStreamLocked(r.Context(), deviceHash)
	defer endStream()
	s.mu.Unlock()

	var (
		code int
		raw  []byte
		err  error
	)
	if modelsCB != nil {
		var list []meshModelInfo
		if list, err = modelsCB(turnCtx); err == nil {
			if list == nil {
				list = []meshModelInfo{}
			}
			raw, err = json.Marshal(meshModelsResponse{Models: list})
			code = 200
		}
	} else {
		code, raw, err = s.callBridge(turnCtx, "GET", "models", nil, false, bridgeCB, door)
	}
	if err != nil {
		if turnCtx.Err() == nil {
			http.Error(w, "models unavailable", 503)
		}
		return
	}
	if code != 200 {
		http.Error(w, http.StatusText(code), code)
		return
	}
	writeValidatedJSON(w, deviceHash, raw, "models response invalid", normalizeModelsResponse)
}

func (s *server) serveModelBridge(w http.ResponseWriter, r *http.Request, op string) {
	if !requireMethod(w, r, "POST") || !s.requirePaired(w, r) {
		return
	}
	r.Body = http.MaxBytesReader(w, r.Body, maxBody)
	rawBody, err := io.ReadAll(r.Body)
	rawBody = bytes.TrimSpace(rawBody)
	if err != nil || len(rawBody) == 0 || rawBody[0] != '{' || !json.Valid(rawBody) {
		http.Error(w, "invalid request", 400)
		return
	}
	deviceHash, ok := s.requireUnlockedPairedLocked(w, r)
	if !ok {
		return
	}
	bridgeCB, yieldFn, door := s.ModelBridgeCallback, s.YieldDarkbloomForMeshTurn, s.doorBaseURL()
	turnCtx, endStream := s.registerStreamLocked(r.Context(), deviceHash)
	defer endStream()
	s.mu.Unlock()

	yielded, releaseDarkbloom := yieldDarkbloomHeader(w, turnCtx, yieldFn, op)
	defer releaseDarkbloom()

	code, resp, err := s.callBridge(turnCtx, "POST", op, rawBody, yielded, bridgeCB, door)
	if err != nil {
		if turnCtx.Err() == nil {
			http.Error(w, "local inference bridge unavailable", 503)
		}
		return
	}
	if len(resp) > maxBody || containsForbiddenLeak(string(resp)) {
		http.Error(w, "response failed redaction", 500)
		return
	}
	if (code == 200 || (code >= 400 && code < 600)) && json.Valid(resp) {
		writeSignedJSON(w, code, deviceHash, resp)
		return
	}
	if code == 200 {
		http.Error(w, "invalid bridge response", 500)
		return
	}
	http.Error(w, http.StatusText(code), code)
}

func isTailscaleIP(ip net.IP) bool {
	if ip == nil || ip.IsUnspecified() || ip.IsLoopback() {
		return false
	}
	if ip4 := ip.To4(); ip4 != nil {
		return ip4[0] == 100 && ip4[1] >= 64 && ip4[1] <= 127
	}
	return len(ip) == net.IPv6len && ip[0] == 0xfd && ip[1] == 0x7a && ip[2] == 0x11 && ip[3] == 0x5c && ip[4] == 0xa1 && ip[5] == 0xe0
}

func detectTailscaleBindIP() string {
	ifaces, err := net.Interfaces()
	if err != nil {
		return ""
	}
	var v6 string
	for _, iface := range ifaces {
		if iface.Flags&net.FlagUp == 0 || iface.Flags&net.FlagLoopback != 0 {
			continue
		}
		addrs, _ := iface.Addrs()
		for _, a := range addrs {
			if ipNet, ok := a.(*net.IPNet); ok && isTailscaleIP(ipNet.IP) {
				if ip4 := ipNet.IP.To4(); ip4 != nil {
					return ip4.String()
				}
				if v6 == "" {
					v6 = ipNet.IP.String()
				}
			}
		}
	}
	return v6
}

func defaultTailscaleProbe(_ context.Context) (string, string, error) {
	ip := detectTailscaleBindIP()
	if ip == "" {
		return "", "", errors.New("tailscale interface not ready")
	}
	return trimSlash(os.Getenv("CLOAK_HANDOFF_TAILSCALE_ORIGIN")), ip, nil
}

// ResolveTailscaleOrigin waits cleanly for Tailscale readiness without ever falling back to 0.0.0.0.
func ResolveTailscaleOrigin(ctx context.Context, savedOrigin string, probe TailscaleProbe, retryInterval time.Duration) (string, string, error) {
	if probe == nil {
		probe = defaultTailscaleProbe
	}
	if retryInterval <= 0 {
		retryInterval = time.Second
	}
	saved := trimSlash(savedOrigin)
	if !validTailscaleOrigin(saved) {
		saved = ""
	}
	for {
		if origin, bindIP, err := probe(ctx); err == nil {
			ip := net.ParseIP(strings.TrimSpace(bindIP))
			origin = trimSlash(origin)
			if origin == "" {
				origin = saved
			}
			if isTailscaleIP(ip) && (origin == "" || validTailscaleOrigin(origin)) {
				return origin, ip.String(), nil
			}
		}
		timer := time.NewTimer(retryInterval)
		select {
		case <-ctx.Done():
			timer.Stop()
			return "", "", ctx.Err()
		case <-timer.C:
		}
	}
}

func (s *server) persistTailscaleOrigin(origin string) error {
	origin = trimSlash(origin)
	if origin == "" || !validTailscaleOrigin(origin) {
		return nil
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.store.data.TailscaleOrigin == origin {
		return nil
	}
	db := s.store.data
	db.TailscaleOrigin = origin
	return s.store.save(db)
}
