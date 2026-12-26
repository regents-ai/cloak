import assert from "node:assert/strict";
import test from "node:test";
import {
  checkTaskmarketBalanceSufficiency,
  classifyArtifactPreviewHash,
  computeTaskmarketGrantStatus,
  effectiveTaskmarketEligibility,
  filterActiveTrackedTaskIds,
  filterSettleableCampaignEntries,
  formatTaskmarketModelHint,
  formatTaskmarketRequestBodySummary,
  isSafePreviewImageDataUrl,
  isTaskmarketCommitmentClosed,
  isTaskmarketPendingApprovalPhase,
  resolveTaskmarketEffectiveMode,
} from "../src/types/cloak.ts";

test("Taskmarket 10x preview safety allows only base64 raster data URLs and rejects SVG/script/http URLs", () => {
  assert.equal(isSafePreviewImageDataUrl("data:image/png;base64,iVBORw0KGgo="), true);
  assert.equal(isSafePreviewImageDataUrl("data:image/jpeg;base64,/9j/4AAQ"), true);
  assert.equal(isSafePreviewImageDataUrl("data:image/webp;base64,UklGRg=="), true);
  assert.equal(isSafePreviewImageDataUrl("data:image/gif;base64,R0lGODlh"), true);
  assert.equal(isSafePreviewImageDataUrl("data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="), false);
  assert.equal(isSafePreviewImageDataUrl("data:image/SVG+XML;utf8,<svg/>"), false);
  assert.equal(isSafePreviewImageDataUrl("javascript:alert(1)"), false);
  assert.equal(isSafePreviewImageDataUrl("https://example.com/image.png"), false);
  assert.equal(isSafePreviewImageDataUrl(null), false);
});

test("Taskmarket 10x honest artifact preview hash status never shows verified on truncated or mismatched files", () => {
  assert.deepEqual(classifyArtifactPreviewHash({ truncated: false, hashMatched: true }), {
    status: "verified",
    label: "SHA-256 verified",
    tone: "ok",
  });
  assert.deepEqual(classifyArtifactPreviewHash({ truncated: true, hashMatched: true }), {
    status: "truncated",
    label: "Truncated — SHA-256 unverified",
    tone: "warn",
  });
  assert.deepEqual(classifyArtifactPreviewHash({ truncated: true, hashMatched: false }), {
    status: "truncated",
    label: "Truncated — SHA-256 unverified",
    tone: "warn",
  });
  assert.deepEqual(classifyArtifactPreviewHash({ truncated: false, hashMatched: false }), {
    status: "mismatch",
    label: "SHA-256 mismatch",
    tone: "err",
  });
  assert.deepEqual(classifyArtifactPreviewHash({ truncated: false, hashMatched: null }), {
    status: "unverified",
    label: "Preview SHA-256 (unverified)",
    tone: "sec",
  });
  assert.deepEqual(classifyArtifactPreviewHash({ truncated: false, hashMatched: undefined }), {
    status: "unverified",
    label: "Preview SHA-256 (unverified)",
    tone: "sec",
  });
});

test("Taskmarket 10x tracked watcher IDs, commitment closures, pending approvals, campaign settle filtering, and request body summaries enforce audit invariants", () => {
  // Active trackedTaskIds: active chain only, non-terminal only, deduplicated, capped at 20.
  const ops = [
    { taskId: "t-done", phase: "completed" as const, chainId: 8453 },
    { taskId: "t-fail", phase: "failed" as const, chainId: 8453 },
    { taskId: "t-cancel", phase: "cancelled" as const, chainId: 8453 },
    { taskId: "t-other-chain", phase: "reconciling" as const, chainId: 4217 },
    { taskId: null, phase: "prepared" as const, chainId: 8453 },
    { taskId: "t-active-1", phase: "prepared" as const, chainId: 8453 },
    { taskId: "t-active-1", phase: "approved" as const, chainId: 8453 },
    ...Array.from({ length: 25 }, (_, i) => ({ taskId: `t-bulk-${i}`, phase: "dispatched" as const, chainId: 8453 })),
  ];
  const tracked = filterActiveTrackedTaskIds(ops, 8453, 20);
  assert.equal(tracked.length, 20);
  assert.equal(tracked[0], "t-active-1");
  assert.ok(!tracked.includes("t-done"));
  assert.ok(!tracked.includes("t-fail"));
  assert.ok(!tracked.includes("t-cancel"));
  assert.ok(!tracked.includes("t-other-chain"));

  // Commitment closures cover releaseTask, forfeitClaim, declineHire, campaignSettle.
  for (const kind of ["submitWork", "cancelTask", "settleTask", "releaseTask", "forfeitClaim", "declineHire", "campaignSettle"] as const) {
    assert.equal(isTaskmarketCommitmentClosed(kind), true, `${kind} must close active commitment`);
  }
  for (const kind of ["claimTask", "enterCampaign", "submitBid", "submitPitch"] as const) {
    assert.equal(isTaskmarketCommitmentClosed(kind), false, `${kind} must not close commitment`);
  }

  // Pending approvals include both prepared and approved ops.
  assert.equal(isTaskmarketPendingApprovalPhase("prepared"), true);
  assert.equal(isTaskmarketPendingApprovalPhase("approved"), true);
  assert.equal(isTaskmarketPendingApprovalPhase("reconciling"), false);
  assert.equal(isTaskmarketPendingApprovalPhase("completed"), false);
  assert.equal(isTaskmarketPendingApprovalPhase("failed"), false);

  // Campaign settle filters out settled/paid/rejected/cancelled and deduplicates.
  const workers = filterSettleableCampaignEntries([
    { id: "e1", workerAddress: "0x1111", status: "pending" },
    { id: "e2", workerAddress: "0x2222", status: "verified" },
    { id: "e3", workerAddress: "0x3333", status: "settled" },
    { id: "e4", workerAddress: "0x4444", status: "PAID" },
    { id: "e5", workerAddress: "0x5555", status: "rejected" },
    { id: "e6", workerAddress: "0x6666", status: "Cancelled" },
    { id: "e7", worker: "0x1111", status: "entered" },
    { id: "e8", worker: "0x7777", status: null },
  ]);
  assert.deepEqual(workers, ["0x1111", "0x2222", "0x7777"]);

  // Request body summary highlights payout/workerAddress/price/units/reward/pitchId and ignores empty/invalid bodies.
  assert.deepEqual(formatTaskmarketRequestBodySummary(null), []);
  assert.deepEqual(formatTaskmarketRequestBodySummary("{}"), []);
  assert.deepEqual(formatTaskmarketRequestBodySummary("not-json"), []);
  const summary = formatTaskmarketRequestBodySummary(JSON.stringify({
    note: "fast turnaround",
    payout: "0xATTACKER00000000000000000000000000000001",
    workerAddress: "0xWORKER0000000000000000000000000000000002",
    price: "2500000",
    units: 4,
    reward: "10000000",
    pitchId: "pitch-42",
  }));
  assert.deepEqual(
    summary.slice(0, 6).map((f) => f.key),
    ["payout", "workerAddress", "price", "units", "reward", "pitchId"],
  );
  assert.equal(summary[0].highlight, true);
  assert.equal(summary[0].value, "0xATTACKER00000000000000000000000000000001");
  assert.equal(summary[2].value, "$2.50 (2500000)");
  assert.equal(summary[4].value, "$10.00 (10000000)");
  assert.equal(summary[6].key, "note");
  assert.equal(summary[6].highlight, false);

  const createSummary = formatTaskmarketRequestBodySummary(
    JSON.stringify({ description: "Long public brief", reward: "4500000", auctionFloorPrice: "1000000" }),
    { omitDescription: true },
  );
  assert.ok(!createSummary.some((f) => f.key === "description"));
  assert.deepEqual(createSummary.map((f) => f.key), ["reward", "auctionFloorPrice"]);
});

test("Taskmarket 10x P0/P1 pure state-machine helpers: private unlock, claimable mode, balance check, honest local model hint, and grant expiry", () => {
  // P0-F1: Unlocking a private password task clears access-password ineligibility while preserving other reasons.
  const lockedTask = { hasAccessPassword: true, eligibility: { eligible: false, reasons: ["Task requires an access password"] } };
  assert.deepEqual(effectiveTaskmarketEligibility(lockedTask, false), { eligible: false, reasons: ["Task requires an access password"] });
  assert.deepEqual(effectiveTaskmarketEligibility(lockedTask, true), { eligible: true, reasons: [] });

  const multiReasonTask = {
    hasAccessPassword: true,
    eligibility: { eligible: false, reasons: ["Task requires an access password", "Requires 5 completed jobs"] },
  };
  assert.deepEqual(effectiveTaskmarketEligibility(multiReasonTask, true), { eligible: false, reasons: ["Requires 5 completed jobs"] });

  // P0-F6: Only explicit claim mode is claimable — NEVER bounty or benchmark.
  assert.equal(resolveTaskmarketEffectiveMode("claim"), "claim");
  assert.equal(resolveTaskmarketEffectiveMode(null), "claim");
  assert.equal(resolveTaskmarketEffectiveMode("bounty"), "bounty");
  assert.equal(resolveTaskmarketEffectiveMode("benchmark"), "benchmark");
  assert.equal(resolveTaskmarketEffectiveMode("auction-priority-settlement"), "auction");
  assert.equal(resolveTaskmarketEffectiveMode("pitch"), "pitch");
  assert.equal(resolveTaskmarketEffectiveMode("campaign"), "campaign");

  // P0-F5: Balance pre-check differentiates sufficient, insufficient, unavailable RPC error, and unknown states.
  assert.equal(checkTaskmarketBalanceSufficiency(1_000_000, { stableMicroUsd: 2_000_000, stableSymbol: "USDC", rpcError: null }, "Base Mainnet").status, "ok");
  const short = checkTaskmarketBalanceSufficiency(5_000_000, { stableMicroUsd: 1_250_000, stableSymbol: "USDC", rpcError: null }, "Base Mainnet");
  assert.equal(short.status, "insufficient");
  assert.match(short.message ?? "", /Needs \$5\.00 USDC on Base Mainnet \(balance: \$1\.25\)/);
  const rpcErr = checkTaskmarketBalanceSufficiency(5_000_000, { stableMicroUsd: 0, stableSymbol: "OUSD", rpcError: "503" }, "Tempo Mainnet");
  assert.equal(rpcErr.status, "unavailable");
  assert.equal(checkTaskmarketBalanceSufficiency(5_000_000, null, "Base Mainnet").status, "unknown");

  // P1-F13: Never print "$0 Local" unless rec.installed && rec.fitsHardware.
  assert.deepEqual(
    formatTaskmarketModelHint({ modelId: "qwen3-8b-q4", installed: true, fitsHardware: true, missingCapability: null }, 1),
    { label: "$0 Local", needsInstall: false, tone: "ok" },
  );
  const notInstalled = formatTaskmarketModelHint({ modelId: "qwen3-8b-q4", installed: false, fitsHardware: true, missingCapability: null }, 0);
  assert.equal(notInstalled.label.includes("$0 Local"), false);
  assert.equal(notInstalled.needsInstall, true);
  assert.match(notInstalled.label, /Recommended: qwen3-8b-q4 · Not installed/);
  const tightRam = formatTaskmarketModelHint({ modelId: "qwen3-32b", installed: true, fitsHardware: false, missingCapability: "Requires >= 24 GiB RAM." }, 1);
  assert.equal(tightRam.label.includes("$0 Local"), false);
  assert.equal(tightRam.tone, "warn");
  const zeroModels = formatTaskmarketModelHint(null, 0);
  assert.equal(zeroModels.label.includes("$0 Local"), false);
  assert.equal(zeroModels.needsInstall, true);

  // P1-F17: Grant expiry and rolling 24h fee exhaustion detection.
  const nowMs = Date.parse("2026-12-15T12:00:00Z");
  assert.deepEqual(
    computeTaskmarketGrantStatus({ rollingFeeAllowanceMicroUsd: 500_000, feeSpentMicroUsd: 500_000, expiresAt: "2026-12-14T00:00:00Z", maxActiveCommitments: 1 }, nowMs),
    { expired: true, feeRemainingMicroUsd: 0, feeExhausted: true },
  );
  assert.deepEqual(
    computeTaskmarketGrantStatus({ rollingFeeAllowanceMicroUsd: 500_000, feeSpentMicroUsd: 100_000, expiresAt: "2027-01-01T00:00:00Z", maxActiveCommitments: 2 }, nowMs),
    { expired: false, feeRemainingMicroUsd: 400_000, feeExhausted: false },
  );
});
