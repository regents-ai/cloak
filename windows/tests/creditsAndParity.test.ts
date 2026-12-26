import test from "node:test";
import assert from "node:assert/strict";
import { liveActiveGrants, type ConnectedAppDto, type PermissionGrant } from "../src/types/cloak.ts";

test("liveActiveGrants excludes grants when Door or parent app is paused or deleted", () => {
  const apps = [{ id: "a1", paused: false }, { id: "a2", paused: true }] as ConnectedAppDto[];
  const grants = [
    { id: "g1", appId: "a1", appName: "Claude Code", scope: "read_ai_profile", duration: "until_revoked", createdAt: "", expiresAt: null },
    { id: "g2", appId: "a2", appName: "Paused App", scope: "read_memory", duration: "until_revoked", createdAt: "", expiresAt: null },
    { id: "g3", appId: "a-gone", appName: "Deleted App", scope: "read_projects", duration: "until_revoked", createdAt: "", expiresAt: null },
  ] as PermissionGrant[];
  assert.deepEqual(liveActiveGrants(grants, apps, false).map((g) => g.id), ["g1"]);
  assert.deepEqual(liveActiveGrants(grants, apps, true), []);
});
