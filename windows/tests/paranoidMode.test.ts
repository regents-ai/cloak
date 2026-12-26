import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";

const REPO_ROOT = path.resolve(import.meta.dirname, "..", "..");
const readRepo = (rel: string) => fs.readFileSync(path.join(REPO_ROOT, rel), "utf8");

test("Paranoid Mode 1-click toggle, hard locks, and prerequisite checks are wired in Settings and Firewall", () => {
  const general = readRepo("windows/src/views/GeneralView.tsx");
  assert.match(general, /id="settings-connections"/);
  assert.match(general, /title="Paranoid Mode"/);
  assert.match(general, /Locked to Anonymous Cloud \(Tor\) while Paranoid Mode is on\./);
  assert.match(general, /disabled:\s*Boolean\(state\.paranoidModeEnabled\)/);
  assert.match(general, /Automatic prerequisite checks/);
  assert.match(general, /zkAPI Sealed VM is currently available only on macOS/);
  assert.match(general, /Locked on while Paranoid Mode is on\./);

  const firewall = readRepo("windows/src/views/AppsFirewallView.tsx");
  assert.match(firewall, /Locked to Review before sending while Paranoid Mode is on\./);
  assert.match(firewall, /disabled:\s*paranoidLocked \|\| state\.securityProfile === "anonCloud"/);

  const ipc = readRepo("windows/src/lib/ipc.ts");
  assert.match(ipc, /setParanoidMode:\s*\(enabled:\s*boolean\).*rpc\("set_paranoid_mode"/);
});

test("Paranoid Mode live local-first abstract consultation is wired in Chat without stale closures", () => {
  const chat = readRepo("windows/src/views/ChatView.tsx");
  assert.match(chat, /Consult Remote \(Abstract\)/);
  assert.match(chat, /prepare_live_consultation/);
  assert.match(chat, /ParanoidConsultationModal/);

  const details = readRepo("windows/src/components/ChatTurnDetails.tsx");
  assert.match(details, /export function ParanoidConsultationModal/);
  assert.match(details, /What stays on this device/);
  assert.match(details, /Exact scrubbed prompt leaving over Tor/);
  assert.match(details, /tokenReductionPct/);
  assert.match(details, /Remaining identifying risk/);
});

test("Paranoid Mode public docs and UI contain zero banned internal jargon", () => {
  const banned = /fail[\s-]?closed|failing\s+closed/i;
  for (const rel of [
    "docs/paranoid-mode.md",
    "windows/src/views/GeneralView.tsx",
    "windows/src/components/ChatTurnDetails.tsx",
    "desktop/crates/cloak-desktop/src/spheres/settings/tabs_primary.rs",
    "desktop/crates/cloak-desktop/src/spheres/settings/tabs_system.rs",
    "desktop/crates/cloak-desktop/src/spheres/chat/cloud_review.rs",
    "desktop/crates/cloak-desktop/src/spheres/chat/details.rs",
  ]) {
    const content = readRepo(rel);
    assert.equal(banned.test(content), false, `Found banned jargon in ${rel}`);
  }
});
