package main

import (
	"crypto/subtle"
	"encoding/base64"
	"encoding/json"
	"errors"
	"maps"
	"net/http"
	"strings"
	"sync"
	"time"

	"rsc.io/qr"
)

type server struct {
	*service
	mu          sync.Mutex
	screens     callBroker[screenRequest, screenResponse]
	companion   callBroker[companionRequest, companionResponse]
	walletCache []byte
	clock       func() time.Time
	tlsSPKIPin  string
}

func auth(r *http.Request, hash string) bool {
	v, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	return ok && validToken(v) && hash != "" && subtle.ConstantTimeCompare([]byte(digest(v)), []byte(hash)) == 1
}

func (s *server) pairedHashLocked(r *http.Request) (string, bool) {
	if d := s.store.data.Device; d != nil && auth(r, d.Hash) {
		return d.Hash, true
	}
	return "", false
}

// requirePairedLocked acquires s.mu and validates the paired bearer token; on failure it writes 401 and unlocks.
func (s *server) requirePairedLocked(w http.ResponseWriter, r *http.Request) (string, bool) {
	s.mu.Lock()
	if hash, ok := s.pairedHashLocked(r); ok {
		return hash, true
	}
	s.mu.Unlock()
	http.Error(w, "device not paired", 401)
	return "", false
}

// requirePaired validates the paired bearer token without holding s.mu across body reads.
func (s *server) requirePaired(w http.ResponseWriter, r *http.Request) bool {
	if _, ok := s.requirePairedLocked(w, r); !ok {
		return false
	}
	s.mu.Unlock()
	return true
}

func decode(w http.ResponseWriter, r *http.Request, to any) bool {
	r.Body = http.MaxBytesReader(w, r.Body, maxBody)
	if strict(r.Body, to) != nil {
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
	switch p := strings.TrimPrefix(r.URL.Path, "/v1"); {
	case p == "/wallets/summary":
		s.serveWalletsSummary(w, r)
		return
	case strings.HasPrefix(p, "/approvals/"):
		s.serveApprovals(w, r, strings.TrimPrefix(p, "/approvals/"))
		return
	case p == "/vault/guardian-bundle":
		s.serveGuardianBundle(w, r)
		return
	case p == "/chat/turn":
		s.serveChatTurn(w, r)
		return
	case strings.HasPrefix(p, "/control/"):
		s.serveControl(w, r, strings.TrimPrefix(p, "/control/"))
		return
	}

	// Read bounded body before locking so a slow sender cannot block desktop actions.
	var body any
	var pair struct {
		Name      string
		Token     string
		PublicKey string `json:"publicKey,omitempty"`
	}
	var t transfer
	if r.Method == "POST" && r.URL.Path == "/v1/pair" {
		body = &pair
	} else if r.Method == "POST" && r.URL.Path == "/v1/transfers" {
		body = &t
	}
	if body != nil && !decode(w, r, body) {
		return
	}

	s.mu.Lock()
	defer s.mu.Unlock()
	db := s.store.data
	if r.Method == "POST" && r.URL.Path == "/v1/pair" {
		if !validName(pair.Name) || !validToken(pair.Token) || (pair.PublicKey != "" && !validDevicePublicKey(pair.PublicKey)) {
			http.Error(w, "invalid device", 400)
			return
		}
		if s.pending != nil && time.Now().Before(s.pending.Until) && auth(r, s.pending.InviteHash) && s.pending.Hash == digest(pair.Token) {
			reply(w, 202, map[string]string{"name": s.desktop, "platform": desktopPlatform()})
			return
		}
		if db.Device != nil || !time.Now().Before(s.until) || !auth(r, s.inviteHash) {
			http.Error(w, "invitation unavailable", 401)
			return
		}
		s.pending = &pending{device{Name: pair.Name, Hash: digest(pair.Token), PublicKey: strings.TrimSpace(pair.PublicKey)}, s.inviteHash, s.until}
		s.inviteHash = ""
		reply(w, 202, map[string]string{"name": s.desktop, "platform": desktopPlatform()})
		return
	}
	if _, ok := s.pairedHashLocked(r); !ok {
		if r.Method == "GET" && r.URL.Path == "/v1/device" && s.pending != nil && time.Now().Before(s.pending.Until) && auth(r, s.pending.Hash) {
			reply(w, 202, map[string]string{"name": s.desktop, "platform": desktopPlatform()})
			return
		}
		http.Error(w, "device not paired", 401)
		return
	}

	var err error
	switch {
	case r.Method == "GET" && r.URL.Path == "/v1/device":
		reply(w, 200, map[string]string{"name": s.desktop, "platform": desktopPlatform()})
		return
	case r.Method == "DELETE" && r.URL.Path == "/v1/device":
		err = s.disconnect()
	case r.Method == "GET" && r.URL.Path == "/v1/transfers":
		q, size := []transfer{}, 2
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
		id, hash := strings.ToLower(t.ID), t.fingerprint()
		if old, ok := db.Seen[id]; ok {
			if old != hash {
				http.Error(w, "transfer ID already used", 409)
				return
			}
			w.WriteHeader(204)
			return
		}
		if db.Inbox, err = push(db.Inbox, t); err != nil {
			http.Error(w, err.Error(), 409)
			return
		}
		seen := maps.Clone(db.Seen)
		if seen == nil {
			seen = map[string]string{}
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
	SPKIPin           string               `json:"spkiPin,omitempty"`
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
		spkiPin := strings.TrimSpace(c.SPKIPin)
		if spkiPin == "" {
			spkiPin = s.tlsSPKIPin
		}
		switch {
		case c.Server != "" && !validTailscaleOrigin(c.Server):
			return nil, errors.New("enter the desktop’s HTTPS Tailscale address")
		case c.LAN != "" && !validLANOrigin(c.LAN):
			return nil, errors.New("enter a local LAN address")
		case c.Fingerprint != "" && !validFingerprint(c.Fingerprint):
			return nil, errors.New("invalid device fingerprint")
		case spkiPin != "" && !validSPKIPin(spkiPin):
			return nil, errors.New("invalid TLS SPKI pin")
		case c.Bonjour != "" && !validName(c.Bonjour):
			return nil, errors.New("invalid Bonjour service name")
		}
		inv, err := s.issue()
		if err != nil {
			return nil, err
		}
		res := map[string]string{"invite": inv, "expiresAt": s.until.UTC().Format(time.RFC3339)}
		for k, v := range map[string]string{
			"lan": strings.TrimRight(c.LAN, "/"), "server": strings.TrimRight(c.Server, "/"),
			"bonjour": c.Bonjour, "fingerprint": c.Fingerprint, "spkiPin": spkiPin,
		} {
			if v != "" {
				res[k] = v
			}
		}
		if c.Server != "" || c.LAN != "" {
			pairingURL := buildPairingURL(inv, c.LAN, c.Server, c.Bonjour, s.desktop, c.Fingerprint, spkiPin)
			code, err := qr.Encode(pairingURL, qr.M)
			if err != nil {
				return nil, err
			}
			res["url"], res["qrPNG"] = pairingURL, base64.StdEncoding.EncodeToString(code.PNG())
		}
		return res, nil
	case "status":
		s.sweepAndSaveApprovalsLocked(s.nowTime())
		db = s.store.data
		st := status{
			SharedFolders: db.ScreenshotFolders, Inbox: db.Inbox, Outbox: len(db.Outbox),
			Inviting:  s.inviteHash != "" && time.Now().Before(s.until),
			Approvals: db.Approvals, HasGuardianBundle: db.GuardianBundle != nil,
		}
		if db.Device != nil {
			st.Name, st.RequestID = db.Device.Name, db.Device.Hash
		}
		if s.pending != nil && time.Now().Before(s.pending.Until) {
			st.Pending, st.RequestID = s.pending.Name, s.pending.Hash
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
		return s.screens.next(db.ScreenshotFolders), nil
	case "screens-reply":
		s.screens.finish(c.ID, c.Response)
		return struct{}{}, nil
	case "companion-next":
		return s.companion.next(db.ScreenshotFolders), nil
	case "companion-reply":
		s.companion.finish(c.ID, c.CompanionResponse)
		return struct{}{}, nil
	case "wallets-summary-set":
		clean, err := validateWalletSummary(c.WalletSummary)
		if err != nil {
			return nil, err
		}
		s.walletCache = clean
		return struct{}{}, nil
	case "approval-create":
		return s.createApprovalLocked(c.Approval)
	case "approval-cancel":
		return struct{}{}, s.cancelApprovalLocked(c.ID)
	case "approval-list":
		s.sweepAndSaveApprovalsLocked(s.nowTime())
		return map[string]any{"approvals": s.store.data.Approvals}, nil
	case "vault-guardian-set":
		if _, err := validateGuardianBundle(c.GuardianBundle); err != nil {
			return nil, err
		}
		db.GuardianBundle = c.GuardianBundle
	case "vault-guardian-clear":
		db.GuardianBundle = nil
	case "ack":
		db.Inbox = remove(db.Inbox, c.ID)
	case "send":
		if db.Device == nil || !validTokenHash(c.ID) || c.ID != db.Device.Hash {
			return nil, errors.New("paired device changed")
		}
		if c.Transfer == nil || !c.Transfer.valid() {
			return nil, errors.New("invalid reviewed transcript")
		}
		var err error
		if db.Outbox, err = push(db.Outbox, *c.Transfer); err != nil {
			return nil, err
		}
	default:
		return nil, errors.New("unknown desktop action")
	}
	return struct{}{}, s.store.save(db)
}

func validTokenHash(h string) bool { return len(h) == 64 }
