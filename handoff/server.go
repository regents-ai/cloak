package main

import (
	"context"
	"crypto/subtle"
	"encoding/base64"
	"encoding/json"
	"errors"
	"net/http"
	"slices"
	"strings"
	"sync"
	"time"

	"rsc.io/qr"
)

const walletCacheTTL = 5 * time.Minute

type activeStream struct {
	deviceHash string
	cancel     context.CancelFunc
}

type server struct {
	*service
	mu                        sync.Mutex
	screens                   callBroker[screenRequest, screenResponse]
	companion                 callBroker[companionRequest, companionResponse]
	walletCache               []byte
	walletCacheAt             time.Time
	clock                     func() time.Time
	tlsSPKIPin                string
	doorURL                   string
	meshLocked                bool
	livePolicyEpoch           uint64
	activeStreams             map[uint64]activeStream
	nextStreamID              uint64
	ChatStreamCallback        ChatStreamCallback
	ModelsCallback            ModelsCallback
	ModelBridgeCallback       ModelBridgeCallback
	YieldDarkbloomForMeshTurn DarkbloomYieldCallback
}

func auth(r *http.Request, hash string) bool {
	v, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	return ok && validToken(v) && hash != "" && subtle.ConstantTimeCompare([]byte(digest(v)), []byte(hash)) == 1
}

func (s *server) pairedDeviceLocked(r *http.Request) (device, bool) {
	for _, d := range s.store.data.pairedDevices() {
		if auth(r, d.Hash) {
			return d, true
		}
	}
	return device{}, false
}

func (s *server) pairedHashLocked(r *http.Request) (string, bool) {
	if d, ok := s.pairedDeviceLocked(r); ok {
		return d.Hash, true
	}
	return "", false
}

func (s *server) requirePairedDeviceLocked(w http.ResponseWriter, r *http.Request) (device, bool) {
	s.mu.Lock()
	if d, ok := s.pairedDeviceLocked(r); ok {
		return d, true
	}
	s.mu.Unlock()
	http.Error(w, "device not paired", 401)
	return device{}, false
}

// requirePairedLocked acquires s.mu and validates the paired bearer token; on failure it writes 401 and unlocks.
func (s *server) requirePairedLocked(w http.ResponseWriter, r *http.Request) (string, bool) {
	d, ok := s.requirePairedDeviceLocked(w, r)
	return d.Hash, ok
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

func decodeJSON[T any](w http.ResponseWriter, r *http.Request) (*T, bool) {
	var v T
	if !decode(w, r, &v) {
		return nil, false
	}
	return &v, true
}

func reply(w http.ResponseWriter, code int, data any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	if data != nil {
		_ = json.NewEncoder(w).Encode(data)
	}
}

func (s *server) replyPendingAccepted(w http.ResponseWriter) {
	reply(w, 202, map[string]string{"name": s.desktop, "platform": desktopPlatform()})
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
	case strings.HasPrefix(p, "/wallets/aztec/"):
		s.serveAztecHandoffs(w, r, strings.TrimPrefix(p, "/wallets/aztec/"))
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
	case p == "/chat/stream":
		s.serveChatStream(w, r)
		return
	case p == "/models":
		s.serveModels(w, r)
		return
	case p == "/embeddings" || p == "/decisions" || p == "/systemone":
		s.serveModelBridge(w, r, p[1:])
		return
	case strings.HasPrefix(p, "/control/"):
		s.serveControl(w, r, strings.TrimPrefix(p, "/control/"))
		return
	}

	// Read bounded body before locking so a slow sender cannot block desktop actions.
	var body any
	var pair struct {
		Name         string
		Token        string
		PublicKey    string   `json:"publicKey,omitempty"`
		DeviceKind   string   `json:"deviceKind,omitempty"`
		Capabilities []string `json:"capabilities,omitempty"`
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
	now := s.nowTime()
	db := s.store.data
	if r.Method == "POST" && r.URL.Path == "/v1/pair" {
		kind, kindOK := normalizeDeviceKind(pair.DeviceKind)
		caps, capsOK := normalizeCapabilities(pair.Capabilities)
		if !validName(pair.Name) || !validToken(pair.Token) || (pair.PublicKey != "" && !validDevicePublicKey(pair.PublicKey)) || !kindOK || !capsOK {
			http.Error(w, "invalid device", 400)
			return
		}
		tokHash := digest(pair.Token)
		if s.pending != nil && now.Before(s.pending.Until) && auth(r, s.pending.InviteHash) &&
			subtle.ConstantTimeCompare([]byte(s.pending.Hash), []byte(tokHash)) == 1 {
			s.replyPendingAccepted(w)
			return
		}
		if len(db.pairedDevices()) >= maxPairedDevices || !now.Before(s.until) || !auth(r, s.inviteHash) {
			http.Error(w, "invitation unavailable", 401)
			return
		}
		if db.hasDeviceHash(tokHash) {
			http.Error(w, "device token already paired", 409)
			return
		}
		s.pending = &pending{
			device:     device{Name: pair.Name, Hash: tokHash, PublicKey: strings.TrimSpace(pair.PublicKey), DeviceKind: kind, Capabilities: caps},
			InviteHash: s.inviteHash,
			Until:      s.until,
		}
		s.inviteHash = ""
		s.replyPendingAccepted(w)
		return
	}
	dev, ok := s.pairedDeviceLocked(r)
	if !ok {
		if r.Method == "GET" && r.URL.Path == "/v1/device" && s.pending != nil && now.Before(s.pending.Until) && auth(r, s.pending.Hash) {
			s.replyPendingAccepted(w)
			return
		}
		http.Error(w, "device not paired", 401)
		return
	}

	var err error
	switch {
	case r.Method == "GET" && r.URL.Path == "/v1/device":
		caps := dev.effectiveCapabilities()
		if !slices.Contains(caps, "aztec-zktls") {
			caps = append(caps, "aztec-zktls")
		}
		reply(w, 200, map[string]string{
			"name": s.desktop, "platform": desktopPlatform(),
			"deviceKind": dev.effectiveKind(), "capabilities": strings.Join(caps, ","),
		})
		return
	case r.Method == "DELETE" && r.URL.Path == "/v1/device":
		if len(db.pairedDevices()) <= 1 {
			err = s.disconnect()
		} else {
			db.removeDevice(dev.Hash)
			err = s.store.save(db)
			if err == nil {
				s.cancelDeviceStreamsLocked(dev.Hash)
			}
		}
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
		db.recordSeen(id, hash)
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
	Text              string               `json:"text,omitempty"`
	Transfer          *transfer            `json:"transfer,omitempty"`
	FolderID          string               `json:"folderID,omitempty"`
	Shared            bool                 `json:"shared,omitempty"`
	Response          *screenResponse      `json:"response,omitempty"`
	CompanionResponse *companionResponse   `json:"companionResponse,omitempty"`
	WalletSummary     *walletSummary       `json:"walletSummary,omitempty"`
	Approval          *approvalCreateInput `json:"approval,omitempty"`
	GuardianBundle    *guardianBundle      `json:"guardianBundle,omitempty"`
	PolicyEpoch       uint64               `json:"policyEpoch,omitempty"`
}

type pairedDeviceSummary struct {
	Name         string   `json:"name"`
	ID           string   `json:"id"`
	DeviceKind   string   `json:"deviceKind"`
	Capabilities []string `json:"capabilities"`
	HasPublicKey bool     `json:"hasPublicKey,omitempty"`
}

type status struct {
	SharedFolders     []string              `json:"sharedFolders,omitempty"`
	Name              string                `json:"name,omitempty"`
	Pending           string                `json:"pending,omitempty"`
	RequestID         string                `json:"requestID,omitempty"`
	Devices           []pairedDeviceSummary `json:"devices,omitempty"`
	Inbox             []transfer            `json:"inbox,omitempty"`
	Outbox            int                   `json:"outbox"`
	Inviting          bool                  `json:"inviting,omitempty"`
	Approvals         []approvalRecord      `json:"approvals,omitempty"`
	HasGuardianBundle bool                  `json:"hasGuardianBundle,omitempty"`
	TailscaleOrigin   string                `json:"tailscaleOrigin,omitempty"`
}

func (s *server) control(c command) (any, error) {
	if c.Command == "companion-stream-chunk" {
		s.mu.Lock()
		chunks, closed, ok := s.companion.streamTarget(c.ID)
		s.mu.Unlock()
		if !ok {
			return map[string]bool{"ok": false}, nil
		}
		// Priority non-blocking closed check avoids Go's pseudo-random select
		// picking buffered `chunks <-` after `closed` is already closed.
		select {
		case <-closed:
			return map[string]bool{"ok": false}, nil
		default:
		}
		if c.Text == "" {
			return map[string]bool{"ok": true}, nil
		}
		timer := time.NewTimer(500 * time.Millisecond)
		defer timer.Stop()
		select {
		case <-closed:
			return map[string]bool{"ok": false}, nil
		case chunks <- c.Text:
			select {
			case <-closed:
				return map[string]bool{"ok": false}, nil
			default:
				return map[string]bool{"ok": true}, nil
			}
		case <-timer.C:
			return map[string]bool{"ok": false}, nil
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	now := s.nowTime()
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
		inv, err := s.issueAt(now)
		if err != nil {
			return nil, err
		}
		lan := trimSlash(c.LAN)
		if s.tlsSPKIPin != "" && strings.HasPrefix(lan, "http://") {
			lan = "https://" + strings.TrimPrefix(lan, "http://")
		}
		ts := trimSlash(c.Server)
		if ts != "" && ts != db.TailscaleOrigin {
			db.TailscaleOrigin = ts
			if err := s.store.save(db); err != nil {
				return nil, err
			}
		} else if ts == "" && lan != "" && db.TailscaleOrigin != "" {
			db.TailscaleOrigin = ""
			if err := s.store.save(db); err != nil {
				return nil, err
			}
		}
		res := map[string]string{"invite": inv, "expiresAt": s.until.UTC().Format(time.RFC3339)}
		for k, v := range map[string]string{
			"lan": lan, "server": ts,
			"bonjour": c.Bonjour, "fingerprint": c.Fingerprint, "spkiPin": spkiPin,
		} {
			if v != "" {
				res[k] = v
			}
		}
		if ts != "" || lan != "" {
			pairingURL := buildPairingURL(inv, lan, ts, c.Bonjour, s.desktop, c.Fingerprint, spkiPin)
			code, err := qr.Encode(pairingURL, qr.M)
			if err != nil {
				return nil, err
			}
			res["url"], res["qrPNG"] = pairingURL, base64.StdEncoding.EncodeToString(code.PNG())
		}
		return res, nil
	case "status":
		if c.PolicyEpoch > 0 {
			s.livePolicyEpoch = c.PolicyEpoch
		}
		_ = s.sweepAndSaveApprovalsLocked(now)
		db = s.store.data
		st := status{
			SharedFolders: db.ScreenshotFolders, Inbox: db.Inbox, Outbox: len(db.Outbox),
			Inviting:  s.inviteHash != "" && now.Before(s.until),
			Approvals: db.Approvals, HasGuardianBundle: db.GuardianBundle != nil,
			TailscaleOrigin: db.TailscaleOrigin,
		}
		for _, dev := range db.pairedDevices() {
			st.Devices = append(st.Devices, pairedDeviceSummary{
				Name: dev.Name, ID: dev.Hash, DeviceKind: dev.effectiveKind(),
				Capabilities: dev.effectiveCapabilities(), HasPublicKey: dev.PublicKey != "",
			})
		}
		if db.Device != nil {
			st.Name, st.RequestID = db.Device.Name, db.Device.Hash
		}
		if s.pending != nil && now.Before(s.pending.Until) {
			st.Pending, st.RequestID = s.pending.Name, s.pending.Hash
		}
		return st, nil
	case "approve":
		if s.pending == nil || !now.Before(s.pending.Until) || s.pending.Hash != c.ID {
			return nil, errors.New("pairing request expired or changed")
		}
		next := db
		if len(db.pairedDevices()) == 0 {
			next = disk{Seen: map[string]string{}, TailscaleOrigin: db.TailscaleOrigin}
		}
		next.addDevice(s.pending.device)
		if err := s.store.save(next); err != nil {
			return nil, err
		}
		s.pending = nil
		return struct{}{}, nil
	case "revoke":
		if c.ID == "pending" {
			s.pending, s.inviteHash = nil, ""
			return struct{}{}, nil
		}
		if c.ID != "" {
			if !db.removeDevice(c.ID) {
				return nil, errors.New("paired device not found")
			}
			if len(db.Devices) == 0 {
				return struct{}{}, s.disconnect()
			}
			if err := s.store.save(db); err != nil {
				return nil, err
			}
			s.cancelDeviceStreamsLocked(c.ID)
			return struct{}{}, nil
		}
		return struct{}{}, s.disconnect()
	case "tailscale-origin-set":
		if c.Server != "" && !validTailscaleOrigin(c.Server) {
			return nil, errors.New("enter the desktop’s HTTPS Tailscale address")
		}
		db.TailscaleOrigin = trimSlash(c.Server)
	case "mesh-lock":
		s.meshLocked, s.inviteHash, s.pending = true, "", nil
		s.cancelActiveStreamsLocked()
		return struct{}{}, nil
	case "mesh-unlock":
		s.meshLocked = false
		return struct{}{}, nil
	case "policy-epoch-set":
		s.livePolicyEpoch = c.PolicyEpoch
		return struct{}{}, nil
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
		s.walletCacheAt = now
		return struct{}{}, nil
	case "approval-create":
		return s.createApprovalLocked(c.Approval)
	case "approval-cancel":
		return struct{}{}, s.cancelApprovalLocked(c.ID)
	case "approval-list":
		_ = s.sweepAndSaveApprovalsLocked(now)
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
		if !validTokenHash(c.ID) || !db.hasDeviceHash(c.ID) {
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
