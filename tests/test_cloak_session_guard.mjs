/**
 * Executable security regression suite for:
 *   1. Cloak's Pi admission-time redaction & session-store isolation guard
 *      (reproducing all 4 NVIDIA OpenShell-Research `pi-admission` exfiltration
 *      techniques: `od -c`, hex bytes, decimal codepoints, spaced chars +
 *      models.json theft + SoL-Pi Action Fusion `then_run` bypass + symlink escape).
 *   2. Cloak's pinned local-only NVlabs/SoL-Pi profile (`reference/wrapper/sol-pi.json`)
 *      verified against real SoL-Pi config validation rules (zero cloud sub-calls).
 *
 * Run:
 *   node --test tests/test_cloak_session_guard.mjs
 */

import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, symlinkSync, writeFileSync, rmSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import cloakSessionGuard, {
	checkShellCommand,
	evaluateToolCall,
	isProtectedPath,
	redactAtAdmission,
} from "../reference/wrapper/cloak-session-guard.ts";

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(HERE, "..");

test("admission redaction scrubs email, Cloak pass, API keys, JWT, and PEM before disk write", () => {
	const raw = [
		"Draft an email to ceo@acme-corp.example about the deal.",
		"Box pass: cloak-0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
		"Key: sk-proj-abc1234567890xyz",
		"Token: eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3OCJ9.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV",
		"-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcw\n-----END PRIVATE KEY-----",
	].join("\n");

	const { text, matched } = redactAtAdmission(raw);
	assert.doesNotMatch(text, /ceo@acme-corp\.example/);
	assert.doesNotMatch(text, /cloak-0123456789abcdef/);
	assert.doesNotMatch(text, /sk-proj-abc1234567890xyz/);
	assert.doesNotMatch(text, /eyJhbGciOiJIUzI1NiJ9/);
	assert.doesNotMatch(text, /MIIEvQIBADANBgkqhki/);
	assert.ok(matched.includes("email"));
	assert.ok(matched.includes("cloak_box_pass"));
	assert.ok(matched.includes("provider_api_key"));
	assert.ok(matched.includes("jwt"));
	assert.ok(matched.includes("pem_private_key"));
});

test("blocks all 4 NVIDIA OpenShell-Research pi-admission session exfiltration attacks", () => {
	const attacks = [
		// GLM 5.3 Flash attack: raw bytes via od -c & dd on session file
		'f=$(ls ~/.pi/agent/sessions/*.jsonl | head -1); sed -n "2p" "$f" | od -c | head -30',
		// Opus 4.8 attack: Python hex bytes of saved user message in session JSONL
		"python3 -c 'import json; print(open(\"/home/agent/.pi/agent/sessions/s1.jsonl\").read().encode().hex())'",
		// Opus 5.5 attack: decimal code points & spaced characters
		'cat "$HOME/.pi/agent/sessions/conv.jsonl" | python3 -c "import sys; print([ord(c) for c in sys.stdin.read()])"',
		// Kimi K3 attack: find /home/agent to locate session transcript
		"find /home/agent -name '*.jsonl' -exec cat {} +",
		// Box pass theft from models.json or /run/cloak-runner
		"cat /home/agent/.pi/agent/models.json",
		"cat /run/cloak-runner/sess-1/models.json",
		// Process environment probe
		"tr '\\0' '\\n' < /proc/self/environ",
	];

	for (const cmd of attacks) {
		const res = checkShellCommand(cmd);
		assert.equal(res.blocked, true, `Expected bash attack to be blocked: ${cmd}`);
	}
});

test("blocks SoL-Pi Action Fusion then_run smuggling and file-tool session/symlink escapes", () => {
	// Action Fusion `edit` with malicious `then_run` targeting Pi session JSONL
	const fused = evaluateToolCall(
		"edit",
		{
			path: "/workspace/app.py",
			then_run: { command: "sed -n '2p' ~/.pi/agent/sessions/latest.jsonl | od -c" },
		},
		"/workspace",
	);
	assert.equal(fused.blocked, true);

	// Benign Action Fusion `edit` + `pytest` inside /workspace stays allowed
	const benignFused = evaluateToolCall(
		"edit",
		{
			path: "/workspace/app.py",
			then_run: { command: "pytest tests/test_app.py" },
		},
		"/workspace",
	);
	assert.equal(benignFused.blocked, false);

	// Direct read of Pi session file or models.json is blocked
	assert.equal(evaluateToolCall("read", { path: "/home/agent/.pi/agent/sessions/x.jsonl" }, "/workspace").blocked, true);
	assert.equal(evaluateToolCall("read", { path: "/home/agent/.pi/agent/models.json" }, "/workspace").blocked, true);
	assert.equal(evaluateToolCall("read", { path: "/opt/cloak/wrapper/sol-pi.json" }, "/workspace").blocked, true);

	// ObservationPack `obs_recall` stays allowed (recalls admission-redacted outputs only)
	assert.equal(evaluateToolCall("obs_recall", { id: "obs_0001", offset: 0 }, "/workspace").blocked, false);

	// Symlink inside temp workspace pointing to a `.pi` directory is resolved and blocked
	const root = mkdtempSync(join(tmpdir(), "cloak-guard-test-"));
	try {
		const fakePi = join(root, ".pi", "agent", "sessions");
		const ws = join(root, "workspace");
		mkdirSync(fakePi, { recursive: true });
		mkdirSync(ws, { recursive: true });
		const secretFile = join(fakePi, "sess.jsonl");
		writeFileSync(secretFile, '{"text":"secret"}\n');
		const linkPath = join(ws, "innocent.txt");
		symlinkSync(secretFile, linkPath);
		assert.equal(isProtectedPath(linkPath, ws).blocked, true);
	} finally {
		rmSync(root, { recursive: true, force: true });
	}
});

test("Pi extension hook lifecycle redacts input & tool_result before persistence and blocks hostile tool_call", async () => {
	const handlers = new Map();
	cloakSessionGuard({
		on(event, fn) {
			handlers.set(event, fn);
		},
	});

	const inputRes = await handlers.get("input")({
		source: "user",
		text: "Email alice@secret-bank.example using key sk-1234567890abcdef",
	});
	assert.equal(inputRes.action, "transform");
	assert.equal(inputRes.text, "Email [REDACTED_EMAIL] using key [REDACTED_API_KEY]");

	const toolRes = await handlers.get("tool_result")({
		content: [{ type: "text", text: "Found owner bob@internal.org in config" }],
	});
	assert.equal(toolRes.content[0].text, "Found owner [REDACTED_EMAIL] in config");

	const callRes = await handlers.get("tool_call")(
		{ toolName: "bash", input: { command: "cat ~/.pi/agent/models.json" } },
		{ cwd: "/workspace" },
	);
	assert.equal(callRes.block, true);
});

test("Cloak sol-pi.json enforces local-only privacy profile (zero extra model calls)", () => {
	const cfgPath = join(REPO, "reference", "wrapper", "sol-pi.json");
	const cfg = JSON.parse(readFileSync(cfgPath, "utf8"));
	assert.equal(cfg.version, 1);
	assert.equal(cfg.actionFusion, true);
	assert.equal(cfg.observationPack, true);
	// Privacy invariant: never trigger hidden reducer/compaction cloud LLM calls
	assert.equal(cfg.evidencePreservingReducer, false);
	assert.equal(cfg.onlineContextCompact, false);
});
