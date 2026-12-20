import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { DOOR_ROUTE_META, routeAllowedInProfile, type DoorRoute, type SecurityProfile } from "../src/types/cloak.ts";
import {
  CLOUD_PROVIDER_GROUPS, CLOUD_PROVIDER_TABS, CLOUD_PROVIDER_URLS, LOCAL_WORK_TABS,
  PROVIDER_CATALOG_REGISTRY, SCREEN_ROUTE_IDS, isCloudTabAllowed, resolveScreenRoute,
} from "../src/lib/navigation.ts";
import { CLOUD_PROVIDERS, cloudTabForRoute, evaluateCloudProviderState } from "../src/lib/cloudPickerState.ts";
import { discoverFrontendTests } from "./run-all.mjs";

interface CatalogProvider {
  id: string;
  displayName: string;
  doorRoute: string;
  requiredProfile: SecurityProfile;
  supportedPlatforms: { macos: boolean; linux: boolean; windows: boolean };
}

const WINDOWS_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const CATALOG_PATH = path.resolve(WINDOWS_ROOT, "..", "reference", "provider-catalog.v1.json");
const CATALOG = JSON.parse(fs.readFileSync(CATALOG_PATH, "utf8")) as { providers: CatalogProvider[] };

const PROFILES: readonly SecurityProfile[] = ["localOnly", "anonCloud", "privateCloud"];

test("M7: every reference/provider-catalog.v1.json provider aligns with DoorRoute, platform availability, and navigation metadata", () => {
  const catalogIds = CATALOG.providers.map((p) => p.id).sort();
  const registryIds = PROVIDER_CATALOG_REGISTRY.map((r) => r.catalogId).sort();
  assert.deepEqual(registryIds, catalogIds, "PROVIDER_CATALOG_REGISTRY must match reference/provider-catalog.v1.json 1-to-1");

  const SNAKE_ALIASES = new Set(["boundless_x402", "boundless_key"]);
  const metaRoutes = Object.keys(DOOR_ROUTE_META).filter((k) => !SNAKE_ALIASES.has(k)).sort();
  const registryRoutes = PROVIDER_CATALOG_REGISTRY.map((r) => r.doorRoute).sort();
  assert.deepEqual(metaRoutes, registryRoutes, "DOOR_ROUTE_META must cover every catalog DoorRoute exhaustively");

  const groupedTabs = new Set(CLOUD_PROVIDER_GROUPS.flatMap((g) => g.providers));
  const declaredTabs = new Set(CLOUD_PROVIDER_TABS.map((t) => t.id).filter((id) => id !== "wallets"));
  assert.deepEqual([...groupedTabs].sort(), [...declaredTabs].sort(), "CLOUD_PROVIDER_GROUPS and CLOUD_PROVIDER_TABS must stay in sync");

  for (const cat of CATALOG.providers) {
    const binding = PROVIDER_CATALOG_REGISTRY.find((r) => r.catalogId === cat.id);
    assert.ok(binding, `Missing registry binding for ${cat.id}`);
    assert.deepEqual(
      binding.clientPlatforms,
      cat.supportedPlatforms,
      `Platform availability mismatch for ${cat.id} vs reference/provider-catalog.v1.json`,
    );

    const meta = DOOR_ROUTE_META[binding.doorRoute as DoorRoute];
    assert.ok(meta?.label && meta?.shortLabel, `DOOR_ROUTE_META missing labels for ${binding.doorRoute}`);

    const windowsUnavailable = !cat.supportedPlatforms.windows && !cat.supportedPlatforms.linux && binding.desktopUiStatus === "pending_workspace";
    for (const profile of PROFILES) {
      const expectedAllowed = windowsUnavailable
        ? false
        : cat.requiredProfile === "localOnly"
          ? true
          : cat.requiredProfile === "anonCloud"
            ? profile !== "localOnly"
            : profile === "privateCloud";
      assert.equal(
        routeAllowedInProfile(binding.doorRoute, profile),
        expectedAllowed,
        `routeAllowedInProfile(${binding.doorRoute}, ${profile}) disagrees with requiredProfile=${cat.requiredProfile}`,
      );
    }

    if (binding.desktopUiStatus === "active") {
      assert.ok(binding.cloudTab, `Active cloud provider ${cat.id} must map to a CloudProviderTab`);
      assert.ok(declaredTabs.has(binding.cloudTab), `${binding.cloudTab} missing from CLOUD_PROVIDER_TABS`);
      assert.ok(groupedTabs.has(binding.cloudTab), `${binding.cloudTab} missing from CLOUD_PROVIDER_GROUPS`);
      assert.match(CLOUD_PROVIDER_URLS[binding.cloudTab], /^https:\/\//, `${binding.cloudTab} missing https URL`);

      if (binding.doorRoute !== "local") {
        const pickerEntry = CLOUD_PROVIDERS.find((p) => p.route === binding.doorRoute);
        assert.ok(pickerEntry, `CloudProviderPicker missing route ${binding.doorRoute}`);
        assert.equal(pickerEntry.tab, binding.cloudTab, `Picker tab mismatch for ${binding.doorRoute}`);
        assert.equal(cloudTabForRoute(binding.doorRoute), binding.cloudTab);

        for (const profile of PROFILES) {
          assert.equal(
            isCloudTabAllowed(binding.cloudTab, profile),
            routeAllowedInProfile(binding.doorRoute, profile),
            `Cloud tab profile gating diverged from route gating for ${binding.doorRoute} under ${profile}`,
          );
        }
      }
    } else if (binding.desktopUiStatus === "work_workspace") {
      assert.ok(
        binding.localWorkTab && LOCAL_WORK_TABS.includes(binding.localWorkTab),
        `Work workspace provider ${cat.id} must map to a LocalWorkTab`,
      );
    }
  }
});

test("M7: Malibu Client is portable across macOS/Linux/Windows while Malibu Hosting stays Apple Silicon macOS-only", () => {
  const malibu = PROVIDER_CATALOG_REGISTRY.find((r) => r.catalogId === "malibu");
  assert.ok(malibu);
  assert.equal(malibu.doorRoute, "malibu");
  assert.equal(malibu.cloudTab, "malibu");
  assert.equal(malibu.desktopUiStatus, "active");
  assert.deepEqual(malibu.clientPlatforms, { macos: true, linux: true, windows: true });
  assert.deepEqual(malibu.hostingPlatforms, { macos: true, linux: false, windows: false });

  const baseCtx = {
    state: { platform: "linux" as const, venicePays: "key" as const },
    credentialsStatus: null, phase3Status: null, balances: null, veniceCredit: null, orbio: null, og: null, ogOpg: null,
  };
  const missingKey = evaluateCloudProviderState("malibu", baseCtx);
  assert.equal(missingKey.isReady, false);
  assert.equal(missingKey.actionLabel, "Add key");
  assert.match(missingKey.detail, /Malibu API key/);

  const savedKey = evaluateCloudProviderState("malibu", {
    ...baseCtx,
    credentialsStatus: {
      hasNearKey: false, hasVeniceKey: false, nearSidecarAvailable: true, nearSidecarPath: null,
      senderSidecarAvailable: true, torSocksAvailable: true, activeLocalServerUrl: null,
      configuredProviders: ["malibu"],
    },
  });
  assert.equal(savedKey.isReady, true);
  assert.equal(savedKey.actionLabel, "Configure");
  assert.equal(savedKey.creditsText, "API key");

  // zkAPI runtime availability explicitly flags Linux/Windows payment-disk unavailability
  // without hiding the upstream provider-catalog.v1.json capability record.
  const zkapi = PROVIDER_CATALOG_REGISTRY.find((r) => r.catalogId === "zkapi");
  assert.ok(zkapi);
  assert.deepEqual(zkapi.runtimePlatforms, { macos: true, linux: false, windows: false });
  const zkapiLinux = evaluateCloudProviderState("zkapi", baseCtx);
  assert.equal(zkapiLinux.isReady, false);
  assert.equal(zkapiLinux.creditsText, "Unavailable");
});

test("§3 Navigation: every LocalWorkTab and registered SCREEN_ROUTE_ID resolves cleanly including Yukon", () => {
  for (const tab of LOCAL_WORK_TABS) {
    assert.deepEqual(
      resolveScreenRoute(tab),
      { sphere: "localWork", localWorkTab: tab },
      `LocalWorkTab '${tab}' must have a matching deep-link route in SCREEN_ROUTES`,
    );
  }
  assert.ok(SCREEN_ROUTE_IDS.includes("yukon"));
  assert.ok(SCREEN_ROUTE_IDS.includes("arkhai"));
  assert.ok(SCREEN_ROUTE_IDS.includes("antseed"));
  assert.ok(SCREEN_ROUTE_IDS.includes("malibu"));
  for (const id of SCREEN_ROUTE_IDS) {
    assert.ok(resolveScreenRoute(id) !== null, `SCREEN_ROUTE_IDS entry '${id}' failed to resolve`);
  }
});

test("M2: portable frontend test discovery includes every test suite with zero silent omissions", () => {
  const discovered = discoverFrontendTests(WINDOWS_ROOT);
  for (const required of [
    "src/tests/stateMachines.test.mjs",
    "tests/antseed.test.ts",
    "tests/arkhai.test.ts",
    "tests/regentsGuard.test.ts",
    "tests/navigation.test.ts",
    "tests/providerCatalogParity.test.ts",
    "tests/yukon.test.ts",
  ]) {
    assert.ok(discovered.includes(required), `discoverFrontendTests omitted ${required}`);
  }
  assert.ok(discovered.every((f) => !f.includes("dev-fixtures/")), "dev-fixtures must not be executed as unit tests");
  assert.ok(discovered.length >= 15, `Expected at least 15 frontend test files, found ${discovered.length}`);
});
