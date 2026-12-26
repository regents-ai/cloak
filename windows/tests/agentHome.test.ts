import assert from "node:assert/strict";
import test from "node:test";
import {
  canRecoverHandoffJob, isHandoffProposalStale, isLegacyPreV3Handoff, isSiwaProposalStale, jobActionKind,
} from "../src/lib/agentHome.ts";
import type { AgentHomeDurableJobDto, AgentHomePolicySnapshotDto, AgentHomeProposalDto, SiwaGrantProposalDto } from "../src/types/cloak.ts";

const samplePolicy: AgentHomePolicySnapshotDto = {
  policyEpoch: 3,
  postureHash: "sha256:abc123",
  securityProfile: "localOnly",
  appsPaused: false,
  offlineSessionEnforced: false,
  torRunning: false,
  requireTorForCloud: true,
  requireTorForWork: true,
  firewallLevel: "standard",
  capturedAt: "2026-12-14T20:00:00Z",
};

test("Handoff and SIWA proposal staleness fail closed on PolicyEpoch drift, postureHash change, or expiry", () => {
  const baseHandoff: AgentHomeProposalDto = {
    proposalId: "p-1",
    principalId: "pr-1",
    opId: "cloak_pack_rehearse_handoff",
    policyEpoch: 3,
    postureHash: "sha256:abc123",
    stateSnapshotHash: "sha256:s1",
    proposalHash: "sha256:prop1",
    plainEnglishSummary: "Save summary note",
    exactEffect: "Writes handoff.md",
    reversibility: "locallyReversible",
    secretCount: 0,
    redactedTermCount: 0,
    destinationLabel: "Local pack",
    costCeilingMicroUsd: 0,
    expiresAt: "2026-12-14T21:00:00Z",
    status: "pending",
  };
  const beforeExpiry = Date.parse("2026-12-14T20:30:00Z");
  const afterExpiry = Date.parse("2026-12-14T21:01:00Z");

  assert.equal(isHandoffProposalStale(baseHandoff, samplePolicy, beforeExpiry), null);
  assert.match(isHandoffProposalStale(baseHandoff, samplePolicy, afterExpiry) ?? "", /expired/i);
  assert.match(isHandoffProposalStale(baseHandoff, { ...samplePolicy, policyEpoch: 4 }, beforeExpiry) ?? "", /Epoch #3/);

  const siwaProp: SiwaGrantProposalDto = {
    proposalId: "sp-1",
    agentId: "ag-1",
    agentName: "Review Bot",
    authenticatedCaller: { kind: "nativeChat" },
    serviceAudience: "regents",
    allowedOrigins: ["https://regents.sh"],
    allowedActions: ["regents_check_in"],
    maxCalls: 5,
    ttlMinutes: 60,
    policyEpoch: 3,
    proposalHash: "sha256:siwa1",
    status: "pending",
    createdAt: "2026-12-14T20:00:00Z",
  };
  assert.equal(isSiwaProposalStale(siwaProp, samplePolicy), null);
  assert.match(isSiwaProposalStale(siwaProp, { ...samplePolicy, policyEpoch: 4 }) ?? "", /Epoch #3/);
  // Missing / zero PolicyEpoch is always rejected fail-closed even when livePolicy is null or epoch 0.
  assert.match(isSiwaProposalStale({ ...siwaProp, policyEpoch: 0 }, samplePolicy) ?? "", /missing a valid PolicyEpoch/i);
  assert.match(isSiwaProposalStale({ ...siwaProp, policyEpoch: 0 }, null) ?? "", /missing a valid PolicyEpoch/i);

  // Legacy pre-V3 handoff proposals require explicit re-rehearsal before approval.
  const legacyHandoff: AgentHomeProposalDto = { ...baseHandoff, opId: "cloak_pack_save_handoff" };
  assert.equal(isLegacyPreV3Handoff(legacyHandoff), true);
  assert.match(isHandoffProposalStale(legacyHandoff, samplePolicy, beforeExpiry) ?? "", /ApprovalBindingV3/);
  const v3Handoff: AgentHomeProposalDto = { ...legacyHandoff, approvalBindingV3: { schemaVersion: 3 } };
  assert.equal(isLegacyPreV3Handoff(v3Handoff), false);
  assert.equal(isHandoffProposalStale(v3Handoff, samplePolicy, beforeExpiry), null);
});

test("Durable job action helper separates stop request, stop confirmation, and handoff recovery", () => {
  const mk = (state: string, opId = "handoff", proposalId?: string): AgentHomeDurableJobDto => ({
    jobId: "j-1", opId, proposalId, state, createdAt: "2026-12-14T20:00:00Z", updatedAt: "2026-12-14T20:00:00Z",
  });
  assert.equal(jobActionKind(mk("running")), "stop");
  assert.equal(jobActionKind(mk("reconciling")), "stop");
  assert.equal(jobActionKind(mk("stopRequested")), "confirmStop");
  assert.equal(jobActionKind(mk("stopUnconfirmed")), "confirmStop");
  assert.equal(jobActionKind(mk("completed")), null);
  assert.equal(canRecoverHandoffJob(mk("reconciling", "cloak_pack_save_handoff", "p-1")), true);
  assert.equal(canRecoverHandoffJob(mk("partialCompleted", "cloak_pack_save_handoff", "p-1")), true);
  assert.equal(canRecoverHandoffJob(mk("reconciling", "cloak_pack_save_handoff")), false);
  assert.equal(canRecoverHandoffJob(mk("completed", "cloak_pack_save_handoff", "p-1")), false);
  assert.equal(canRecoverHandoffJob(mk("reconciling", "other_op", "p-1")), false);
});
