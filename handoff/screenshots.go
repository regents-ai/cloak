package main

import (
	"errors"
	"net/http"
	"os"
	"regexp"
	"slices"
	"strings"
	"time"
)

var folderIDPattern = regexp.MustCompile("^[0-9a-f]{64}$")

type pendingCall[Req, Res any] struct {
	ticket  string
	request Req
	sent    bool
	done    chan Res
	chunks  chan string
	closed  chan struct{}
}

type callBroker[Req, Res any] struct {
	epoch string
	calls []*pendingCall[Req, Res]
}

// The third private pipe carries a wake-up byte; content and replies use the desktop command channel.
func wakeDesktop() { _, _ = os.Stderr.Write([]byte{1}) }

func (b *callBroker[Req, Res]) reset(closed Res) {
	b.epoch = token()
	for _, call := range b.calls {
		call.done <- closed
	}
	b.calls = nil
	wakeDesktop()
}

func (b *callBroker[Req, Res]) next(shared []string) any {
	out := struct {
		Epoch   string   `json:"epoch"`
		Shared  []string `json:"shared"`
		Request *Req     `json:"request,omitempty"`
	}{Epoch: b.epoch, Shared: append([]string{}, shared...)}
	for _, call := range b.calls {
		if !call.sent {
			call.sent = true
			out.Request = &call.request
			break
		}
	}
	return out
}

func (b *callBroker[Req, Res]) streamTarget(ticket string) (chan string, chan struct{}, bool) {
	for _, call := range b.calls {
		if call.ticket == ticket && call.sent && call.chunks != nil && call.closed != nil {
			return call.chunks, call.closed, true
		}
	}
	return nil, nil, false
}

func (b *callBroker[Req, Res]) finish(ticket string, res *Res) {
	if res == nil {
		return
	}
	for i, call := range b.calls {
		if call.ticket == ticket && call.sent {
			b.calls = slices.Delete(b.calls, i, i+1)
			call.done <- *res
			return
		}
	}
}

// dispatchCallLocked expects s.mu to be held and always unlocks it before returning.
func dispatchCallLocked[Req, Res any](
	s *server, b *callBroker[Req, Res], w http.ResponseWriter, r *http.Request,
	limit int, timeout time.Duration, timeoutCode int, timeoutMsg, changedMsg, ticket string, req Req,
) (Res, bool) {
	var zero Res
	if len(b.calls) >= limit {
		s.mu.Unlock()
		http.Error(w, "Mac is busy", 429)
		return zero, false
	}
	epoch := b.epoch
	call := &pendingCall[Req, Res]{ticket: ticket, request: req, done: make(chan Res, 1)}
	b.calls = append(b.calls, call)
	wakeDesktop()
	s.mu.Unlock()
	defer func() {
		s.mu.Lock()
		b.calls = slices.DeleteFunc(b.calls, func(p *pendingCall[Req, Res]) bool { return p == call })
		s.mu.Unlock()
	}()
	timer := time.NewTimer(timeout)
	defer timer.Stop()
	select {
	case res := <-call.done:
		s.mu.Lock()
		_, paired := s.pairedHashLocked(r)
		current := b.epoch == epoch
		s.mu.Unlock()
		if !paired {
			http.Error(w, "device not paired", 401)
			return zero, false
		}
		if !current {
			http.Error(w, changedMsg, 403)
			return zero, false
		}
		return res, true
	case <-r.Context().Done():
		return zero, false
	case <-timer.C:
		http.Error(w, timeoutMsg, timeoutCode)
		return zero, false
	}
}

type screenRequest struct {
	Ticket    string `json:"ticket"`
	Operation string `json:"operation"`
	SearchID  string `json:"searchID,omitempty"`
	FolderID  string `json:"folderID,omitempty"`
	ResultID  string `json:"resultID,omitempty"`
	Query     string `json:"query,omitempty"`
}

type screenResponse struct {
	Code int    `json:"code"`
	Body []byte `json:"body,omitempty"`
	JPEG bool   `json:"jpeg,omitempty"`
}

func (s *server) disconnect() error {
	if err := s.revoke(); err != nil {
		return err
	}
	s.screens.reset(screenResponse{Code: 403})
	s.resetCompanionLocked()
	return nil
}

func (s *server) shareFolder(c command) (any, error) {
	db := s.store.data
	if !db.hasDeviceHash(c.ID) || !folderIDPattern.MatchString(c.FolderID) {
		return nil, errors.New("the paired phone or folder changed")
	}
	folders := slices.Clone(db.ScreenshotFolders)
	if c.Shared {
		if slices.Contains(folders, c.FolderID) {
			return struct{}{}, nil
		}
		folders = append(folders, c.FolderID)
	} else {
		folders = slices.DeleteFunc(folders, func(id string) bool { return id == c.FolderID })
	}
	db.ScreenshotFolders = folders
	if err := s.store.save(db); err != nil {
		return nil, err
	}
	s.screens.reset(screenResponse{Code: 403})
	return struct{}{}, nil
}

func (s *server) serveScreenshots(w http.ResponseWriter, r *http.Request) {
	path := strings.Split(strings.TrimPrefix(r.URL.Path, "/v1/screenshots/"), "/")
	var req screenRequest
	switch {
	case r.Method == "GET" && len(path) == 1 && path[0] == "folders":
		req.Operation = "folders"
	case r.Method == "POST" && len(path) == 1 && path[0] == "search":
		var params struct{ ID, FolderID, Query string }
		if !decode(w, r, &params) {
			return
		}
		req.Operation, req.SearchID, req.FolderID, req.Query = "start", strings.ToLower(params.ID), params.FolderID, strings.TrimSpace(params.Query)
		if !uuid.MatchString(req.SearchID) || !folderIDPattern.MatchString(req.FolderID) || len(req.Query) == 0 || len(req.Query) > 256 {
			http.Error(w, "invalid search", 400)
			return
		}
	case (r.Method == "GET" || r.Method == "DELETE") && len(path) == 2 && path[0] == "search" && uuid.MatchString(path[1]):
		req.Operation, req.SearchID = "status", strings.ToLower(path[1])
		if r.Method == "DELETE" {
			req.Operation = "cancel"
		}
	case r.Method == "GET" && len(path) == 4 && path[0] == "search" && uuid.MatchString(path[1]) && path[2] == "results" && uuid.MatchString(path[3]):
		req.Operation, req.SearchID, req.ResultID = "image", strings.ToLower(path[1]), strings.ToLower(path[3])
	default:
		http.NotFound(w, r)
		return
	}
	if _, ok := s.requirePairedLocked(w, r); !ok {
		return
	}
	if req.Operation == "start" && !slices.Contains(s.store.data.ScreenshotFolders, req.FolderID) {
		s.mu.Unlock()
		http.Error(w, "folder unavailable", 403)
		return
	}
	req.Ticket = token()
	res, ok := dispatchCallLocked(s, &s.screens, w, r, 8, 10*time.Second, 503, "Cloak is unavailable", "sharing changed", req.Ticket, req)
	if !ok {
		return
	}
	if res.Code == http.StatusNoContent && req.Operation == "cancel" {
		w.WriteHeader(http.StatusNoContent)
		return
	}
	if res.Code != 200 && res.Code != 202 {
		http.Error(w, http.StatusText(res.Code), res.Code)
		return
	}
	ct := "application/json"
	if res.JPEG {
		ct = "image/jpeg"
	}
	w.Header().Set("Content-Type", ct)
	w.WriteHeader(res.Code)
	_, _ = w.Write(res.Body)
}
