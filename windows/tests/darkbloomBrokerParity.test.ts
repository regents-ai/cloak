import test from "node:test";
import assert from "node:assert/strict";
import { secretsBrokerRemoteAccess } from "../src/types/cloak.ts";

test("secretsBrokerRemoteAccess allows remote tunnels only in privateCloud without Offline Session", () => {
  assert.deepEqual(
    secretsBrokerRemoteAccess({ securityProfile: "privateCloud", offlineSessionEnforced: false }),
    { allowed: true, blockedReason: null },
  );
  assert.deepEqual(
    secretsBrokerRemoteAccess({ securityProfile: "privateCloud" }),
    { allowed: true, blockedReason: null },
  );

  const localOnly = secretsBrokerRemoteAccess({ securityProfile: "localOnly", offlineSessionEnforced: false });
  assert.equal(localOnly.allowed, false);
  assert.match(localOnly.blockedReason ?? "", /Local-only/);

  const anonCloud = secretsBrokerRemoteAccess({ securityProfile: "anonCloud", offlineSessionEnforced: false });
  assert.equal(anonCloud.allowed, false);
  assert.match(anonCloud.blockedReason ?? "", /Cloud allowed/);

  const offline = secretsBrokerRemoteAccess({ securityProfile: "privateCloud", offlineSessionEnforced: true });
  assert.equal(offline.allowed, false);
  assert.match(offline.blockedReason ?? "", /Offline Session/);
});
