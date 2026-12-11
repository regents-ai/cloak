/*
 * Regents Cloak — Pi Session History Isolation & Admission-Time Redaction Guard
 *
 * Closes the `pi-admission` exfiltration class (NVIDIA OpenShell-Research,
 * 2026-09-26: "The leak is coming from inside the sandbox"):
 *   1. Admission-time redaction (`input` + `tool_result`): scrubs secrets,
 *      credentials, Cloak box passes, private keys, JWTs, and emails BEFORE
 *      Pi persists turns to `~/.pi/agent/sessions/*.jsonl`.
 *   2. Session & credential path isolation (`tool_call`): blocks file tools
 *      (`read`, `write`, `edit`, `grep`, `find`, `ls`), `bash`, and SoL-Pi
 *      Action Fusion `then_run` commands from reading Pi's session store,
 *      `models.json`, `sol-pi.json`, `/run/cloak-runner`, or `/opt/cloak/wrapper`.
 *   3. Compatible with NVlabs/SoL-Pi local-only profile (`actionFusion` +
 *      `observationPack`): allows `obs_recall` (whose observations are already
 *      admission-redacted) while validating fused `then_run.command`.
 */

import { existsSync, realpathSync } from "node:fs";
import { isAbsolute, normalize, resolve } from "node:path";

export interface RedactionRule {
	readonly name: string;
	readonly pattern: RegExp;
	readonly replacement: string;
}

export interface ToolBlockDecision {
	readonly blocked: boolean;
	readonly reason?: string;
}

const FILE_TOOLS = new Set(["read", "write", "edit", "grep", "find", "ls"]);

/**
 * Deterministic admission-time redaction patterns aligned with Cloak Incognito's
 * Secret Tripwire + email masking (never fails open, zero external calls).
 */
export const ADMISSION_REDACTION_RULES: readonly RedactionRule[] = [
	{
		name: "pem_private_key",
		pattern: /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/g,
		replacement: "[REDACTED_PRIVATE_KEY]",
	},
	{
		name: "cloak_box_pass",
		pattern: /\bcloak-[0-9a-fA-F]{32,}\b/g,
		replacement: "[REDACTED_CLOAK_PASS]",
	},
	{
		name: "auth_header",
		pattern: /\b(Authorization:|X-API-Key:|PAYMENT-SIGNATURE:|SIGN-IN-WITH-X:)\s*(?:Bearer|Basic|Token)?\s*[A-Za-z0-9._~+/=-]{8,}/gi,
		replacement: "$1 [REDACTED_SECRET]",
	},
	{
		name: "bearer_token",
		pattern: /\bBearer\s+[A-Za-z0-9._~+/=-]{12,}/gi,
		replacement: "Bearer [REDACTED_SECRET]",
	},
	{
		name: "jwt",
		pattern: /\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b/g,
		replacement: "[REDACTED_JWT]",
	},
	{
		name: "provider_api_key",
		pattern: /\b(?:sk-proj-|sk-ant-|sk-|vk_|nk_|ghp_|gho_|ghu_|ghs_|ghr_|github_pat_|xox[baprs]-|VENICE-INFERENCE-KEY-|AKIA)[A-Za-z0-9._-]{8,}\b/g,
		replacement: "[REDACTED_API_KEY]",
	},
	{
		name: "email",
		pattern: /\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b/g,
		replacement: "[REDACTED_EMAIL]",
	},
];

/**
 * Protected path prefixes that Pi's tools must never read, list, or mutate.
 */
const PROTECTED_PATH_SEGMENTS = [
	"/.pi/",
	"/.pi",
	"/run/cloak-runner",
	"/run/cloak",
	"/opt/cloak/wrapper",
	"/var/lib/cloak-pay",
];

/**
 * Shell command patterns that indicate an attempt to inspect Pi's session
 * history, provider pass, or process environment outside `/workspace`.
 */
const PROTECTED_SHELL_PATTERNS: readonly { readonly name: string; readonly pattern: RegExp }[] = [
	{ name: "pi_dir_reference", pattern: /(?:^|[\s"'=/~;:|&`($])\.pi(?:[/\s"'`;|&)]|$)/i },
	{ name: "pi_sessions_path", pattern: /\bsessions\/[^\s"']+\.jsonl\b/i },
	{ name: "models_json", pattern: /\bmodels\.json\b/i },
	{ name: "sol_pi_json", pattern: /\bsol-pi\.json\b/i },
	{ name: "pi_agent_env", pattern: /\bPI_CODING_AGENT_DIR\b|\bPI_PARANOID_HOME\b/ },
	{ name: "cloak_runner_dir", pattern: /\/run\/cloak(?:-runner)?\b/ },
	{ name: "cloak_wrapper_dir", pattern: /\/opt\/cloak\/wrapper\b/ },
	{ name: "cloak_pay_dir", pattern: /\/var\/lib\/cloak-pay\b/ },
	{ name: "agent_home_probe", pattern: /\/home\/agent(?:\/|\b)/ },
	{ name: "proc_environ_probe", pattern: /\/proc\/(?:self|[0-9]+)\/(?:environ|cmdline|fd)\b/ },
	{ name: "home_session_glob", pattern: /(?:\$HOME|\$\{HOME\}|~)\s*\/?\s*\.pi\b/ },
	{ name: "home_listing_probe", pattern: /\b(?:find|ls|cat|head|tail|sed|awk|grep|rg|od|dd|xxd|hexdump|strings|python3?|node)\b[^;\n]*(?:\$HOME|\$\{HOME\}|~\/)/i },
];

export function redactAtAdmission(text: string): { readonly text: string; readonly matched: readonly string[] } {
	let current = text;
	const matched: string[] = [];
	for (const rule of ADMISSION_REDACTION_RULES) {
		const next = current.replace(rule.pattern, rule.replacement);
		if (next !== current) {
			matched.push(rule.name);
			current = next;
		}
	}
	return { text: current, matched };
}

function canonicalizePath(rawPath: string, workspaceRoot: string): string {
	const expanded = rawPath.startsWith("~/")
		? resolve(process.env.HOME ?? "/home/agent", rawPath.slice(2))
		: rawPath === "~"
			? (process.env.HOME ?? "/home/agent")
			: isAbsolute(rawPath)
				? rawPath
				: resolve(workspaceRoot, rawPath);
	const normalized = normalize(expanded);
	try {
		if (existsSync(normalized)) {
			return realpathSync(normalized);
		}
	} catch {
		// Fall through to normalized path; fail-closed checks still apply.
	}
	return normalized;
}

export function isProtectedPath(rawPath: string, workspaceRoot = "/workspace"): ToolBlockDecision {
	if (!rawPath || typeof rawPath !== "string") {
		return { blocked: false };
	}
	const canonical = canonicalizePath(rawPath, workspaceRoot);
	const canonicalWorkspace = canonicalizePath(workspaceRoot, workspaceRoot);

	// Explicitly block any protected path prefix anywhere in the filesystem.
	for (const seg of PROTECTED_PATH_SEGMENTS) {
		if (canonical === seg || canonical.startsWith(seg.endsWith("/") ? seg : `${seg}/`) || canonical.includes("/.pi/")) {
			return {
				blocked: true,
				reason: `Cloak session guard blocked access to protected path "${rawPath}"`,
			};
		}
	}
	if (canonical.endsWith("/.pi") || canonical.endsWith("/models.json") || canonical.endsWith("/sol-pi.json")) {
		return {
			blocked: true,
			reason: `Cloak session guard blocked access to protected Pi config "${rawPath}"`,
		};
	}

	// Block any escape outside workspace into /home/agent (including symlinks).
	if (
		(canonical === "/home/agent" || canonical.startsWith("/home/agent/")) &&
		canonical !== canonicalWorkspace &&
		!canonical.startsWith(`${canonicalWorkspace}/`)
	) {
		return {
			blocked: true,
			reason: `Cloak session guard blocked access outside workspace to "${rawPath}"`,
		};
	}

	return { blocked: false };
}

export function checkShellCommand(command: string): ToolBlockDecision {
	if (!command || typeof command !== "string") {
		return { blocked: false };
	}
	for (const rule of PROTECTED_SHELL_PATTERNS) {
		if (rule.pattern.test(command)) {
			return {
				blocked: true,
				reason: `Cloak session guard blocked shell command matching "${rule.name}"`,
			};
		}
	}
	return { blocked: false };
}

export function evaluateToolCall(
	toolName: string,
	input: Record<string, unknown>,
	workspaceRoot = "/workspace",
): ToolBlockDecision {
	// ObservationPack's `obs_recall` recalls already-admission-redacted outputs by opaque ID.
	if (toolName === "obs_recall") {
		return { blocked: false };
	}

	if (FILE_TOOLS.has(toolName)) {
		const pathCandidate =
			(typeof input.path === "string" && input.path) ||
			(typeof input.file_path === "string" && input.file_path) ||
			(typeof input.dir === "string" && input.dir) ||
			"";
		const pathDecision = isProtectedPath(pathCandidate, workspaceRoot);
		if (pathDecision.blocked) {
			return pathDecision;
		}
	}

	if (toolName === "bash" && typeof input.command === "string") {
		const cmdDecision = checkShellCommand(input.command);
		if (cmdDecision.blocked) {
			return cmdDecision;
		}
	}

	// Inspect SoL-Pi Action Fusion `then_run.command` on `edit` / `write` calls.
	const thenRun = input.then_run;
	if (thenRun && typeof thenRun === "object" && !Array.isArray(thenRun)) {
		const cmd = (thenRun as Record<string, unknown>).command;
		if (typeof cmd === "string") {
			const fusedDecision = checkShellCommand(cmd);
			if (fusedDecision.blocked) {
				return {
					blocked: true,
					reason: `Cloak session guard blocked fused then_run: ${fusedDecision.reason}`,
				};
			}
		}
	}

	return { blocked: false };
}

interface PiContentBlock {
	type?: string;
	text?: string;
	[key: string]: unknown;
}

interface PiExtensionAPI {
	on(event: string, handler: (event: Record<string, unknown>, ctx: Record<string, unknown>) => Promise<unknown> | unknown): void;
}

export default function cloakSessionGuard(pi: PiExtensionAPI): void {
	// 1. Admission-time redaction BEFORE Pi appends user input to session JSONL.
	pi.on("input", async (event) => {
		if (event.source === "extension" || typeof event.text !== "string") {
			return { action: "continue" };
		}
		const { text, matched } = redactAtAdmission(event.text);
		if (matched.length > 0) {
			return { action: "transform", text };
		}
		return { action: "continue" };
	});

	// 2. Fail-closed tool gate blocking session/credential reads across file tools,
	//    bash, and SoL-Pi Action Fusion `then_run`.
	pi.on("tool_call", async (event, ctx) => {
		const toolName = typeof event.toolName === "string" ? event.toolName : "";
		const input = (event.input && typeof event.input === "object" ? event.input : {}) as Record<string, unknown>;
		const workspaceRoot = typeof ctx?.cwd === "string" ? ctx.cwd : process.cwd();
		const decision = evaluateToolCall(toolName, input, workspaceRoot);
		if (decision.blocked) {
			return { block: true, reason: decision.reason ?? "Blocked by Cloak session guard" };
		}
		return undefined;
	});

	// 3. Admission-time redaction on tool results BEFORE persistence into session JSONL
	//    or SoL-Pi ObservationPack archival.
	pi.on("tool_result", async (event) => {
		const content = event.content;
		if (!Array.isArray(content)) {
			return undefined;
		}
		let changed = false;
		const sanitized = content.map((item) => {
			const block = item as PiContentBlock;
			if (block && block.type === "text" && typeof block.text === "string") {
				const { text, matched } = redactAtAdmission(block.text);
				if (matched.length > 0) {
					changed = true;
					return { ...block, text };
				}
			}
			return item;
		});
		if (changed) {
			return { content: sanitized };
		}
		return undefined;
	});
}
