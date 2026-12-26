import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";

import {
  agentPrimaryActionLabel,
  agentSavedConfirmation,
  agentStageLabel,
  agentStaleConflictMessage,
  installedBuiltInAgentModels,
  isAgentActivePhase,
  isNewerAgentSnapshot,
  isStaleProposalError,
  recommendedBuiltInDownload,
  selectBuiltInAgentModel,
} from "../src/lib/agentUi.ts";
import type { GgufModelStatusDto } from "../src/types/cloak.ts";

const WINDOWS_ROOT = path.resolve(import.meta.dirname, "..");

function makeModel(overrides: Partial<GgufModelStatusDto>): GgufModelStatusDto {
  return {
    id: "qwen4-mini",
    name: "Qwen4 Mini",
    filename: "qwen4-mini.gguf",
    downloadGb: 4.5,
    ramGb: 8,
    summary: "Built-in local model",
    installed: false,
    recommended: false,
    downloadedBytes: 0,
    totalBytes: 4_500_000_000,
    hasVisionMmproj: false,
    ...overrides,
  };
}

test("Cloak Agent active phase and observed stage labels never fabricate token arrival", () => {
  assert.equal(isAgentActivePhase("running"), true);
  assert.equal(isAgentActivePhase("stopping"), true);
  assert.equal(isAgentActivePhase("finishing_save"), true);
  assert.equal(isAgentActivePhase("review"), false);
  assert.equal(isAgentActivePhase("ready"), false);

  assert.equal(
    agentStageLabel({ phase: "running", progressStage: "starting_model", progressDetail: null }, true),
    "Starting model",
  );
  assert.equal(
    agentStageLabel({ phase: "running", progressStage: "reading_file", progressDetail: "Reading index.md" }),
    "Reading index.md",
  );
  assert.equal(
    agentStageLabel({ phase: "stopping", progressStage: "waiting_for_model", progressDetail: "Waiting" }),
    "Stopping",
  );
  assert.equal(
    agentStageLabel({ phase: "finishing_save", progressStage: null, progressDetail: null }),
    "Finishing save",
  );
});

test("Temporary project UX copy and stale conflict wording match spec", () => {
  assert.equal(
    agentPrimaryActionLabel({ isSampleProject: true, messages: [] }),
    "Check version",
  );
  assert.equal(
    agentPrimaryActionLabel({
      isSampleProject: true,
      messages: [{ id: "1", role: "user", text: "hi", sourcesRead: [], createdAt: "" }],
    }),
    "Run",
  );
  assert.equal(
    agentPrimaryActionLabel({ isSampleProject: false, messages: [] }),
    "Run",
  );
  assert.equal(
    agentSavedConfirmation("index.md", true),
    "Saved index.md on this device. Cloak didn’t publish the site.",
  );
  assert.equal(
    agentSavedConfirmation("README.md", false),
    "Saved README.md on this device.",
  );
  assert.equal(
    agentStaleConflictMessage("index.md"),
    "Someone edited index.md. Check it again before saving.",
  );
  assert.equal(isStaleProposalError({ lastErrorCode: "stale_file" }), true);
  assert.equal(isStaleProposalError({ lastErrorCode: "limit_exceeded" }), false);
});

test("isNewerAgentSnapshot enforces monotonic (generation, revision) ordering", () => {
  assert.equal(isNewerAgentSnapshot(null, { generation: 1, revision: 0 }), true);
  assert.equal(
    isNewerAgentSnapshot({ generation: 2, revision: 5 }, { generation: 2, revision: 4 }),
    false,
  );
  assert.equal(
    isNewerAgentSnapshot({ generation: 2, revision: 5 }, { generation: 2, revision: 5 }),
    true,
  );
  assert.equal(
    isNewerAgentSnapshot({ generation: 2, revision: 5 }, { generation: 2, revision: 6 }),
    true,
  );
  assert.equal(
    isNewerAgentSnapshot({ generation: 3, revision: 1 }, { generation: 2, revision: 99 }),
    false,
  );
  assert.equal(
    isNewerAgentSnapshot({ generation: 2, revision: 99 }, { generation: 3, revision: 0 }),
    true,
  );
});

test("Cloak Agent built-in local model selection ignores uninstalled and non-runnable models", () => {
  const m1 = makeModel({ id: "a", name: "Model A", installed: true, recommended: false });
  const m2 = makeModel({ id: "b", name: "Model B", installed: true, recommended: true });
  const m3 = makeModel({ id: "c", name: "Model C", installed: false, recommended: true });
  const m4 = makeModel({ id: "d", name: "Model D", installed: false, recommended: false });

  assert.equal(installedBuiltInAgentModels([m1, m2, m3]).length, 2);
  assert.equal(selectBuiltInAgentModel([m1, m2, m3], "Model A")?.id, "a");
  assert.equal(selectBuiltInAgentModel([m1, m2, m3], "missing")?.id, "b");
  assert.equal(selectBuiltInAgentModel([m3, m4], null), null);
  assert.equal(recommendedBuiltInDownload([m3, m4])?.id, "c");
});

test("AgentView and ChatView expose stable test IDs, Chat default, and zero fail-closed copy", () => {
  const agentSrc = readFileSync(path.resolve(WINDOWS_ROOT, "src/views/AgentView.tsx"), "utf8");
  const chatSrc = readFileSync(path.resolve(WINDOWS_ROOT, "src/views/ChatView.tsx"), "utf8");
  const readGpui = (rel: string) => readFileSync(path.resolve(WINDOWS_ROOT, "..", rel), "utf8");
  const gpuiFiles = {
    chat: readGpui("desktop/crates/cloak-desktop/src/spheres/chat.rs"),
    savedWork: readGpui("desktop/crates/cloak-desktop/src/spheres/chat/saved_work.rs"),
    review: readGpui("desktop/crates/cloak-desktop/src/spheres/chat/review.rs"),
    sidebar: readGpui("desktop/crates/cloak-desktop/src/spheres/chat/sidebar.rs"),
    projects: readGpui("desktop/crates/cloak-desktop/src/spheres/local/knowledge_rollback.rs"),
    types: readGpui("desktop/crates/cloak-desktop-service/src/domains/workspace_agent/types.rs"),
  };

  for (const id of [
    "agent.project.sample",
    "agent.project.choose",
    "agent.project.confirm",
    "agent.run.start",
    "agent.run.stop",
    "agent.review.diff.toggle",
    "agent.review.discard",
    "agent.review.apply",
    "agent.review.recheck",
    "agent.session.clear",
  ]) {
    assert.ok(agentSrc.includes(id), `AgentView.tsx missing identifier ${id}`);
  }

  for (const [src, label, id] of [
    [gpuiFiles.projects, "knowledge_rollback.rs", "project-create-active-btn"],
    [gpuiFiles.chat, "chat.rs", "chat-folder-browse-btn"],
    [gpuiFiles.chat, "chat.rs", "chat-folder-grant-submit"],
    [gpuiFiles.chat, "chat.rs", "chat-mode-ask"],
    [gpuiFiles.chat, "chat.rs", "chat-mode-agent"],
    [gpuiFiles.savedWork, "saved_work.rs", "chat-send-btn"],
    [gpuiFiles.savedWork, "saved_work.rs", "chat-stop-run-"],
    [gpuiFiles.review, "review.rs", "chat-review-toggle-exact-diff"],
    [gpuiFiles.review, "review.rs", "chat-review-discard"],
    [gpuiFiles.review, "review.rs", "chat-review-apply"],
    [gpuiFiles.review, "review.rs", "chat-review-again"],
    [gpuiFiles.sidebar, "sidebar.rs", "chat-sidebar-new"],
  ] as const) {
    assert.ok(src.includes(id), `GPUI ${label} missing identifier ${id}`);
  }

  assert.ok(chatSrc.includes('useState<"chat" | "agent">("chat")'), "ChatView must default to chat");
  assert.ok(chatSrc.includes("chat.tab.chat") && chatSrc.includes("chat.tab.agent"));
  assert.match(gpuiFiles.types, /#\[default\]\s*Ask,/, "GPUI ChatMode must default to Ask");

  const forbidden = /fail[- ]closed|failing closed/i;
  assert.equal(forbidden.test(agentSrc), false, "AgentView.tsx must not use fail-closed jargon");
  for (const [name, src] of Object.entries(gpuiFiles)) {
    if (name === "types") continue;
    assert.equal(forbidden.test(src), false, `GPUI ${name} must not use fail-closed jargon`);
  }
});
