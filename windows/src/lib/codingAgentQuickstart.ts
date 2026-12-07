/**
 * Pure, testable helpers for Cloak's non-blocking 3-step Coding-Agent Protection
 * Quickstart (`app/Sources/CloakChat/CodingAgentQuickstart.swift` parity).
 */

import type { DetectedCodingTool } from "../types/cloak";
import type { CloakPlatform } from "./platform";

export type QuickstartStepId = "connect" | "verifySecret" | "inspectOutbound";
export type QuickstartShell = "powershell" | "bash";

export interface QuickstartStepMeta {
  id: QuickstartStepId;
  stepNumber: 1 | 2 | 3;
  shortTitle: string;
  title: string;
}

export const QUICKSTART_STEPS: readonly QuickstartStepMeta[] = [
  {
    id: "connect",
    stepNumber: 1,
    shortTitle: "Connect",
    title: "Connect Your Coding Agent",
  },
  {
    id: "verifySecret",
    stepNumber: 2,
    shortTitle: "Intercept",
    title: "Verify Secret Interception",
  },
  {
    id: "inspectOutbound",
    stepNumber: 3,
    shortTitle: "Inspect",
    title: "Inspect What Was Sent Onward",
  },
] as const;

/** Core coding-agent CLI tool IDs featured in Step 1 (`CodingAgentQuickstart.featuredToolIDs`). */
export const FEATURED_CODING_AGENT_IDS: readonly string[] = [
  "claude-code",
  "codex",
  "opencode",
  "goose",
  "grok-build",
] as const;

export interface QuickstartBadgeState {
  completed: boolean;
  reduceMotion: boolean;
  showsAccentHalo: boolean;
  animatesShimmer: boolean;
  tooltip: string;
  accessibilityValue: string;
}

/**
 * Deterministic visual presentation state for the Chat-bar quickstart shield icon.
 * - Incomplete + motion allowed -> ambient accent halo + subtle periodic sheen sweep.
 * - Incomplete + reduce motion -> static accent halo with zero motion.
 * - Completed -> quiet shield-check icon with shimmer completely off.
 */
export function getQuickstartBadgeState(
  completed: boolean,
  reduceMotion: boolean
): QuickstartBadgeState {
  return {
    completed,
    reduceMotion,
    showsAccentHalo: !completed,
    animatesShimmer: !completed && !reduceMotion,
    tooltip: completed
      ? "Coding-Agent Protection Quickstart (completed) — click to review or re-run checks."
      : "Protect Claude Code & Codex (5-min check)",
    accessibilityValue: completed ? "Completed" : "Quickstart available",
  };
}

/** Default shell flavor for copyable snippets on the active platform. */
export function defaultQuickstartShell(platform: CloakPlatform): QuickstartShell {
  return platform === "windows" ? "powershell" : "bash";
}

/** Filters `detect_coding_tools` output to the 5 featured CLIs in canonical Mac order. */
export function selectFeaturedCodingTools(tools: DetectedCodingTool[]): DetectedCodingTool[] {
  const byId = new Map<string, DetectedCodingTool>();
  for (const tool of tools) {
    if (!byId.has(tool.id)) byId.set(tool.id, tool);
  }
  const ordered: DetectedCodingTool[] = [];
  for (const id of FEATURED_CODING_AGENT_IDS) {
    const match = byId.get(id);
    if (match) ordered.push(match);
  }
  return ordered;
}

/** Ready-to-paste environment snippet for Claude Code (Anthropic Messages API). */
export function claudeCodeEnvSnippet(
  port = 8742,
  shell: QuickstartShell = "powershell",
  apiKey = "<cloak-app-key>"
): string {
  if (shell === "powershell") {
    return [
      `$env:ANTHROPIC_BASE_URL = "http://127.0.0.1:${port}"`,
      `$env:ANTHROPIC_API_KEY = "${apiKey}"`,
      `$env:CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC = "1"`,
      `claude`,
    ].join("\n");
  }
  return [
    `ANTHROPIC_BASE_URL=http://127.0.0.1:${port} \\`,
    `ANTHROPIC_API_KEY=${apiKey} \\`,
    `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \\`,
    `claude`,
  ].join("\n");
}

/** Ready-to-paste environment snippet for OpenAI-compatible CLIs (Codex, OpenCode, Goose, Grok). */
export function openAICompatibleEnvSnippet(
  port = 8742,
  shell: QuickstartShell = "powershell",
  apiKey = "<cloak-app-key>"
): string {
  if (shell === "powershell") {
    return [
      `$env:OPENAI_BASE_URL = "http://127.0.0.1:${port}/v1"`,
      `$env:OPENAI_API_KEY = "${apiKey}"`,
    ].join("\n");
  }
  return [
    `export OPENAI_BASE_URL=http://127.0.0.1:${port}/v1`,
    `export OPENAI_API_KEY=${apiKey}`,
  ].join("\n");
}

/**
 * Safe synthetic secret-interception command hitting CloakDoor's Anthropic `/v1/messages`
 * endpoint so users can watch Cloak hard-block credentials locally (`0 bytes sent`).
 */
export function syntheticSecretCheckSnippet(
  port = 8742,
  shell: QuickstartShell = "powershell",
  apiKey = "<cloak-app-key>"
): string {
  // Dynamically assembled synthetic canaries so source never contains real-looking tokens.
  const syntheticStripe = "sk_live_" + "CloakDemoSyntheticKey00001";
  const syntheticAws = "AKIA" + "IOSFODNN7EXAMPLE";
  const jsonBody = `{"model":"claude-sonnet-4-6","max_tokens":64,"messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"demo_1","content":"STRIPE_KEY=${syntheticStripe}\\nAWS_ACCESS_KEY_ID=${syntheticAws}"},{"type":"text","text":"Debug checkout."}]}]}`;

  if (shell === "powershell") {
    return [
      `$body = '${jsonBody}'`,
      `Invoke-WebRequest -Method Post -Uri "http://127.0.0.1:${port}/v1/messages" \``,
      `  -Headers @{ "x-api-key" = "${apiKey}"; "anthropic-version" = "2023-06-01" } \``,
      `  -ContentType "application/json" -Body $body -SkipHttpErrorCheck`,
    ].join("\n");
  }
  return [
    `curl -i http://127.0.0.1:${port}/v1/messages \\`,
    `  -H "x-api-key: ${apiKey}" \\`,
    `  -H "anthropic-version: 2023-06-01" \\`,
    `  -H "content-type: application/json" \\`,
    `  -d '${jsonBody}'`,
  ].join("\n");
}
