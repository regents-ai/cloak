import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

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
