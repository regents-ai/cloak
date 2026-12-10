import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { liveActiveGrants, type ConnectedAppDto, type PermissionGrant } from "../src/types/cloak.ts";
import { formatBytesProgress } from "../src/lib/format.ts";

interface CreditEntry {
  name: string;
  version: string;
  licence: string | null;
}

const creditsPath = fileURLToPath(new URL("../public/credits.json", import.meta.url));
const credits = JSON.parse(readFileSync(creditsPath, "utf8")) as {
  models: CreditEntry[];
  rust: CreditEntry[];
};
const MODELS = credits.models;
const RUST = credits.rust;

test("Windows Credits dialog lists NewmeanPII, Supertonic 3 ONNX, and ONNX Runtime crates", () => {
  const newmeanModel = MODELS.find((entry) => entry.name.includes("Newmean PII"));
  assert.ok(newmeanModel, "Expected Newmean PII Medium in MODELS credits");
  assert.equal(newmeanModel.version, "newmean-ai/pii-medium");
  assert.equal(newmeanModel.licence, "Apache-2.0");

  const supertonicModel = MODELS.find((entry) => entry.name.includes("Supertonic 3"));
  assert.ok(supertonicModel, "Expected Supertonic 3 (Offline Voice · ONNX) in MODELS credits");
  assert.match(supertonicModel.version, /^Supertone\/supertonic-3@[0-9a-f]{8}$/);
  assert.equal(supertonicModel.licence, "OpenRAIL-M");

  const newmeanCrate = RUST.find((entry) => entry.name === "newmean-pii");
  assert.ok(newmeanCrate, "Expected newmean-pii crate in RUST credits");
  assert.equal(newmeanCrate.licence, "Apache-2.0");

  const ortCrate = RUST.find((entry) => entry.name === "ort");
  assert.ok(ortCrate, "Expected ort crate in RUST credits");
  assert.match(ortCrate.licence ?? "", /MIT/);

  const ortSysCrate = RUST.find((entry) => entry.name === "ort-sys");
  assert.ok(ortSysCrate, "Expected ort-sys crate in RUST credits");
  assert.match(ortSysCrate.licence ?? "", /MIT/);
});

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

test("formatBytesProgress displays truthful MB progress for sub-100 MB downloads on GB models", () => {
  const gib = 1024 ** 3, mib = 1024 ** 2;
  assert.equal(formatBytesProgress(42 * mib, Math.round(3.1 * gib)), "42.0 MB of 3.1 GB");
  assert.equal(formatBytesProgress(0, Math.round(3.1 * gib)), "0.0 of 3.1 GB");
  assert.equal(formatBytesProgress(Math.round(1.5 * gib), Math.round(3.1 * gib)), "1.5 of 3.1 GB");
  assert.equal(formatBytesProgress(120 * mib, 400 * mib), "120 of 400 MB");
});
