import type { DetectedCodingTool } from "../types/cloak";
import type { CloakPlatform } from "./platform";

export type QuickstartStepId = "connect" | "verifySecret" | "inspectOutbound";
export type QuickstartShell = "powershell" | "bash";
export interface QuickstartStepMeta { id: QuickstartStepId; stepNumber: 1 | 2 | 3; shortTitle: string; title: string; }
export interface QuickstartBadgeState { completed: boolean; reduceMotion: boolean; showsAccentHalo: boolean; animatesShimmer: boolean; tooltip: string; accessibilityValue: string; }

export const QUICKSTART_STEPS: readonly QuickstartStepMeta[] = (
  [["connect", 1, "Connect", "Connect Your Coding Agent"], ["verifySecret", 2, "Intercept", "Verify Secret Interception"], ["inspectOutbound", 3, "Inspect", "Inspect What Was Sent Onward"]] as const
).map(([id, stepNumber, shortTitle, title]) => ({ id, stepNumber, shortTitle, title }));
export const FEATURED_CODING_AGENT_IDS: readonly string[] = ["claude-code", "antigravity", "codex", "opencode", "goose", "grok-build", "hermes"] as const;

export const getQuickstartBadgeState = (completed: boolean, reduceMotion: boolean): QuickstartBadgeState => ({
  completed, reduceMotion, showsAccentHalo: false, animatesShimmer: false,
  tooltip: completed ? "Coding-Agent Protection Quickstart (completed) — click to review or re-run checks." : "Protect Claude Code, Antigravity & ChatGPT (5-min check)",
  accessibilityValue: completed ? "Completed" : "Quickstart available",
});
export const defaultQuickstartShell = (platform: CloakPlatform): QuickstartShell => (platform === "windows" ? "powershell" : "bash");
export const selectFeaturedCodingTools = (tools: DetectedCodingTool[]): DetectedCodingTool[] => {
  const byId = new Map<string, DetectedCodingTool>();
  for (const t of tools) if (!byId.has(t.id)) byId.set(t.id, t);
  return FEATURED_CODING_AGENT_IDS.map((id) => byId.get(id)).filter((t): t is DetectedCodingTool => Boolean(t));
};
const psVars = (vars: Array<[string, string]>) => vars.map(([k, v]) => `$env:${k} = "${v}"`).join("\n");
export const claudeCodeEnvSnippet = (port = 8742, shell: QuickstartShell = "powershell", apiKey = "<cloak-app-key>") => {
  const v: Array<[string, string]> = [["ANTHROPIC_BASE_URL", `http://127.0.0.1:${port}`], ["ANTHROPIC_API_KEY", apiKey], ["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"]];
  return shell === "powershell" ? `${psVars(v)}\nclaude` : `${v.map(([k, val]) => `${k}=${val} \\`).join("\n")}\nclaude`;
};
export const openAICompatibleEnvSnippet = (port = 8742, shell: QuickstartShell = "powershell", apiKey = "<cloak-app-key>") =>
  shell === "powershell" ? psVars([["OPENAI_BASE_URL", `http://127.0.0.1:${port}/v1`], ["OPENAI_API_KEY", apiKey]]) : `export OPENAI_BASE_URL=http://127.0.0.1:${port}/v1\nexport OPENAI_API_KEY=${apiKey}`;
export const syntheticSecretCheckSnippet = (port = 8742, shell: QuickstartShell = "powershell", apiKey = "<cloak-app-key>"): string => {
  const body = `{"model":"claude-sonnet-4-6","max_tokens":64,"messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"demo_1","content":"STRIPE_KEY=${"sk_live_" + "CloakDemoSyntheticKey00001"}\\nAWS_ACCESS_KEY_ID=${"AKIA" + "IOSFODNN7EXAMPLE"}"},{"type":"text","text":"Debug checkout."}]}]}`;
  return shell === "powershell"
    ? `$body = '${body}'\nInvoke-WebRequest -Method Post -Uri "http://127.0.0.1:${port}/v1/messages" \`\n  -Headers @{ "x-api-key" = "${apiKey}"; "anthropic-version" = "2023-06-01" } \`\n  -ContentType "application/json" -Body $body -SkipHttpErrorCheck`
    : `curl -i http://127.0.0.1:${port}/v1/messages \\\n  -H "x-api-key: ${apiKey}" \\\n  -H "anthropic-version: 2023-06-01" \\\n  -H "content-type: application/json" \\\n  -d '${body}'`;
};
