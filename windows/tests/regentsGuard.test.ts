import test from "node:test";
import assert from "node:assert/strict";
import { evaluateRegentsAccess, isRegentsAccountAllowed } from "../src/lib/regentsGuard.ts";

test("Regents Tor fail-closed disables public lookups and agent pairing when tokenTor is on and Tor is stopped", () => {
  const torOff = evaluateRegentsAccess(
    { securityProfile: "privateCloud", offlineSessionEnforced: false, tokenTor: true, torRunning: false },
    "patchbay",
  );
  assert.equal(torOff.online, true);
  assert.equal(torOff.local, false);
  assert.equal(torOff.torNeeded, true);
  assert.equal(torOff.canRunPublicLookup, false);
  assert.equal(torOff.canRunAgentOnlineOp, false);

  // Local tabs (siwa, defend, gallery, mobile, cloak) never report torNeeded for local reads,
  // while agent pairing/status checks still fail closed until Tor runs.
  for (const localSlug of ["siwa", "defend", "gallery", "mobile", "cloak"]) {
    const localState = evaluateRegentsAccess(
      { securityProfile: "privateCloud", offlineSessionEnforced: false, tokenTor: true, torRunning: false },
      localSlug,
    );
    assert.equal(localState.local, true);
    assert.equal(localState.torNeeded, false);
    assert.equal(localState.canRunAgentOnlineOp, false);
  }

  // Once Tor is running, both public lookups and agent pairing become enabled.
  const torReady = evaluateRegentsAccess(
    { securityProfile: "privateCloud", offlineSessionEnforced: false, tokenTor: true, torRunning: true },
    "patchbay",
  );
  assert.equal(torReady.torNeeded, false);
  assert.equal(torReady.canRunPublicLookup, true);
  assert.equal(torReady.canRunAgentOnlineOp, true);
});

test("Regents offline session and restricted security profiles fail closed", () => {
  for (const input of [
    { securityProfile: "localOnly" as const, offlineSessionEnforced: false, tokenTor: false, torRunning: true },
    { securityProfile: "anonCloud" as const, offlineSessionEnforced: false, tokenTor: true, torRunning: true },
    { securityProfile: "privateCloud" as const, offlineSessionEnforced: true, tokenTor: false, torRunning: true },
  ]) {
    const res = evaluateRegentsAccess(input, "techtree");
    assert.equal(res.online, false);
    assert.equal(res.torNeeded, false);
    assert.equal(res.canRunPublicLookup, false);
    assert.equal(res.canRunAgentOnlineOp, false);
  }
});

test("Regents Account card respects backend allowedInCurrentProfile and offline session flag", () => {
  assert.equal(isRegentsAccountAllowed("privateCloud", true, false), true);
  assert.equal(isRegentsAccountAllowed("privateCloud", undefined, false), true);
  assert.equal(isRegentsAccountAllowed("privateCloud", false, false), false);
  assert.equal(isRegentsAccountAllowed("privateCloud", true, true), false);
  assert.equal(isRegentsAccountAllowed("anonCloud", true, false), false);
  assert.equal(isRegentsAccountAllowed("localOnly", true, false), false);
});
