import type { DetectedCodingTool } from "../types/cloak";
import type { CloakPlatform } from "./platform";

export type QuickstartStepId = "connect" | "verifySecret" | "inspectOutbound";
export type QuickstartShell = "powershell" | "bash";
export interface QuickstartStepMeta { id: QuickstartStepId; stepNumber: 1 | 2 | 3; shortTitle: string; title: string; }
export interface QuickstartBadgeState { completed: boolean; reduceMotion: boolean; showsAccentHalo: boolean; animatesShimmer: boolean; tooltip: string; accessibilityValue: string; }

export const QUICKSTART_STEPS: readonly QuickstartStepMeta[] = [
  { id: "connect", stepNumber: 1, shortTitle: "Connect", title: "Connect Your Coding Agent" },
  { id: "verifySecret", stepNumber: 2, shortTitle: "Intercept", title: "Verify Secret Interception" },
  { id: "inspectOutbound", stepNumber: 3, shortTitle: "Inspect", title: "Inspect What Was Sent Onward" },
] as const;

export const FEATURED_CODING_AGENT_IDS: readonly string[] = ["claude-code", "antigravity", "codex", "opencode", "goose", "grok-build"] as const;

export const getQuickstartBadgeState = (completed: boolean, reduceMotion: boolean): QuickstartBadgeState => ({
  completed, reduceMotion, showsAccentHalo: false, animatesShimmer: false,
  tooltip: completed ? "Coding-Agent Protection Quickstart (completed) — click to review or re-run checks." : "Protect Claude Code, Antigravity & ChatGPT (5-min check)",
  accessibilityValue: completed ? "Completed" : "Quickstart available",
});

export const defaultQuickstartShell = (platform: CloakPlatform): QuickstartShell => platform === "windows" ? "powershell" : "bash";

export function selectFeaturedCodingTools(tools: DetectedCodingTool[]): DetectedCodingTool[] {
  const byId = new Map<string, DetectedCodingTool>();
  for (const t of tools) if (!byId.has(t.id)) byId.set(t.id, t);
  return FEATURED_CODING_AGENT_IDS.flatMap((id) => { const m = byId.get(id); return m ? [m] : []; });
}

export const claudeCodeEnvSnippet = (port = 8742, shell: QuickstartShell = "powershell", apiKey = "<cloak-app-key>") =>
  shell === "powershell"
    ? `$env:ANTHROPIC_BASE_URL = "http://127.0.0.1:${port}"\n$env:ANTHROPIC_API_KEY = "${apiKey}"\n$env:CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC = "1"\nclaude`
    : `ANTHROPIC_BASE_URL=http://127.0.0.1:${port} \\\nANTHROPIC_API_KEY=${apiKey} \\\nCLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \\\nclaude`;

export const openAICompatibleEnvSnippet = (port = 8742, shell: QuickstartShell = "powershell", apiKey = "<cloak-app-key>") =>
  shell === "powershell"
    ? `$env:OPENAI_BASE_URL = "http://127.0.0.1:${port}/v1"\n$env:OPENAI_API_KEY = "${apiKey}"`
    : `export OPENAI_BASE_URL=http://127.0.0.1:${port}/v1\nexport OPENAI_API_KEY=${apiKey}`;

export function syntheticSecretCheckSnippet(port = 8742, shell: QuickstartShell = "powershell", apiKey = "<cloak-app-key>"): string {
  const syntheticStripe = "sk_live_" + "CloakDemoSyntheticKey00001";
  const syntheticAws = "AKIA" + "IOSFODNN7EXAMPLE";
  const jsonBody = `{"model":"claude-sonnet-4-6","max_tokens":64,"messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"demo_1","content":"STRIPE_KEY=${syntheticStripe}\\nAWS_ACCESS_KEY_ID=${syntheticAws}"},{"type":"text","text":"Debug checkout."}]}]}`;
  return shell === "powershell"
    ? `$body = '${jsonBody}'\nInvoke-WebRequest -Method Post -Uri "http://127.0.0.1:${port}/v1/messages" \`\n  -Headers @{ "x-api-key" = "${apiKey}"; "anthropic-version" = "2023-06-01" } \`\n  -ContentType "application/json" -Body $body -SkipHttpErrorCheck`
    : `curl -i http://127.0.0.1:${port}/v1/messages \\\n  -H "x-api-key: ${apiKey}" \\\n  -H "anthropic-version: 2023-06-01" \\\n  -H "content-type: application/json" \\\n  -d '${jsonBody}'`;
}
