import test from "node:test";
import assert from "node:assert/strict";
import {
  CLOUD_PROVIDER_GROUPS, CLOUD_PROVIDER_URLS, LOCAL_PILLARS, OPERATIONAL_SPHERES, SETTINGS_SPHERE_META, SETTINGS_TABS,
  allowedCloudTabsForProfile, localPillarsForPlatform, pillarForLocalPage, resolveCloudTab, resolveScreenRoute, sphereFullTitle, updatesPausedTitle,
} from "../src/lib/navigation.ts";
import { shortcutFor } from "../src/lib/shortcuts.ts";
import { IDLE_NETWORK_TELEMETRY, buildWavePath, formatCompactBytes, formatCompactRate, isPolicyAnomaly, sigilPresentation } from "../src/lib/networkTelemetry.ts";
import { cloudTabForRoute, evaluateCloudProviderState } from "../src/lib/cloudPickerState.ts";
import { isOutsideModalClick, shouldBlockModalDismiss } from "../src/lib/modalDismissGuard.ts";

test("operational rail spheres match the seven sections and bottom Settings layout", () => {
  assert.deepEqual(
    OPERATIONAL_SPHERES.map((s) => [s.id, s.railLabel, s.fullTitle]),
    [
      ["chat", "Chat", "Chat"],
      ["local", "Local", "Local"],
      ["cloud", "Cloud", "Cloud AI"],
      ["apps", "Apps", "Connected Apps"],
      ["privateFunds", "Private", "Private Funds"],
      ["localWork", "Work", "Local Work"],
      ["regents", "Regents", "Regents"],
    ],
  );
  assert.equal(SETTINGS_SPHERE_META.fullTitle, "Settings");
  assert.equal(sphereFullTitle("cloud"), "Cloud AI");
  assert.equal(sphereFullTitle("localWork"), "Local Work");
  assert.equal(sphereFullTitle("settings"), "Settings");
  assert.deepEqual(
    SETTINGS_TABS.map((t) => t.label),
    ["Preferences", "Status & Proofs", "Advanced", "Feedback"],
  );
});

test("Local pillars and sub-pages map cleanly without nested sidebars", () => {
  assert.deepEqual(
    LOCAL_PILLARS.map((p) => p.label),
    ["Models", "Swarm", "Files", "Voice & Media", "Inbox & Profile", "Secrets & SSH", "Offline Packs"],
  );
  assert.equal(pillarForLocalPage("models"), "models");
  assert.equal(pillarForLocalPage("swarm"), "swarm");
  assert.equal(pillarForLocalPage("library"), "files");
  assert.equal(pillarForLocalPage("websites"), "files");
  assert.equal(pillarForLocalPage("voice"), "voiceMedia");
  assert.equal(pillarForLocalPage("inbox"), "inboxProfile");
  assert.equal(pillarForLocalPage("aiProfile"), "inboxProfile");
  assert.equal(pillarForLocalPage("memoryProjects"), "inboxProfile");
  assert.equal(pillarForLocalPage("secretsBroker"), "secretsBroker");
  assert.equal(pillarForLocalPage("datasets"), "offlinePacks");
  assert.equal(pillarForLocalPage("archive"), "offlinePacks");
  assert.equal(pillarForLocalPage("localAccess"), "offlinePacks");
  assert.equal(pillarForLocalPage("overview"), "offlinePacks");
  assert.equal(localPillarsForPlatform("windows").find((p) => p.id === "voiceMedia")?.label, "Voice & Media");
  assert.equal(localPillarsForPlatform("linux").find((p) => p.id === "voiceMedia")?.label, "Translate");
});

test("Cloud AI tabs filter live by security profile", () => {
  assert.deepEqual(allowedCloudTabsForProfile("localOnly"), []);
  assert.deepEqual(allowedCloudTabsForProfile("anonCloud"), ["wallets", "zkapi"]);
  assert.deepEqual(
    allowedCloudTabsForProfile("privateCloud"),
    [
      "wallets", "near", "phala", "blackthorn", "boundless", "venice", "surplus", "pearl",
      "prime_inference", "openrouter", "engy", "deepinfra", "akashml", "malibu", "gray",
      "chutes", "orbio", "opengradient", "zkapi",
    ],
  );
  assert.equal(resolveCloudTab("gray", "anonCloud"), "wallets");
  assert.equal(resolveCloudTab("gray", "privateCloud"), "gray");
  assert.equal(resolveCloudTab("malibu", "anonCloud"), "wallets");
  assert.equal(resolveCloudTab("malibu", "privateCloud"), "malibu");
  assert.equal(resolveCloudTab("pearl", "anonCloud"), "wallets");
  assert.equal(resolveCloudTab("pearl", "privateCloud"), "pearl");
  assert.equal(resolveCloudTab("orbio", "anonCloud"), "wallets");
  assert.equal(resolveCloudTab("orbio", "privateCloud"), "orbio");
  assert.equal(resolveCloudTab("near", "anonCloud"), "wallets");
  assert.equal(resolveCloudTab("opengradient", "anonCloud"), "wallets");
  assert.equal(resolveCloudTab("prime_inference", "anonCloud"), "wallets");
  assert.equal(resolveCloudTab("openrouter", "anonCloud"), "wallets");
  assert.equal(resolveCloudTab("zkapi", "anonCloud"), "zkapi");
  assert.equal(resolveCloudTab("surplus", "privateCloud"), "surplus");
  assert.deepEqual(CLOUD_PROVIDER_GROUPS.map((g) => g.label), ["Anonymous & Unlinkable", "Encrypted & Attested", "Zero-Retention & Oblivious", "Direct & Gateway"]);
  for (const g of CLOUD_PROVIDER_GROUPS) {
    for (const id of g.providers) assert.match(CLOUD_PROVIDER_URLS[id], /^https:\/\//);
  }
});

test("resolveScreenRoute maps both canonical and legacy tray/IPC routes", () => {
  assert.deepEqual(resolveScreenRoute("general"), { sphere: "settings", settingsTab: "preferences" });
  assert.deepEqual(resolveScreenRoute("settings"), { sphere: "settings", settingsTab: "preferences" });
  assert.deepEqual(resolveScreenRoute("trust-proofs"), { sphere: "settings", settingsTab: "status", openTrustProofs: true });
  assert.deepEqual(resolveScreenRoute("library"), { sphere: "local", localPage: "library" });
  assert.deepEqual(resolveScreenRoute("local"), { sphere: "local", localPage: "models" });
  assert.deepEqual(resolveScreenRoute("swarm"), { sphere: "local", localPage: "swarm" });
  assert.deepEqual(resolveScreenRoute("voice"), { sphere: "local", localPage: "voice" });
  assert.deepEqual(resolveScreenRoute("secrets-broker"), { sphere: "local", localPage: "secretsBroker" });
  assert.deepEqual(resolveScreenRoute("activity"), { sphere: "apps", appsTab: "activity" });
  assert.deepEqual(resolveScreenRoute("privateFunds"), { sphere: "privateFunds" });
  assert.deepEqual(resolveScreenRoute("local-work"), { sphere: "localWork" });
  assert.deepEqual(resolveScreenRoute("darkbloom"), { sphere: "localWork", localWorkTab: "darkbloom" });
  assert.deepEqual(resolveScreenRoute("antseed"), { sphere: "localWork", localWorkTab: "antseed" });
  assert.deepEqual(resolveScreenRoute("taskmarket"), { sphere: "localWork", localWorkTab: "taskmarket" });
  assert.deepEqual(resolveScreenRoute("arkhai"), { sphere: "localWork", localWorkTab: "arkhai" });
  assert.deepEqual(resolveScreenRoute("yukon"), { sphere: "localWork", localWorkTab: "yukon" });
  assert.deepEqual(resolveScreenRoute("visa"), { sphere: "localWork", localWorkTab: "visa" });
  assert.deepEqual(resolveScreenRoute("malibu"), { sphere: "cloud", cloudTab: "malibu" });
  assert.deepEqual(resolveScreenRoute("regents"), { sphere: "regents", regentsSlug: "gallery" });
  assert.deepEqual(resolveScreenRoute("regents:gallery"), { sphere: "regents", regentsSlug: "gallery" });
  assert.deepEqual(resolveScreenRoute("regents:today"), { sphere: "regents", regentsSlug: "today" });
  assert.deepEqual(resolveScreenRoute("regents:keyfleet"), { sphere: "regents", regentsSlug: "keyfleet" });
  assert.equal(resolveScreenRoute("regents:not-a-real-slug"), null);
  assert.deepEqual(resolveScreenRoute("unknown-xyz"), null);
});

test("Ctrl+Alt+1..7 switch spheres, Ctrl+Alt+S toggles Chat drawer, and Ctrl+, opens Settings", () => {
  const keyEvent = (over: Partial<KeyboardEvent>) =>
    ({ ctrlKey: true, altKey: false, shiftKey: false, metaKey: false, repeat: false, isComposing: false, key: "", code: "", ...over }) as KeyboardEvent;

  assert.deepEqual(shortcutFor(keyEvent({ key: "," })), { kind: "settings" });
  assert.deepEqual(shortcutFor(keyEvent({ altKey: true, key: "1", code: "Digit1" })), { kind: "sphere", sphere: "chat" });
  assert.deepEqual(shortcutFor(keyEvent({ altKey: true, key: "2", code: "Digit2" })), { kind: "sphere", sphere: "local" });
  assert.deepEqual(shortcutFor(keyEvent({ altKey: true, key: "3", code: "Digit3" })), { kind: "sphere", sphere: "cloud" });
  assert.deepEqual(shortcutFor(keyEvent({ altKey: true, key: "4", code: "Digit4" })), { kind: "sphere", sphere: "apps" });
  assert.deepEqual(shortcutFor(keyEvent({ altKey: true, key: "5", code: "Digit5" })), { kind: "sphere", sphere: "privateFunds" });
  assert.deepEqual(shortcutFor(keyEvent({ altKey: true, key: "6", code: "Digit6" })), { kind: "sphere", sphere: "localWork" });
  assert.deepEqual(shortcutFor(keyEvent({ altKey: true, key: "7", code: "Digit7" })), { kind: "sphere", sphere: "regents" });
  assert.deepEqual(shortcutFor(keyEvent({ altKey: true, key: "s", code: "KeyS" })), { kind: "toggleChatDrawer" });
  assert.deepEqual(shortcutFor(keyEvent({ key: "1", code: "Digit1" })), { kind: "newChat", route: "local" });
  assert.deepEqual(shortcutFor(keyEvent({ key: "w", code: "KeyW" })), { kind: "close" });
  assert.deepEqual(shortcutFor(keyEvent({ key: "m", code: "KeyM" })), { kind: "minimize" });
  assert.deepEqual(shortcutFor(keyEvent({ key: "f", code: "KeyF" })), { kind: "find" });
  assert.deepEqual(shortcutFor(keyEvent({ key: "[", code: "BracketLeft" })), { kind: "back" });
  assert.deepEqual(shortcutFor(keyEvent({ ctrlKey: false, altKey: true, key: "ArrowLeft", code: "ArrowLeft" })), { kind: "back" });
  // W1: Windows AltGr (Ctrl+Alt / AltGraph) and editable targets must never hijack European keyboard characters (@ # { [ ] } €)
  assert.equal(shortcutFor(keyEvent({ altKey: true, key: "@", code: "KeyQ", getModifierState: (k: string) => k === "AltGraph" })), null);
  assert.equal(shortcutFor(keyEvent({ altKey: true, key: "²", code: "Digit2", getModifierState: (k: string) => k === "AltGraph" })), null);
  assert.equal(shortcutFor(keyEvent({ altKey: true, key: "{", code: "Digit7" })), null);
  assert.equal(shortcutFor(keyEvent({ altKey: true, key: "2", code: "Digit2", target: { tagName: "TEXTAREA" } as unknown as EventTarget })), null);
  assert.equal(shortcutFor(keyEvent({ altKey: true, key: "s", code: "KeyS", target: { tagName: "INPUT" } as unknown as EventTarget })), null);
  assert.equal(shortcutFor(keyEvent({ altKey: true, key: "1", code: "Digit1", target: { tagName: "DIV", isContentEditable: true } as unknown as EventTarget })), null);
});

test("NetworkTrafficSigil helpers format rates, wave paths, and policy leak alerts", () => {
  assert.equal(formatCompactRate(0), "0");
  assert.equal(formatCompactRate(512), "512B");
  assert.equal(formatCompactRate(999), "999B");
  assert.equal(formatCompactRate(999.6), "1.0K");
  assert.equal(formatCompactRate(1000), "1.0K");
  assert.equal(formatCompactRate(2048), "2.0K");
  assert.equal(formatCompactRate(10_188), "9.9K");
  assert.equal(formatCompactRate(10_189), "10K");
  assert.equal(formatCompactRate(1_023_487), "999K");
  assert.equal(formatCompactRate(1_023_488), "1.0M");
  assert.equal(formatCompactRate(2_621_440), "2.5M");
  assert.equal(formatCompactRate(1_048_051_712), "1.0G");
  for (const sample of [0, 1, 999, 1000, 1024, 10_188, 10_189, 1_023_487, 1_023_488, 2_621_440, 1_048_051_712, 10_737_418_240]) {
    assert.ok(formatCompactRate(sample).length <= 4, `expected <=4 chars for ${sample}, got ${formatCompactRate(sample)}`);
  }
  assert.equal(formatCompactBytes(1_536), "1.5 KB");
  assert.equal(buildWavePath([0, 0, 0, 0], 38, 8, 6.8, true), null);
  assert.ok(buildWavePath([0, 512, 4096, 1024], 38, 8, 6.8, true)?.line.startsWith("M "));
  const active = { ...IDLE_NETWORK_TELEMETRY, watcherActive: true };
  assert.deepEqual(sigilPresentation({ ...IDLE_NETWORK_TELEMETRY, policyProfile: "localOnly", verdict: "quiet" }), { label: "Watcher off", tone: "neutral" });
  assert.deepEqual(sigilPresentation({ ...active, policyProfile: "localOnly", verdict: "quiet" }), { label: "Local", tone: "neutral" });
  assert.deepEqual(sigilPresentation({ ...active, policyProfile: "privateCloud", verdict: "authorizedProvisioning" }), { label: "Download", tone: "info" });
  assert.deepEqual(sigilPresentation({ ...active, policyProfile: "localOnly", verdict: "localOnlyLeak" }), { label: "Leak!", tone: "err" });
  assert.deepEqual(sigilPresentation({ ...active, policyProfile: "localOnly", verdict: "offlineSessionLeak", offlineSessionEnforced: true }), { label: "Offline!", tone: "err" });
  assert.deepEqual(sigilPresentation({ ...active, policyProfile: "anonCloud", verdict: "torOnlyDirectLeak" }), { label: "Direct!", tone: "err" });
  assert.deepEqual(sigilPresentation({ ...active, torState: "on", verdict: "torActive" }), { label: "Tor", tone: "ok" });
  assert.equal(isPolicyAnomaly("localOnlyLeak"), true);
  assert.equal(isPolicyAnomaly("offlineSessionLeak"), true);
  assert.equal(isPolicyAnomaly("torOnlyDirectLeak"), true);
  assert.equal(isPolicyAnomaly("authorizedProvisioning"), false);
  assert.equal(isPolicyAnomaly("torActive"), false);
  assert.equal(IDLE_NETWORK_TELEMETRY.cloudTorRunning, false);
  assert.equal(IDLE_NETWORK_TELEMETRY.walletTorRunning, false);
  assert.equal(updatesPausedTitle("localOnly"), "Updates paused in Local-only Mode");
  assert.equal(updatesPausedTitle("anonCloud"), "Updates paused in Anon-only mode");
  assert.equal(updatesPausedTitle("privateCloud"), "Updates paused");
});

test("evaluateCloudProviderState reports green/orange readiness, action buttons, and credits", () => {
  const base = { state: { platform: "windows" as const, venicePays: "key" as const }, credentialsStatus: null, phase3Status: null, balances: null, veniceCredit: null, orbio: null, og: null, ogOpg: null };
  // Unconfigured Orbio shows orange dot + Sign in button
  const orbioOff = evaluateCloudProviderState("orbio_incognito", base);
  assert.equal(orbioOff.isReady, false);
  assert.equal(orbioOff.actionLabel, "Sign in");
  assert.equal(orbioOff.creditsText, "Not signed in");
  assert.equal(cloudTabForRoute("orbio_incognito"), "orbio");
  // Connected Orbio with balance > 0 shows green dot + formatted USD + Configure button
  const orbioFunded = evaluateCloudProviderState("orbio_gateway", {
    ...base,
    orbio: {
      connection: { state: "connected", allowedInCurrentProfile: true, profileNotice: null, clientId: "c", grantedScopes: [], expiresAtUnix: null, keyInfo: { balanceUsd: 42.5, usageUsd: 0, limitUsd: null, appFeeBps: null, label: null, scopes: [], checkedAt: "" }, uncertainReason: null },
      incognitoWorkerReady: true, incognitoWorkerDetail: "", torQualified: true, recentReceipts: [], unresolvedOperations: 0,
    },
  });
  assert.equal(orbioFunded.isReady, true);
  assert.equal(orbioFunded.actionLabel, "Configure");
  assert.equal(orbioFunded.creditsText, "$42.50");
  // Connected Orbio with $0.00 balance flips orange + Fund button
  const orbioEmpty = evaluateCloudProviderState("orbio_gateway", {
    ...base,
    orbio: {
      connection: { state: "connected", allowedInCurrentProfile: true, profileNotice: null, clientId: "c", grantedScopes: [], expiresAtUnix: null, keyInfo: { balanceUsd: 0, usageUsd: 0, limitUsd: null, appFeeBps: null, label: null, scopes: [], checkedAt: "" }, uncertainReason: null },
      incognitoWorkerReady: true, incognitoWorkerDetail: "", torQualified: true, recentReceipts: [], unresolvedOperations: 0,
    },
  });
  assert.equal(orbioEmpty.isReady, false);
  assert.equal(orbioEmpty.actionLabel, "Fund");
  assert.equal(orbioEmpty.creditsText, "$0.00");
  // Venice key mode with DIEM credits shows green dot + DIEM credits; 0 credits shows orange + Top up
  const veniceReady = evaluateCloudProviderState("venice", {
    ...base,
    credentialsStatus: { hasNearKey: false, hasVeniceKey: true, nearSidecarAvailable: true, nearSidecarPath: null, senderSidecarAvailable: true, torSocksAvailable: true, activeLocalServerUrl: null },
    veniceCredit: { apiKeyUsd: 5, apiKeyDiem: 2.5, apiKeyCanSpend: true, walletCreditUsd: null, walletCreditStop: null, walletBaseUsdcMicro: null, topUpLeastMicroUsd: null, viaTor: true },
  });
  assert.equal(veniceReady.isReady, true);
  assert.equal(veniceReady.creditsText, "2.50 DIEM · $5.00");
  const veniceEmpty = evaluateCloudProviderState("venice", {
    ...base,
    credentialsStatus: { hasNearKey: false, hasVeniceKey: true, nearSidecarAvailable: true, nearSidecarPath: null, senderSidecarAvailable: true, torSocksAvailable: true, activeLocalServerUrl: null },
    veniceCredit: { apiKeyUsd: 0, apiKeyDiem: 0, apiKeyCanSpend: true, walletCreditUsd: null, walletCreditStop: null, walletBaseUsdcMicro: null, topUpLeastMicroUsd: null, viaTor: true },
  });
  assert.equal(veniceEmpty.isReady, false);
  assert.equal(veniceEmpty.actionLabel, "Top up");

  // showCredits == false never mislabels funded/configured Venice, Boundless, zkAPI, or OpenGradient as "$0.00" / "Fund".
  const hiddenBase = { ...base, state: { platform: "windows" as const, venicePays: "base" as const }, showCredits: false };
  for (const [route, extra] of [
    ["venice", {}],
    ["tempo", {}],
    ["zkapi", {}],
    ["opengradient_verified", { og: { authKind: "none" as const, walletAddress: "0x1111111111111111111111111111111111111111" } }],
  ] as const) {
    const item = evaluateCloudProviderState(route, { ...hiddenBase, ...extra });
    assert.equal(item.isReady, true, `${route} should be ready when showCredits is false`);
    assert.equal(item.actionLabel, "Configure", `${route} must not show Fund/Deposit when showCredits is false`);
    assert.equal(item.creditsText, "Credits off", `${route} must not show $0.00 when showCredits is false`);
  }
  const ogPending = evaluateCloudProviderState("opengradient_verified", {
    ...hiddenBase,
    og: { authKind: "none", walletAddress: "0x1111111111111111111111111111111111111111", paymentUncertainPending: true },
  });
  assert.equal(ogPending.isReady, false);
  const ogNoWallet = evaluateCloudProviderState("opengradient_verified", hiddenBase);
  assert.equal(ogNoWallet.isReady, false);
  assert.equal(ogNoWallet.actionLabel, "Add wallet");

  // Chutes E2EE fail-closed (501) and Surplus uncertain payment guard must never report green/ready.
  const chutesBlocked = evaluateCloudProviderState("chutes", {
    ...base,
    state: { ...base.state, chutesE2eeEnabled: true },
    credentialsStatus: { hasNearKey: false, hasVeniceKey: false, nearSidecarAvailable: true, nearSidecarPath: null, senderSidecarAvailable: true, torSocksAvailable: true, activeLocalServerUrl: null, configuredProviders: ["chutes"] },
  });
  assert.equal(chutesBlocked.isReady, false);
  assert.equal(chutesBlocked.creditsText, "E2EE blocked");
  const surplusPending = evaluateCloudProviderState("surplus", {
    ...base,
    state: { ...base.state, surplusUncertainPayment: { amountMicroUsd: 50_000, startedAtUnix: 1, expiresAtUnix: 9999999999, rail: "surplus", model: "m", beforeUsdcMicroUsd: null } },
    credentialsStatus: { hasNearKey: false, hasVeniceKey: false, hasSurplusKey: true, nearSidecarAvailable: true, nearSidecarPath: null, senderSidecarAvailable: true, torSocksAvailable: true, activeLocalServerUrl: null },
  });
  assert.equal(surplusPending.isReady, false);
  assert.equal(surplusPending.creditsText, "Pending");
});

test("Modal outside-click and isEditing/busy dismiss guard protects in-progress edits across all modals", () => {
  const rect = { left: 200, right: 700, top: 100, bottom: 560 };
  assert.equal(isOutsideModalClick(true, 100, 300, rect), true);
  assert.equal(isOutsideModalClick(true, 450, 300, rect), false);
  // Clicks on child controls (e.g. protruding <select> menus) must never dismiss even if outside rect.
  assert.equal(isOutsideModalClick(false, 100, 300, rect), false);

  // Idle modal closes on backdrop, escape, and close button.
  assert.equal(shouldBlockModalDismiss({ source: "backdrop" }), false);
  assert.equal(shouldBlockModalDismiss({ source: "escape" }), false);
  assert.equal(shouldBlockModalDismiss({ source: "close-button" }), false);

  // Editing or dirty inputs block accidental backdrop/Escape dismissal while keeping explicit Close usable.
  assert.equal(shouldBlockModalDismiss({ source: "backdrop", editing: true }), true);
  assert.equal(shouldBlockModalDismiss({ source: "escape", dirtyInputs: true }), true);
  assert.equal(shouldBlockModalDismiss({ source: "close-button", editing: true, dirtyInputs: true }), false);

  // Active in-flight operation (busy) blocks all dismissal paths until finished.
  assert.equal(shouldBlockModalDismiss({ source: "backdrop", busy: true }), true);
  assert.equal(shouldBlockModalDismiss({ source: "escape", busy: true }), true);
  assert.equal(shouldBlockModalDismiss({ source: "close-button", busy: true }), true);
});
