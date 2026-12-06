package main

import (
	"crypto/subtle"
	"encoding/base64"
	"encoding/json"
	"errors"
	"net/http"
	"rsc.io/qr"
	"strings"
	"sync"
	"time"
)

type server struct {
	*service
	mu        sync.Mutex
	screens   screenshotBroker
	companion companionBroker
	clock     func() time.Time
}

func auth(r *http.Request, hash string) bool {
	v, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	return ok && validToken(v) && hash != "" && subtle.ConstantTimeCompare([]byte(digest(v)), []byte(hash)) == 1
}
func decode(w http.ResponseWriter, r *http.Request, to any) bool {
	r.Body = http.MaxBytesReader(w, r.Body, maxBody)
	if err := strict(r.Body, to); err != nil {
		http.Error(w, "invalid request", 400)
		return false
	}
	return true
}
func reply(w http.ResponseWriter, code int, data any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	if data != nil {
		_ = json.NewEncoder(w).Encode(data)
	}
}
func (s *server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	if r.Header.Get("Origin") != "" {
		http.Error(w, "native clients only", 403)
		return
	}
	if strings.HasPrefix(r.URL.Path, "/v1/screenshots/") {
		s.serveScreenshots(w, r)
		return
	}
	switch {
	case r.URL.Path == "/v1/wallets/summary" || r.URL.Path == "/wallets/summary":
		s.serveWalletsSummary(w, r)
		return
	case strings.HasPrefix(r.URL.Path, "/v1/approvals/"):
		s.serveApprovals(w, r, strings.TrimPrefix(r.URL.Path, "/v1/approvals/"))
		return
	case strings.HasPrefix(r.URL.Path, "/approvals/"):
		s.serveApprovals(w, r, strings.TrimPrefix(r.URL.Path, "/approvals/"))
		return
	case r.URL.Path == "/v1/vault/guardian-bundle" || r.URL.Path == "/vault/guardian-bundle":
		s.serveGuardianBundle(w, r)
		return
	case r.URL.Path == "/v1/chat/turn" || r.URL.Path == "/chat/turn":
		s.serveChatTurn(w, r)
		return
	}
	// Read the bounded body before taking the mutex, so a slow sender can't stop
	// the local app from revoking access or reviewing another transfer.
	var body any
	pair := struct{ Name, Token string }{}
	var t transfer
	switch {
	case r.Method == "POST" && r.URL.Path == "/v1/pair":
		body = &pair
	case r.Method == "POST" && r.URL.Path == "/v1/transfers":
		body = &t
	}
	if body != nil && !decode(w, r, body) {
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	db := s.store.data
	if r.Method == "POST" && r.URL.Path == "/v1/pair" {
		if !validName(pair.Name) || !validToken(pair.Token) {
			http.Error(w, "invalid device", 400)
			return
		}
		if s.pending != nil && time.Now().Before(s.pending.Until) && auth(r, s.pending.InviteHash) && s.pending.Hash == digest(pair.Token) {
			reply(w, 202, map[string]string{"name": s.desktop})
			return
		}
		if db.Device != nil || !time.Now().Before(s.until) || !auth(r, s.inviteHash) {
			http.Error(w, "invitation unavailable", 401)
			return
		}
		s.pending = &pending{device{pair.Name, digest(pair.Token)}, s.inviteHash, s.until}
		s.inviteHash = ""
		reply(w, 202, map[string]string{"name": s.desktop})
		return
	}
	if db.Device == nil || !auth(r, db.Device.Hash) {
		if r.Method == "GET" && r.URL.Path == "/v1/device" && s.pending != nil && time.Now().Before(s.pending.Until) && auth(r, s.pending.Hash) {
			reply(w, 202, map[string]string{"name": s.desktop})
			return
		}
		http.Error(w, "device not paired", 401)
		return
	}
	var err error
	switch {
	case r.Method == "GET" && r.URL.Path == "/v1/device":
		reply(w, 200, map[string]string{"name": s.desktop})
		return
	case r.Method == "DELETE" && r.URL.Path == "/v1/device":
		err = s.disconnect()
	case r.Method == "GET" && r.URL.Path == "/v1/transfers":
		q := []transfer{}
		size := 2
		for _, item := range db.Outbox {
			encoded, _ := json.Marshal(item)
			size += len(encoded) + 1
			if len(q) == 4 || size > 4<<20 {
				break
			}
			q = append(q, item)
		}
		reply(w, 200, q)
		return
	case r.Method == "POST" && r.URL.Path == "/v1/transfers":
		if !t.valid() {
			http.Error(w, "invalid reviewed transcript", 422)
			return
		}
		id := strings.ToLower(t.ID)
		hash := t.fingerprint()
		if old, ok := db.Seen[id]; ok {
			if old != hash {
				http.Error(w, "transfer ID already used", 409)
				return
			}
			w.WriteHeader(204)
			return
		}
		var q []transfer
		q, err = push(db.Inbox, t)
		if err != nil {
			http.Error(w, err.Error(), 409)
			return
		}
		db.Inbox = q
		seen := make(map[string]string, len(db.Seen)+1)
		for k, v := range db.Seen {
			seen[k] = v
		}
		seen[id] = hash
		db.Seen = seen
		err = s.store.save(db)
	case r.Method == "DELETE" && strings.HasPrefix(r.URL.Path, "/v1/transfers/"):
		id := strings.TrimPrefix(r.URL.Path, "/v1/transfers/")
		if !uuid.MatchString(id) {
			http.NotFound(w, r)
			return
		}
		db.Outbox = remove(db.Outbox, id)
		err = s.store.save(db)
	default:
		http.NotFound(w, r)
		return
	}
	if err != nil {
		http.Error(w, "could not save changes", 500)
		return
	}
	w.WriteHeader(204)
}

type command struct {
	Command           string               `json:"command"`
	Server            string               `json:"server,omitempty"`
	LAN               string               `json:"lan,omitempty"`
	Bonjour           string               `json:"bonjour,omitempty"`
	Fingerprint       string               `json:"fingerprint,omitempty"`
	Key               string               `json:"key,omitempty"`
	ID                string               `json:"id,omitempty"`
	Transfer          *transfer            `json:"transfer,omitempty"`
	FolderID          string               `json:"folderID,omitempty"`
	Shared            bool                 `json:"shared,omitempty"`
	Response          *screenResponse      `json:"response,omitempty"`
	CompanionResponse *companionResponse   `json:"companionResponse,omitempty"`
	WalletSummary     *walletSummary       `json:"walletSummary,omitempty"`
	Approval          *approvalCreateInput `json:"approval,omitempty"`
	GuardianBundle    *guardianBundle      `json:"guardianBundle,omitempty"`
}
type status struct {
	SharedFolders     []string         `json:"sharedFolders,omitempty"`
	Name              string           `json:"name,omitempty"`
	Pending           string           `json:"pending,omitempty"`
	RequestID         string           `json:"requestID,omitempty"`
	Inbox             []transfer       `json:"inbox,omitempty"`
	Outbox            int              `json:"outbox"`
	Inviting          bool             `json:"inviting,omitempty"`
	Approvals         []approvalRecord `json:"approvals,omitempty"`
	HasGuardianBundle bool             `json:"hasGuardianBundle,omitempty"`
}

func (s *server) control(c command) (any, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	db := s.store.data
	switch c.Command {
	case "invite":
		if c.Server != "" && !validTailscaleOrigin(c.Server) {
			return nil, errors.New("enter the desktop’s HTTPS Tailscale address")
		}
		if c.LAN != "" && !validLANOrigin(c.LAN) {
			return nil, errors.New("enter a local LAN address")
		}
		if c.Fingerprint != "" && !validFingerprint(c.Fingerprint) {
			return nil, errors.New("invalid device fingerprint")
		}
		if c.Bonjour != "" && !validName(c.Bonjour) {
			return nil, errors.New("invalid Bonjour service name")
		}
		inv, err := s.issue()
		if err != nil {
			return nil, err
		}
		result := map[string]string{
			"invite":    inv,
			"expiresAt": s.until.UTC().Format(time.RFC3339),
		}
		if c.LAN != "" {
			result["lan"] = strings.TrimRight(c.LAN, "/")
		}
		if c.Server != "" {
			result["server"] = strings.TrimRight(c.Server, "/")
		}
		if c.Bonjour != "" {
			result["bonjour"] = c.Bonjour
		}
		if c.Fingerprint != "" {
			result["fingerprint"] = c.Fingerprint
		}
		if c.Server != "" || c.LAN != "" {
			pairingURL := buildPairingURL(inv, c.LAN, c.Server, c.Bonjour, s.desktop, c.Fingerprint)
			code, err := qr.Encode(pairingURL, qr.M)
			if err != nil {
				return nil, err
			}
			result["url"] = pairingURL
			result["qrPNG"] = base64.StdEncoding.EncodeToString(code.PNG())
		}
		return result, nil
	case "status":
		if s.sweepExpiredApprovalsLocked(s.nowTime()) {
			_ = s.store.save(s.store.data)
			db = s.store.data
		}
		st := status{
			SharedFolders:     db.ScreenshotFolders,
			Inbox:             db.Inbox,
			Outbox:            len(db.Outbox),
			Inviting:          s.inviteHash != "" && time.Now().Before(s.until),
			Approvals:         db.Approvals,
			HasGuardianBundle: db.GuardianBundle != nil,
		}
		if db.Device != nil {
			st.Name = db.Device.Name
			st.RequestID = db.Device.Hash
		}
		if s.pending != nil && time.Now().Before(s.pending.Until) {
			st.Pending = s.pending.Name
			st.RequestID = s.pending.Hash
		}
		return st, nil
	case "approve":
		if s.pending == nil || time.Now().After(s.pending.Until) || s.pending.Hash != c.ID {
			return nil, errors.New("pairing request expired or changed")
		}
		if err := s.store.save(disk{Device: &s.pending.device, Seen: map[string]string{}}); err != nil {
			return nil, err
		}
		s.pending = nil
		return struct{}{}, nil
	case "revoke":
		return struct{}{}, s.disconnect()
	case "share-folder":
		return s.shareFolder(c)
	case "screens-next":
		return s.nextScreen(), nil
	case "screens-reply":
		s.finishScreen(c)
		return struct{}{}, nil
	case "companion-next":
		return s.nextCompanionLocked(), nil
	case "companion-reply":
		s.finishCompanionLocked(c)
		return struct{}{}, nil
	case "wallets-summary-set":
		clean, err := validateWalletSummary(c.WalletSummary)
		if err != nil {
			return nil, err
		}
		s.companion.walletCache = clean
		return struct{}{}, nil
	case "approval-create":
		return s.createApprovalLocked(c.Approval)
	case "approval-cancel":
		return struct{}{}, s.cancelApprovalLocked(c.ID)
	case "approval-list":
		if s.sweepExpiredApprovalsLocked(s.nowTime()) {
			_ = s.store.save(s.store.data)
		}
		return map[string]any{"approvals": s.store.data.Approvals}, nil
	case "vault-guardian-set":
		if _, err := validateGuardianBundle(c.GuardianBundle); err != nil {
			return nil, err
		}
		db.GuardianBundle = c.GuardianBundle
		return struct{}{}, s.store.save(db)
	case "vault-guardian-clear":
		db.GuardianBundle = nil
		return struct{}{}, s.store.save(db)
	case "ack":
		db.Inbox = remove(db.Inbox, c.ID)
	case "send":
		if db.Device == nil || !validTokenHash(c.ID) || c.ID != db.Device.Hash {
			return nil, errors.New("paired device changed")
		}
		if c.Transfer == nil || !c.Transfer.valid() {
			return nil, errors.New("invalid reviewed transcript")
		}
		q, err := push(db.Outbox, *c.Transfer)
		if err != nil {
			return nil, err
		}
		db.Outbox = q
	default:
		return nil, errors.New("unknown desktop action")
	}
	return struct{}{}, s.store.save(db)
}
func validTokenHash(h string) bool { return len(h) == 64 }
