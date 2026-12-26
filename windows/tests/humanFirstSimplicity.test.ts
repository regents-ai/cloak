import assert from "node:assert/strict";
import test from "node:test";
import { parsePolicySource } from "../src/lib/format.ts";

test("parsePolicySource separates trailing privacy caveats and rejects javascript: URLs", () => {
  // P1-1 regression: parsePolicySource never percent-encodes trailing privacy caveats into href
  const deepinfra = parsePolicySource(
    "https://deepinfra.com/privacy (Direct hosted models document ZDR with exceptions, but third-party models are excluded; Cloak does not yet filter non-direct models)",
  );
  assert.equal(deepinfra.url, "https://deepinfra.com/privacy");
  assert.equal(deepinfra.host, "deepinfra.com");
  assert.match(deepinfra.note, /third-party models are excluded/);

  const localOnly = parsePolicySource("On-device execution only");
  assert.deepEqual(localOnly, { url: null, host: null, note: "On-device execution only" });

  const badScheme = parsePolicySource("javascript:alert(1) (note)");
  assert.deepEqual(badScheme, { url: null, host: null, note: "javascript:alert(1) (note)" });
});
