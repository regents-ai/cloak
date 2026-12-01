package main

import (
	"encoding/json"
	"reflect"
	"strings"
	"testing"
)

func TestBuildFxArgsWithoutAndWithResume(t *testing.T) {
	got := buildFxArgs("/workspace", "test-model", "")
	want := []string{
		"/workspace",
		"fx", "ask",
		"--full-access",
		"--provider", "cloak",
		"--model", "test-model",
		"--json",
		"--no-color",
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("buildFxArgs (fresh) mismatch:\n got: %#v\nwant: %#v", got, want)
	}

	gotResume := buildFxArgs("/workspace", "test-model", "z9MYyZMmcNGj")
	wantResume := append(want, "--resume", "z9MYyZMmcNGj")
	if !reflect.DeepEqual(gotResume, wantResume) {
		t.Fatalf("buildFxArgs (resume) mismatch:\n got: %#v\nwant: %#v", gotResume, wantResume)
	}
}

func TestTranslateFxOutputToolCallAndAnswer(t *testing.T) {
	raw := []byte(`{"output":"Done: hello-from-tool","final_output":"Done: hello-from-tool","exit_code":0,"model":"cloak-test-model","session_id":"z9MYyZMmcNGj","steps":1,"tool_calls":[{"name":"shell","status":"success","command_result":{"command":"echo hello-from-tool"}}]}`)
	sid, frames, ok := translateFxOutput(raw)
	if !ok {
		t.Fatal("expected translateFxOutput ok=true")
	}
	if sid != "z9MYyZMmcNGj" {
		t.Fatalf("unexpected session id %q", sid)
	}
	if len(frames) != 2 {
		t.Fatalf("expected 2 frames (step + answer), got %d", len(frames))
	}

	var step map[string]any
	if err := json.Unmarshal(frames[0], &step); err != nil {
		t.Fatal(err)
	}
	if step["type"] != "tool_execution_start" || step["toolName"] != "bash" {
		t.Fatalf("unexpected step frame: %s", frames[0])
	}
	args, _ := step["args"].(map[string]any)
	if args["command"] != "echo hello-from-tool" {
		t.Fatalf("unexpected step args: %#v", args)
	}

	var end map[string]any
	if err := json.Unmarshal(frames[1], &end); err != nil {
		t.Fatal(err)
	}
	msg, _ := end["message"].(map[string]any)
	if end["type"] != "message_end" || msg["stopReason"] != "stop" {
		t.Fatalf("unexpected answer frame: %s", frames[1])
	}
}

func TestTranslateFxOutputDoorRefusalError(t *testing.T) {
	raw := []byte(`{"output":"API access denied · HTTP 403 · cloak_refused: Blocked by Cloak Privacy Shield: API key detected.\n","final_output":"","exit_code":1,"model":"cloak-test-model","session_id":"XV2vqhvfvpcV","steps":0,"tool_calls":[]}`)
	_, frames, ok := translateFxOutput(raw)
	if !ok || len(frames) != 1 {
		t.Fatalf("expected 1 error frame, got ok=%v len=%d", ok, len(frames))
	}
	var end map[string]any
	if err := json.Unmarshal(frames[0], &end); err != nil {
		t.Fatal(err)
	}
	msg, _ := end["message"].(map[string]any)
	errMsg, _ := msg["errorMessage"].(string)
	if msg["stopReason"] != "error" || !strings.Contains(errMsg, "Blocked by Cloak Privacy Shield") {
		t.Fatalf("unexpected error frame: %s", frames[0])
	}
}
