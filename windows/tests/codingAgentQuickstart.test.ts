import test from "node:test";
import assert from "node:assert/strict";

import {
  FEATURED_CODING_AGENT_IDS,
  QUICKSTART_STEPS,
  claudeCodeEnvSnippet,
  defaultQuickstartShell,
  getQuickstartBadgeState,
  openAICompatibleEnvSnippet,
  selectFeaturedCodingTools,
  syntheticSecretCheckSnippet,
} from "../src/lib/codingAgentQuickstart.ts";
import type { DetectedCodingTool } from "../src/types/cloak.ts";

test("quickstart badge state stays calm and static regardless of completion or reduce-motion", () => {
  const active = getQuickstartBadgeState(false, false);
  assert.equal(active.showsAccentHalo, false);
  assert.equal(active.animatesShimmer, false);
  assert.equal(active.accessibilityValue, "Quickstart available");

  const reduced = getQuickstartBadgeState(false, true);
  assert.equal(reduced.showsAccentHalo, false);
  assert.equal(reduced.animatesShimmer, false);

  const done = getQuickstartBadgeState(true, false);
  assert.equal(done.showsAccentHalo, false);
  assert.equal(done.animatesShimmer, false);
  assert.equal(done.accessibilityValue, "Completed");
  assert.match(done.tooltip, /completed/i);
});

test("quickstart exposes 3 sequential steps and 7 featured coding agent IDs", () => {
  assert.deepEqual(
    QUICKSTART_STEPS.map((s) => s.shortTitle),
    ["Connect", "Intercept", "Inspect"]
  );
  assert.deepEqual(FEATURED_CODING_AGENT_IDS, [
    "claude-code",
    "antigravity",
    "codex",
    "opencode",
    "goose",
    "grok-build",
    "hermes",
  ]);
});

test("selectFeaturedCodingTools preserves canonical order and filters non-featured tools", () => {
  const sample: DetectedCodingTool[] = [
    { id: "cursor", name: "Cursor", path: "C:\\Cursor.exe", wired: false, wsl: false },
    { id: "goose", name: "Goose", path: "C:\\goose.exe", wired: false, wsl: false },
    { id: "claude-code", name: "Claude Code", path: "C:\\claude.exe", wired: true, wsl: false },
    { id: "codex", name: "ChatGPT", path: "C:\\codex.exe", wired: false, wsl: true },
    { id: "antigravity", name: "Antigravity", path: "C:\\Antigravity.exe", wired: false, wsl: false },
  ];
  const ordered = selectFeaturedCodingTools(sample);
  assert.deepEqual(
    ordered.map((t) => t.id),
    ["claude-code", "antigravity", "codex", "goose"]
  );
});

test("env and synthetic secret check snippets respect custom port and platform shell", () => {
  assert.equal(defaultQuickstartShell("windows"), "powershell");
  assert.equal(defaultQuickstartShell("linux"), "bash");
  assert.equal(defaultQuickstartShell("macos"), "bash");

  const psClaude = claudeCodeEnvSnippet(9123, "powershell");
  assert.match(psClaude, /\$env:ANTHROPIC_BASE_URL = "http:\/\/127\.0\.0\.1:9123"/);
  assert.match(psClaude, /CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC/);

  const bashOpenAi = openAICompatibleEnvSnippet(9123, "bash");
  assert.match(bashOpenAi, /export OPENAI_BASE_URL=http:\/\/127\.0\.0\.1:9123\/v1/);

  const expectedStripe = "sk_live_" + "CloakDemoSyntheticKey00001";
  const expectedAws = "AKIA" + "IOSFODNN7EXAMPLE";
  const psSecret = syntheticSecretCheckSnippet(9123, "powershell");
  assert.match(psSecret, /http:\/\/127\.0\.0\.1:9123\/v1\/messages/);
  assert.match(psSecret, /Invoke-WebRequest/);
  assert.ok(psSecret.includes(`STRIPE_KEY=${expectedStripe}`));
  assert.ok(psSecret.includes(`AWS_ACCESS_KEY_ID=${expectedAws}`));

  const bashSecret = syntheticSecretCheckSnippet(9123, "bash");
  assert.match(bashSecret, /curl -i http:\/\/127\.0\.0\.1:9123\/v1\/messages/);
});
