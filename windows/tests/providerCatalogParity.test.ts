import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { DOOR_ROUTE_META, isBoundlessBase, routeAllowedInProfile, type DoorRoute, type SecurityProfile } from "../src/types/cloak.ts";
import {
  CLOUD_PROVIDER_GROUPS, CLOUD_PROVIDER_TABS, CLOUD_PROVIDER_URLS,
  PROVIDER_CATALOG_REGISTRY, isCloudTabAllowed,
} from "../src/lib/navigation.ts";
import { CLOUD_PROVIDERS, cloudTabForRoute } from "../src/lib/cloudPickerState.ts";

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

  const metaRoutes = Object.keys(DOOR_ROUTE_META).filter((r) => r !== "boundlessX402").sort();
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

    for (const profile of PROFILES) {
      const expectedAllowed = isBoundlessBase(binding.doorRoute)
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
    }
  }
});
