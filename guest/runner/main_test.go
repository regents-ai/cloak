package main

import (
	"os"
	"path/filepath"
	"reflect"
	"testing"
)

func TestBuildPiArgsLoadsGuardAndSoLPi(t *testing.T) {
	dir := t.TempDir()
	guard := filepath.Join(dir, "cloak-session-guard.ts")
	solPi := filepath.Join(dir, "sol-pi-index.ts")
	if err := os.WriteFile(guard, []byte("export default function() {}\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(solPi, []byte("export default function() {}\n"), 0o600); err != nil {
		t.Fatal(err)
	}

	got := buildPiArgs(dir, "/workspace", "test-model", "sess-123", solPi)
	want := []string{
		"/workspace",
		"pi",
		"--provider", "cloak",
		"--model", "test-model",
		"--mode", "json",
		"--session-id", "sess-123",
		"-e", guard,
		"-e", solPi,
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("buildPiArgs mismatch:\n got: %#v\nwant: %#v", got, want)
	}
}

func TestBuildPiArgsSkipsAbsentOptionalExtensions(t *testing.T) {
	dir := t.TempDir()
	got := buildPiArgs(dir, "/workspace", "test-model", "sess-123", filepath.Join(dir, "missing.ts"))
	want := []string{
		"/workspace",
		"pi",
		"--provider", "cloak",
		"--model", "test-model",
		"--mode", "json",
		"--session-id", "sess-123",
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("buildPiArgs mismatch:\n got: %#v\nwant: %#v", got, want)
	}
}

func TestEnsureCopiesDirIdempotentOnRestart(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "cloak-runner")
	if err := ensureCopiesDir(dir); err != nil {
		t.Fatalf("first ensureCopiesDir failed: %v", err)
	}
	if err := ensureCopiesDir(dir); err != nil {
		t.Fatalf("second ensureCopiesDir on restart failed: %v", err)
	}
	info, err := os.Stat(dir)
	if err != nil || !info.IsDir() {
		t.Fatalf("expected directory at %s: %v", dir, err)
	}
}

func TestResetRunDirClearsStaleSessionFolder(t *testing.T) {
	root := t.TempDir()
	session := "12345678-1234-1234-1234-1234567890ab"
	stale := filepath.Join(root, session)
	if err := os.MkdirAll(stale, 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(stale, "models.json"), []byte("{}"), 0o600); err != nil {
		t.Fatal(err)
	}
	folder, err := resetRunDir(root, session)
	if err != nil {
		t.Fatalf("resetRunDir failed: %v", err)
	}
	if folder != stale {
		t.Fatalf("unexpected folder %q != %q", folder, stale)
	}
	if _, err := os.Stat(folder); !os.IsNotExist(err) {
		t.Fatalf("expected stale folder removed, got err=%v", err)
	}
	if _, err := resetRunDir(root, "../escape"); err == nil {
		t.Fatal("expected invalid session id to be rejected")
	}
}
