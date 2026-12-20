import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import {
  resolveConnectedAppsPill,
  resolveIncognitoHero,
  resolveTrayModelSlot,
} from "../src/lib/trayPanelState.ts";

const WINDOWS_ROOT = path.resolve(import.meta.dirname, "..");
const REPO_ROOT = path.resolve(WINDOWS_ROOT, "..");

test("resolveIncognitoHero formats localhost:<port> cleanly and gives one authoritative status", () => {
  assert.deepEqual(
    resolveIncognitoHero({ doorPaused: false, doorState: "open", port: 8742, torRunning: false, torStarting: false, needsAttention: false }),
    { isOn: true, statusLabel: "On", tone: "ready", hostDisplay: "localhost:8742" },
  );
  assert.deepEqual(
    resolveIncognitoHero({ doorPaused: false, doorState: "open", port: 18742, torRunning: true, torStarting: false, needsAttention: false }),
    { isOn: true, statusLabel: "On · Tor", tone: "ready", hostDisplay: "localhost:18742" },
  );
  assert.deepEqual(
    resolveIncognitoHero({ doorPaused: true, doorState: "open", port: 8742, torRunning: true, torStarting: false, needsAttention: false }),
    { isOn: false, statusLabel: "Paused", tone: "attention", hostDisplay: "localhost:8742" },
  );
  assert.deepEqual(
    resolveIncognitoHero({ doorPaused: false, doorState: "refused", port: 8742, torRunning: false, torStarting: false, needsAttention: false }),
    { isOn: true, statusLabel: "Port 8742 in use", tone: "attention", hostDisplay: "localhost:8742" },
  );
  assert.deepEqual(
    resolveIncognitoHero({ doorPaused: false, doorState: "open", port: 8742, torRunning: false, torStarting: true, needsAttention: false }),
    { isOn: true, statusLabel: "Starting Tor…", tone: "working", hostDisplay: "localhost:8742" },
  );
  assert.deepEqual(
    resolveIncognitoHero({ doorPaused: false, doorState: "closed", port: 8742, torRunning: false, torStarting: false, needsAttention: false }),
    { isOn: true, statusLabel: "Off", tone: "off", hostDisplay: "localhost:8742" },
  );
});

test("resolveTrayModelSlot hides idle models, surfaces loaded/loading, and offers CTA only when 0 models installed", () => {
  assert.deepEqual(
    resolveTrayModelSlot({
      running: false, catalogLoaded: true, installedModelCount: 2,
      hasActiveDownload: false, hasExternalLocalServer: false, hasModelStop: false,
    }),
    { kind: "idleHidden" },
  );
  assert.deepEqual(
    resolveTrayModelSlot({
      running: false, catalogLoaded: true, installedModelCount: 0,
      hasActiveDownload: false, hasExternalLocalServer: false, hasModelStop: false,
    }),
    { kind: "emptyNeedsFirstModel" },
  );
  assert.deepEqual(
    resolveTrayModelSlot({
      running: false, catalogLoaded: true, installedModelCount: 0,
      hasActiveDownload: true, hasExternalLocalServer: false, hasModelStop: false,
    }),
    { kind: "idleHidden" },
  );
  assert.deepEqual(
    resolveTrayModelSlot({
      running: false, catalogLoaded: true, installedModelCount: 0,
      hasActiveDownload: false, hasExternalLocalServer: true, hasModelStop: false,
    }),
    { kind: "idleHidden" },
  );
  assert.deepEqual(
    resolveTrayModelSlot({
      running: false, catalogLoaded: true, installedModelCount: 0,
      hasActiveDownload: false, hasExternalLocalServer: false, hasModelStop: true,
    }),
    { kind: "idleHidden" },
  );
  assert.deepEqual(
    resolveTrayModelSlot({
      loadingModelName: "Qwen3 8B", running: false, catalogLoaded: true, installedModelCount: 1,
      hasActiveDownload: false, hasExternalLocalServer: false, hasModelStop: false,
    }),
    { kind: "loading", name: "Qwen3 8B" },
  );
  assert.deepEqual(
    resolveTrayModelSlot({
      running: true, runningModelName: "Qwen3 8B", workingMemoryGb: 5.4, catalogLoaded: true, installedModelCount: 1,
      hasActiveDownload: false, hasExternalLocalServer: false, hasModelStop: false,
    }),
    { kind: "loaded", name: "Qwen3 8B", detail: "~5.4 GB in memory" },
  );
  assert.deepEqual(
    resolveTrayModelSlot({
      running: true, runningModelName: "Qwen3 8B", workingMemoryGb: null, catalogLoaded: true, installedModelCount: 1,
      hasActiveDownload: false, hasExternalLocalServer: false, hasModelStop: false,
    }),
    { kind: "loaded", name: "Qwen3 8B", detail: "Loaded in memory" },
  );
});

test("resolveConnectedAppsPill never emits a duplicate Paused pill", () => {
  assert.equal(resolveConnectedAppsPill(true, 0), null);
  assert.equal(resolveConnectedAppsPill(true, 4), null);
  assert.equal(resolveConnectedAppsPill(false, 0), null);
  assert.deepEqual(resolveConnectedAppsPill(false, 1), { text: "1 grant", tone: "green" });
  assert.deepEqual(resolveConnectedAppsPill(false, 3), { text: "3 grants", tone: "green" });
});

test("3-OS menu bar redesign invariants hold in TrayPanelWindow.tsx and MenuPanel.swift", () => {
  const traySrc = fs.readFileSync(path.join(WINDOWS_ROOT, "src/windows/TrayPanelWindow.tsx"), "utf8");
  assert.doesNotMatch(traySrc, /traypanel-ask|Ask Cloak…/, "Ask Cloak text input must be removed from TrayPanelWindow");
  assert.doesNotMatch(traySrc, /127\.0\.0\.1:\$\{port\}\s*·/, "Truncated 127.0.0.1:<port> · mode string must be removed");
  assert.doesNotMatch(traySrc, /useAppVersion\("0\.11\.[012345]"\)/, "Stale fallback version must be updated to 0.11.6");
  assert.match(traySrc, /useAppVersion\("0\.11\.6"\)/);
  assert.doesNotMatch(traySrc, /\bselect-none\b/, "TrayPanelWindow must never block text selection");
  assert.match(traySrc, /label="Cloak Incognito"/, "Hero On/Off switch must be present in TrayPanelWindow");
  assert.match(traySrc, /disabled=\{!state(?:\s*\|\|\s*savePause\.busy)?\}/, "Hero On/Off switch must wait for initial IPC state on cold wake");
  assert.match(traySrc, /animate-pulse\s+motion-reduce:animate-none/, "Loading pulse dot must respect reduced motion");
  assert.match(traySrc, /Download your first local model/, "0-model CTA must be present in TrayPanelWindow");
  assert.match(traySrc, /resolveConnectedAppsPill/, "Connected Apps must delegate pill state so Paused is never duplicated");
  assert.doesNotMatch(traySrc, /text:\s*"Paused"/, "TrayPanelWindow must not attach a duplicate Paused pill");

  const macSrc = fs.readFileSync(path.join(REPO_ROOT, "app/Sources/RegentsCloak/MenuPanel.swift"), "utf8");
  assert.doesNotMatch(macSrc, /QuickDraftField|Ask Cloak…/, "Ask Cloak text input must be removed from MenuPanel.swift");
  assert.doesNotMatch(macSrc, /127\.0\.0\.1:\\\(door\.port\)\s*·/, "Truncated 127.0.0.1:<port> · mode string must be removed");
  assert.doesNotMatch(macSrc, /statusRow\("Model"/, "Dead Model Off status row must be removed from MenuPanel.swift");
  assert.match(macSrc, /AppRequestsSwitch\(/, "App requests toggle must be present in MenuPanel.swift");
  assert.match(macSrc, /IncognitoSwitch\(/, "Cloak Incognito toggle must be present in MenuPanel.swift");
  assert.match(macSrc, /Download your first local model/, "0-model CTA must be present in MenuPanel.swift");
  assert.match(macSrc, /CloakMenuPanelPresentation\.externalAppsPill/, "External Apps must delegate pill state so Paused is never duplicated");
  assert.doesNotMatch(macSrc, /pill:\s*settings\.doorPaused/, "External Apps must not render a duplicate Paused pill");
});
