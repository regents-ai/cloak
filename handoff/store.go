package main
import (
	"bytes"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"
)
const (
	maxBody          = 1 << 20
	maxQueuedBytes   = 8 << 20
	maxPairedDevices = 8
	storageAAD       = "cloak-phone-handoff-v1"
)
var uuid = regexp.MustCompile("^(?i:[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12})$")
func strict(r io.Reader, dest any) error {
	d := json.NewDecoder(r)
	d.DisallowUnknownFields()
	if err := d.Decode(dest); err != nil {
		return err
	}
	if err := d.Decode(new(any)); err != io.EOF {
		return errors.New("expected one JSON value")
	}
	return nil
}
type message struct {
	ID       string  `json:"id"`
	ParentID *string `json:"parentID,omitempty"`
	Role     string  `json:"role"`
	Text     string  `json:"text"`
	Model    *string `json:"model,omitempty"`
}
type transfer struct {
	ID       string    `json:"id"`
	ThreadID string    `json:"threadID"`
	Title    string    `json:"title"`
	Messages []message `json:"messages"`
}
// Swift and JavaScript spell the same UUID with different casing.
func (t transfer) fingerprint() string {
	t.ID, t.ThreadID = strings.ToLower(t.ID), strings.ToLower(t.ThreadID)
	t.Messages = append([]message(nil), t.Messages...)
	for i := range t.Messages {
		m := &t.Messages[i]
		m.ID = strings.ToLower(m.ID)
		if m.ParentID != nil {
			id := strings.ToLower(*m.ParentID)
			m.ParentID = &id
		}
	}
	canonical, _ := json.Marshal(t)
	return digest(string(canonical))
}
func (t transfer) valid() bool {
	if !uuid.MatchString(t.ID) || !uuid.MatchString(t.ThreadID) || len([]rune(t.Title)) > 512 || len(t.Messages) == 0 || len(t.Messages) > 512 {
		return false
	}
	seen, last := make(map[string]bool), ""
	for i, m := range t.Messages {
		id := strings.ToLower(m.ID)
		if !uuid.MatchString(id) || seen[id] || strings.TrimSpace(m.Text) == "" || (m.Model != nil && len(*m.Model) > 512) ||
			(m.Role != "user" && m.Role != "assistant") || (i == 0 && m.ParentID != nil) ||
			(i > 0 && (m.ParentID == nil || !strings.EqualFold(*m.ParentID, last))) {
			return false
		}
		last, seen[id] = id, true
	}
	b, err := json.Marshal(t)
	return err == nil && len(b) <= maxBody
}
type device struct {
	Name         string
	Hash         string
	PublicKey    string   `json:"publicKey,omitempty"`
	DeviceKind   string   `json:"deviceKind,omitempty"`
	Capabilities []string `json:"capabilities,omitempty"`
}
func (d device) effectiveKind() string {
	if d.DeviceKind != "" {
		return d.DeviceKind
	}
	return "phone"
}
func (d device) effectiveCapabilities() []string {
	if len(d.Capabilities) > 0 {
		return append([]string(nil), d.Capabilities...)
	}
	return append([]string(nil), defaultMeshCapabilities...)
}
type disk struct {
	Device            *device
	Devices           []device `json:"devices,omitempty"`
	ScreenshotFolders []string `json:",omitempty"`
	Inbox             []transfer
	Outbox            []transfer
	Seen              map[string]string
	Approvals         []approvalRecord `json:",omitempty"`
	GuardianBundle    *guardianBundle  `json:",omitempty"`
	TailscaleOrigin   string           `json:"tailscaleOrigin,omitempty"`
	Fingerprint       string           `json:"fingerprint,omitempty"`
}
func (d disk) pairedDevices() []device {
	out, seen := make([]device, 0, len(d.Devices)+1), make(map[string]bool, len(d.Devices)+1)
	if d.Device != nil {
		out, seen[d.Device.Hash] = append(out, *d.Device), true
	}
	for _, dev := range d.Devices {
		if !seen[dev.Hash] {
			out, seen[dev.Hash] = append(out, dev), true
		}
	}
	return out
}
func (d disk) hasDeviceHash(hash string) bool {
	for _, dev := range d.pairedDevices() {
		if hash != "" && dev.Hash == hash {
			return true
		}
	}
	return false
}
func (d *disk) addDevice(dev device) {
	all, replaced := d.pairedDevices(), false
	for i := range all {
		if all[i].Hash == dev.Hash {
			all[i], replaced = dev, true
			break
		}
	}
	if !replaced {
		all = append(all, dev)
	}
	d.Devices = all
	if d.Device == nil || d.Device.Hash == dev.Hash {
		first := all[0]
		d.Device = &first
	}
}
func (d *disk) removeDevice(hash string) bool {
	all := d.pairedDevices()
	next := make([]device, 0, len(all))
	for _, dev := range all {
		if dev.Hash != hash {
			next = append(next, dev)
		}
	}
	if len(next) == len(all) {
		return false
	}
	d.Devices, d.Device = next, nil
	if len(next) > 0 {
		first := next[0]
		d.Device = &first
	}
	return true
}
type storage struct {
	path        string
	aead        cipher.AEAD
	fingerprint string
	data        disk
}
func openStorage(path string, key []byte) (*storage, error) {
	if len(key) != 32 {
		return nil, errors.New("missing device storage key")
	}
	b, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	a, err := cipher.NewGCMWithRandomNonce(b)
	if err != nil {
		return nil, err
	}
	fpSum := sha256.Sum256(append([]byte("cloak-companion-public-fp-v1:"), key...))
	s := &storage{path: path, aead: a, fingerprint: hex.EncodeToString(fpSum[:8]), data: disk{Seen: map[string]string{}}}
	blob, err := os.ReadFile(path)
	if os.IsNotExist(err) {
		return s, nil
	}
	if err != nil {
		return nil, err
	}
	plain, err := a.Open(nil, nil, blob, []byte(storageAAD))
	if err != nil {
		return nil, errors.New("cannot open existing handoff storage")
	}
	if err := strict(bytes.NewReader(plain), &s.data); err != nil {
		return nil, err
	}
	if s.data.Seen == nil {
		s.data.Seen = map[string]string{}
	}
	return s, nil
}
func (s *storage) save(next disk) error {
	plain, err := json.Marshal(next)
	if err != nil {
		return err
	}
	dir := filepath.Dir(s.path)
	if err = os.MkdirAll(dir, 0700); err != nil {
		return err
	}
	f, err := os.CreateTemp(dir, ".phone-")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	if _, err = f.Write(s.aead.Seal(nil, nil, plain, []byte(storageAAD))); err == nil {
		err = f.Sync()
	}
	if closeErr := f.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		return err
	}
	if err = os.Rename(f.Name(), s.path); err != nil {
		return err
	}
	s.data = next
	return nil
}
func digest(s string) string { h := sha256.Sum256([]byte(s)); return hex.EncodeToString(h[:]) }
func token() string {
	b := make([]byte, 32)
	if _, err := rand.Read(b); err != nil {
		panic(err)
	}
	return base64.RawURLEncoding.EncodeToString(b)
}
func validToken(s string) bool {
	b, err := base64.RawURLEncoding.DecodeString(s)
	return err == nil && len(b) == 32 && base64.RawURLEncoding.EncodeToString(b) == s
}
func remove(q []transfer, id string) []transfer {
	out := make([]transfer, 0, len(q))
	for _, t := range q {
		if !strings.EqualFold(t.ID, id) {
			out = append(out, t)
		}
	}
	return out
}
func push(q []transfer, t transfer) ([]transfer, error) {
	for _, v := range q {
		if strings.EqualFold(v.ID, t.ID) {
			if t.fingerprint() != v.fingerprint() {
				return nil, errors.New("transfer ID already used")
			}
			return q, nil
		}
	}
	q = append(append([]transfer{}, q...), t)
	b, _ := json.Marshal(q)
	if len(q) > 32 || len(b) > maxQueuedBytes {
		return nil, errors.New("receive waiting chats before sending more")
	}
	return q, nil
}
func validName(s string) bool {
	return len(strings.TrimSpace(s)) > 0 && len(s) <= 128 && !strings.ContainsAny(s, "\r\n")
}
type pending struct {
	device
	InviteHash string
	Until      time.Time
}
type service struct {
	store      *storage
	desktop    string
	inviteHash string
	until      time.Time
	pending    *pending
}
func (s *service) revoke() error {
	if err := s.store.save(disk{Seen: map[string]string{}, TailscaleOrigin: s.store.data.TailscaleOrigin, Fingerprint: s.store.data.Fingerprint}); err != nil {
		return err
	}
	s.pending, s.inviteHash = nil, ""
	return nil
}
func (s *service) issue() (string, error) {
	if len(s.store.data.pairedDevices()) >= maxPairedDevices {
		return "", fmt.Errorf("maximum paired devices reached")
	}
	a := token()
	s.inviteHash, s.until, s.pending = digest(a), time.Now().Add(5*time.Minute), nil
	return a, nil
}
