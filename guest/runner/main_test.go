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
