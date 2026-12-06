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
type pendingScreen struct {
	request screenRequest
	sent    bool
	done    chan screenResponse
}
type screenshotBroker struct {
	epoch string
	calls []*pendingScreen
}

// The third private pipe carries a wake-up byte. Content and replies use the existing
// desktop command channel. No caller can submit a filesystem path or an admin action.
func wakeDesktop() { _, _ = os.Stderr.Write([]byte{1}) }

func (s *server) resetScreens() {
	s.screens.epoch = token()
	for _, call := range s.screens.calls {
		call.done <- screenResponse{Code: 403}
	}
	s.screens.calls = nil
	wakeDesktop()
}
func (s *server) disconnect() error {
	if err := s.revoke(); err != nil {
		return err
	}
	s.resetScreens()
	s.resetCompanionLocked()
	return nil
}
func (s *server) shareFolder(c command) (any, error) {
	db := s.store.data
	if db.Device == nil || c.ID != db.Device.Hash || !folderIDPattern.MatchString(c.FolderID) {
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
	s.resetScreens()
	return struct{}{}, nil
}

func (s *server) nextScreen() any {
	out := struct {
		Epoch   string         `json:"epoch"`
		Shared  []string       `json:"shared"`
		Request *screenRequest `json:"request,omitempty"`
	}{Epoch: s.screens.epoch, Shared: append([]string{}, s.store.data.ScreenshotFolders...)}
	for _, call := range s.screens.calls {
		if !call.sent {
			call.sent = true
			out.Request = &call.request
			break
		}
	}
	return out
}
func (s *server) finishScreen(c command) {
	for i, call := range s.screens.calls {
		if call.request.Ticket == c.ID && call.sent && c.Response != nil {
			s.screens.calls = slices.Delete(s.screens.calls, i, i+1)
			call.done <- *c.Response
			return
		}
	}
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
		req.Operation = "start"
		req.SearchID = strings.ToLower(params.ID)
		req.FolderID = params.FolderID
		req.Query = strings.TrimSpace(params.Query)
		if !uuid.MatchString(req.SearchID) || !folderIDPattern.MatchString(req.FolderID) || len(req.Query) == 0 || len(req.Query) > 256 {
			http.Error(w, "invalid search", 400)
			return
		}
	case r.Method == "GET" && len(path) == 2 && path[0] == "search" && uuid.MatchString(path[1]):
		req.Operation = "status"
		req.SearchID = strings.ToLower(path[1])
	case r.Method == "DELETE" && len(path) == 2 && path[0] == "search" && uuid.MatchString(path[1]):
		req.Operation = "cancel"
		req.SearchID = strings.ToLower(path[1])
	case r.Method == "GET" && len(path) == 4 && path[0] == "search" && uuid.MatchString(path[1]) && path[2] == "results" && uuid.MatchString(path[3]):
		req.Operation = "image"
		req.SearchID = strings.ToLower(path[1])
		req.ResultID = strings.ToLower(path[3])
	default:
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
	if req.Operation == "start" && !slices.Contains(s.store.data.ScreenshotFolders, req.FolderID) {
		s.mu.Unlock()
		http.Error(w, "folder unavailable", 403)
		return
	}
	if len(s.screens.calls) >= 8 {
		s.mu.Unlock()
		http.Error(w, "Mac is busy", 429)
		return
	}
	epoch := s.screens.epoch
	req.Ticket = token()
	call := &pendingScreen{request: req, done: make(chan screenResponse, 1)}
	s.screens.calls = append(s.screens.calls, call)
	wakeDesktop()
	s.mu.Unlock()
	defer func() {
		s.mu.Lock()
		s.screens.calls = slices.DeleteFunc(s.screens.calls, func(p *pendingScreen) bool { return p == call })
		s.mu.Unlock()
	}()

	select {
	case res := <-call.done:
		s.mu.Lock()
		device = s.store.data.Device
		paired := device != nil && auth(r, device.Hash)
		current := s.screens.epoch == epoch
		s.mu.Unlock()
		if !paired {
			http.Error(w, "device not paired", 401)
			return
		}
		if !current {
			http.Error(w, "sharing changed", 403)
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
		if res.JPEG {
			w.Header().Set("Content-Type", "image/jpeg")
		} else {
			w.Header().Set("Content-Type", "application/json")
		}
		w.WriteHeader(res.Code)
		_, _ = w.Write(res.Body)
	case <-r.Context().Done():
	case <-time.After(10 * time.Second):
		http.Error(w, "Cloak is unavailable", 503)
	}
}
