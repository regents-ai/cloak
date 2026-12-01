package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"strings"
)

type fxResult struct {
	Output      string       `json:"output"`
	FinalOutput string       `json:"final_output"`
	ExitCode    int          `json:"exit_code"`
	Model       string       `json:"model"`
	SessionID   string       `json:"session_id"`
	Steps       int          `json:"steps"`
	ToolCalls   []fxToolCall `json:"tool_calls"`
	Error       string       `json:"error"`
}

type fxToolCall struct {
	Name          string           `json:"name"`
	Status        string           `json:"status"`
	Path          string           `json:"path"`
	CommandResult *fxCommandResult `json:"command_result"`
}

type fxCommandResult struct {
	Command string `json:"command"`
}

// translateFxOutput converts `fx ask --json` output into PiEvent-compatible JSON
// Lines frames (`tool_execution_start` + `message_end`) so Cloak's host UI
// (`PiEvent.swift`) renders steps, final answers, and CloakDoor refusal messages
// without changing the host protocol.
func translateFxOutput(raw []byte) (sessionID string, frames [][]byte, ok bool) {
	trimmed := bytes.TrimSpace(raw)
	if len(trimmed) == 0 {
		return "", nil, false
	}
	// If any banner line preceded the JSON object, locate the final JSON line.
	if trimmed[0] != '{' {
		lines := bytes.Split(trimmed, []byte("\n"))
		for i := len(lines) - 1; i >= 0; i-- {
			cand := bytes.TrimSpace(lines[i])
			if len(cand) > 0 && cand[0] == '{' {
				trimmed = cand
				break
			}
		}
	}
	var res fxResult
	if err := json.Unmarshal(trimmed, &res); err != nil {
		return "", nil, false
	}

	for _, tc := range res.ToolCalls {
		toolName, args := mapFxTool(tc)
		ev, err := json.Marshal(map[string]any{
			"type":     "tool_execution_start",
			"toolName": toolName,
			"args":     args,
		})
		if err == nil {
			frames = append(frames, ev)
		}
	}

	if res.ExitCode == 0 && res.Error == "" {
		text := res.FinalOutput
		if text == "" {
			text = res.Output
		}
		ev, err := json.Marshal(map[string]any{
			"type": "message_end",
			"message": map[string]any{
				"role":       "assistant",
				"stopReason": "stop",
				"content": []map[string]any{
					{"type": "text", "text": text},
				},
			},
		})
		if err == nil {
			frames = append(frames, ev)
		}
		return res.SessionID, frames, true
	}

	errMsg := formatFxErrorForPiEvent(res.Error, res.Output)
	ev, err := json.Marshal(map[string]any{
		"type": "message_end",
		"message": map[string]any{
			"role":         "assistant",
			"stopReason":   "error",
			"errorMessage": errMsg,
		},
	})
	if err == nil {
		frames = append(frames, ev)
	}
	return res.SessionID, frames, true
}

func mapFxTool(tc fxToolCall) (string, map[string]any) {
	args := map[string]any{}
	switch tc.Name {
	case "shell":
		if tc.CommandResult != nil && tc.CommandResult.Command != "" {
			args["command"] = tc.CommandResult.Command
		}
		return "bash", args
	case "read_file":
		if tc.Path != "" {
			args["path"] = tc.Path
		}
		return "read", args
	case "edit_file":
		if tc.Path != "" {
			args["path"] = tc.Path
		}
		return "edit", args
	case "write_file":
		if tc.Path != "" {
			args["path"] = tc.Path
		}
		return "write", args
	default:
		if tc.Path != "" {
			args["path"] = tc.Path
		}
		return tc.Name, args
	}
}

// formatFxErrorForPiEvent wraps fx's error text into the `NNN: {"message":"..."}`
// envelope parsed by `PiEvent.sentence` on the Mac host.
func formatFxErrorForPiEvent(errField, output string) string {
	msg := strings.TrimSpace(errField)
	if msg == "" {
		msg = strings.TrimSpace(output)
	}
	if msg == "" {
		return "500: {\"message\":\"fx task failed\"}"
	}
	// Strip fx's leading `API access denied · HTTP 403 · cloak_refused: ` prefix
	// when present so Cloak's TaskCard shows the clean CloakDoor sentence.
	if idx := strings.Index(msg, ": "); idx > 0 && strings.Contains(msg[:idx], "HTTP ") {
		msg = strings.TrimSpace(msg[idx+2:])
	}
	encoded, err := json.Marshal(map[string]string{"message": msg})
	if err != nil {
		return fmt.Sprintf("500: {\"message\":%q}", msg)
	}
	return "403: " + string(encoded)
}
