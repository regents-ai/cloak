import assert from "node:assert/strict";
import test from "node:test";
import {
  CLOUD_PROVIDER_GROUPS, CLOUD_PROVIDER_TABS, CLOUD_PROVIDER_URLS,
  allowedCloudTabsForProfile, resolveCloudTab, resolveScreenRoute,
} from "../src/lib/navigation.ts";
import { CLOUD_PROVIDERS, cloudTabForRoute, evaluateCloudProviderState } from "../src/lib/cloudPickerState.ts";
import { DOOR_ROUTE_META, routeAllowedInProfile } from "../src/types/cloak.ts";

test("Pearl Windows/Linux navigation, route gating, and cloud picker parity", () => {
  assert.equal(DOOR_ROUTE_META.pearl.shortLabel, "Pearl");
  assert.equal(routeAllowedInProfile("pearl", "localOnly"), false);
  assert.equal(routeAllowedInProfile("pearl", "anonCloud"), false);
  assert.equal(routeAllowedInProfile("pearl", "privateCloud"), true);

  assert.ok(CLOUD_PROVIDER_TABS.some((t) => t.id === "pearl" && t.label === "Pearl"));
  assert.equal(CLOUD_PROVIDER_URLS.pearl, "https://platform.pearlresearch.ai");
  const directGroup = CLOUD_PROVIDER_GROUPS.find((g) => g.id === "direct");
  assert.ok(directGroup?.providers.includes("pearl"));

  assert.equal(resolveCloudTab("pearl", "anonCloud"), "wallets");
  assert.equal(resolveCloudTab("pearl", "privateCloud"), "pearl");
  assert.ok(allowedCloudTabsForProfile("privateCloud").includes("pearl"));
  assert.deepEqual(resolveScreenRoute("pearl"), { sphere: "localWork", localWorkTab: "pearl" });

  assert.ok(CLOUD_PROVIDERS.some((p) => p.route === "pearl" && p.tab === "pearl"));
  assert.equal(cloudTabForRoute("pearl"), "pearl");

  const missingKey = evaluateCloudProviderState("pearl", {
    state: { platform: "linux", venicePays: "key" },
    credentialsStatus: {
      hasNearKey: false, hasVeniceKey: false, hasSurplusKey: false,
      configuredProviders: [], providerKeyMeta: {},
      nearSidecarAvailable: false, nearSidecarPath: null, senderSidecarAvailable: false,
      torSocksAvailable: false, torSocksAddr: null, activeLocalServerUrl: null,
    },
    phase3Status: null, balances: null, veniceCredit: null, orbio: null, og: null, ogOpg: null,
  });
  assert.equal(missingKey.isReady, false);
  assert.equal(missingKey.actionLabel, "Add key");

  const withKey = evaluateCloudProviderState("pearl", {
    state: { platform: "windows", venicePays: "key" },
    credentialsStatus: {
      hasNearKey: false, hasVeniceKey: false, hasSurplusKey: false,
      configuredProviders: ["pearl"], providerKeyMeta: {},
      nearSidecarAvailable: false, nearSidecarPath: null, senderSidecarAvailable: false,
      torSocksAvailable: false, torSocksAddr: null, activeLocalServerUrl: null,
    },
    phase3Status: null, balances: null, veniceCredit: null, orbio: null, og: null, ogOpg: null,
  });
  assert.equal(withKey.isReady, true);
  assert.equal(withKey.creditsText, "API key");
});
