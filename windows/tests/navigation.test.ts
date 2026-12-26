import test from "node:test";
import assert from "node:assert/strict";
import {
  CLOUD_PROVIDER_GROUPS, CLOUD_PROVIDER_URLS,
  allowedCloudTabsForProfile, resolveCloudTab,
} from "../src/lib/navigation.ts";
import { shortcutFor } from "../src/lib/shortcuts.ts";
import { cloudTabForRoute, evaluateCloudProviderState } from "../src/lib/cloudPickerState.ts";
import { isOutsideModalClick, shouldBlockModalDismiss } from "../src/lib/modalDismissGuard.ts";

test("Cloud AI tabs filter live by security profile", () => {
  assert.deepEqual(allowedCloudTabsForProfile("localOnly"), []);
  assert.deepEqual(allowedCloudTabsForProfile("anonCloud"), ["wallets", "zkapi"]);
  assert.deepEqual(allowedCloudTabsForProfile("privateCloud"), ["wallets", "near", "phala", "boundless", "venice", "surplus", "pearl", "prime_inference", "openrouter", "engy", "deepinfra", "akashml", "malibu", "chutes", "orbio", "opengradient", "zkapi"]);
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
