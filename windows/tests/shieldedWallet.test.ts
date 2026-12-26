import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  FALLBACK_SHIELDED_CHAINS,
  HARDWARE_TX_SIGNING_DISCLOSURE,
  buildActivityCsv,
  buildActivityReceiptJson,
  chainDisplayName,
  chainIdToNetworkKey,
  evaluateClearSignApprovalGate,
  evaluatePhase3SwapHints,
  evaluatePrivacyAuditChecks,
  evaluatePrivacyHints,
  formatAiTargetLabel,
  formatBpsPercent,
  formatHardwareModelName,
  formatHardwareTransport,
  formatShieldedCeiling,
  formatShieldedEntry,
  formatShieldedUnits,
  hasClearSignTxChanged,
  isMainnetChainId,
  isQuoteExpired,
  isSweepDestinationAllowed0zk,
  networkKeyToChainId,
  neutralizeCsvCell,
  parseShieldedAmount,
  railBadgeLabel,
  shortShieldedAddress,
  snapToCleanBucket,
  summarizeTechnicalError,
} from "../src/lib/shieldedWallet.ts";
import {
  dollarsToCents,
  ethText,
  exactUsd,
  formatMicroUsd,
  formatRelativeTime,
  parseArcUsd,
  resolveAppRouteStatus,
} from "../src/types/cloak.ts";
import type {
  PoolBucketDto,
  ShieldedActivityEntryDto,
  ShieldedNoteDto,
} from "../src/types/shieldedWallet.ts";

test("BigInt formatting, ceiling, and decimal parsing avoid floating-point drift", () => {
  assert.equal(formatShieldedUnits("1250500000", 6, "USDC"), "1,250.5 USDC");
  // Truncates instead of rounding up available balance
  assert.equal(formatShieldedUnits("1999999999999999999", 18, "ETH"), "1.999999 ETH");
  // Ceiling rounds up network fee bounds
  assert.equal(formatShieldedCeiling("1000000000001", 18, "ETH"), "0.000002 ETH");
  assert.equal(formatShieldedEntry("100000000", 6), "100");

  assert.deepEqual(parseShieldedAmount("100.25", 6), {
    ok: true,
    units: "100250000",
  });
  assert.deepEqual(parseShieldedAmount("1,250.5", 6), {
    ok: true,
    units: "1250500000",
  });
  assert.deepEqual(parseShieldedAmount("1,000,000", 6), {
    ok: true,
    units: "1000000000000",
  });
  // WL13: European decimal commas and single-comma ambiguous values must fail closed (never 10x/1000x sends)
  for (const badComma of ["1,5", "0,25", "0,50", "12,99", "1,500", "1.000,5", "1,5.2"]) {
    assert.deepEqual(parseShieldedAmount(badComma, 6), { ok: false, reason: "invalid" }, `badComma=${badComma}`);
    assert.equal(parseArcUsd(badComma), null, `parseArcUsd(${badComma})`);
  }
  assert.equal(parseArcUsd("100.25"), 100_250_000);
  assert.equal(parseArcUsd("$1,250.5"), 1_250_500_000);
  assert.equal(parseArcUsd("1,000,000"), 1_000_000_000_000);
  assert.equal(parseArcUsd(".5"), 500_000);
  assert.equal(parseArcUsd("."), null);
  assert.equal(resolveAppRouteStatus({ localOnly: false, route: "venice", allowedAlternatives: [] }, "localOnly", "local", false).blocked, true);
  assert.equal(resolveAppRouteStatus({ localOnly: false, route: "venice", allowedAlternatives: [] }, "anonCloud", "local", false).blocked, true);
  assert.equal(resolveAppRouteStatus({ localOnly: false, route: "venice", allowedAlternatives: [] }, "anonCloud", "local", true).route, "zkapi");
  assert.equal(resolveAppRouteStatus({ localOnly: false, route: "venice", allowedAlternatives: ["local"] }, "localOnly", "local", false).route, "local");
  assert.deepEqual(parseShieldedAmount("0.1234567", 6), {
    ok: false,
    reason: "tooPrecise",
  });
  assert.deepEqual(parseShieldedAmount("0", 6), { ok: false, reason: "zero" });
  assert.deepEqual(parseShieldedAmount("abc", 6), { ok: false, reason: "invalid" });
  assert.equal(
    shortShieldedAddress("0zk1qy9876543210abcdef1234"),
    "0zk1qy9..1234"
  );
  assert.equal(
    shortShieldedAddress("st:eth:0x02a1b2c3d4e5f60718293a4b5c6d7e8f901234567890abcdef1234567890abcd5a56"),
    "st:eth:0x02a1..5a56"
  );
  assert.equal(
    shortShieldedAddress("st:base:0x99887766554433221100ffeeddccbbaa11223344"),
    "st:base:0x9988..3344"
  );
});

test("Privacy Hints flag non-Tor transport, dust, unique amounts, round-trip timing, and split-batch", () => {
  const buckets: PoolBucketDto[] = [
    { token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", symbol: "USDC", label: "100 USDC", amountUnits: "100000000", decimals: 6, depositCount: 412, withdrawCount: 380, recent24hCount: 19 },
    { token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", symbol: "USDC", label: "1,000 USDC", amountUnits: "1000000000", decimals: 6, depositCount: 289, withdrawCount: 254, recent24hCount: 11 },
  ];
  const nowMs = Date.parse("2026-12-06T03:00:00Z");
  const recentActivity: ShieldedActivityEntryDto[] = [{ id: "dep-1", timestamp: "2026-12-06T01:30:00Z", kind: "deposit", token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", symbol: "USDC", decimals: 6, amountUnits: "1500000000", feeUnits: "3750000", counterparty: "0x1111222233334444555566667777888899990000", txHash: "0xaaa", blockNumber: 26559001, status: "confirmed", memo: null }];
  const notes: ShieldedNoteDto[] = [
    { id: "n1", token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", symbol: "USDC", decimals: 6, amountUnits: "800000000", lockState: "spendable", lockReason: "Spendable now.", unlocksAt: null, blockNumber: 26558000, commitmentShort: "0x9a1f..3c44", txHash: null },
    { id: "n2", token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", symbol: "USDC", decimals: 6, amountUnits: "700000000", lockState: "spendable", lockReason: "Spendable now.", unlocksAt: null, blockNumber: 26559001, commitmentShort: "0x4e2d..81aa", txHash: null },
  ];
  const ids = evaluatePrivacyHints({ kind: "withdraw", symbol: "USDC", decimals: 6, amountUnits: "1500000000", transportMode: "directDegraded", buckets, recentActivity, notes, nowMs }).map((h) => h.id);
  for (const exp of ["transport-direct-degraded", "amount-unique", "timing-round-trip", "split-batch"]) assert.ok(ids.includes(exp));
  assert.deepEqual(evaluatePrivacyHints({ kind: "deposit", symbol: "USDC", decimals: 6, amountUnits: "2500000", transportMode: "tor", buckets, recentActivity: [], notes: [], nowMs }).map((h) => h.id), ["amount-dust"]);
  assert.equal(evaluatePrivacyHints({ kind: "deposit", symbol: "USDC", decimals: 6, amountUnits: "100000000", transportMode: "tor", buckets, recentActivity: [], notes: [], nowMs }).length, 0);
});

test("CSV export neutralizes formula injection and redacts sensitive fields by default", () => {
  assert.equal(neutralizeCsvCell('=HYPERLINK("https://evil.test","click")'), '"\'=HYPERLINK(""https://evil.test"",""click"")"');
  assert.equal(neutralizeCsvCell("+cmd|' /C calc'!A0"), "'+cmd|' /C calc'!A0"); assert.equal(neutralizeCsvCell("-1+1"), "'-1+1");
  assert.equal(neutralizeCsvCell("@SUM(A1:A2)"), "'@SUM(A1:A2)"); assert.equal(neutralizeCsvCell("   =1+1"), "'   =1+1"); assert.equal(neutralizeCsvCell("confirmed"), "confirmed");
  const entries: ShieldedActivityEntryDto[] = [{ id: "act-1", timestamp: "2026-12-06T02:15:00Z", kind: "withdraw", token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", symbol: "USDC", decimals: 6, amountUnits: "100000000", feeUnits: "250000", counterparty: "0x1111222233334444555566667777888899990000", txHash: "0xdeadbeefcafebabe", blockNumber: 26559011, status: "confirmed", memo: "=SUM(A1:A9)" }];
  const redactedCsv = buildActivityCsv(entries, false), unredactedCsv = buildActivityCsv(entries, true);
  assert.ok(redactedCsv.includes("[REDACTED]") && !redactedCsv.includes("0x11112222") && !redactedCsv.includes("0xdeadbeef") && !redactedCsv.includes("SUM"));
  assert.ok(unredactedCsv.includes("0x1111222233334444555566667777888899990000") && unredactedCsv.includes("'=SUM(A1:A9)"));
  const redactedJson = JSON.parse(buildActivityReceiptJson(entries, false));
  assert.equal(redactedJson.redacted, true); assert.equal(redactedJson.entries[0].counterparty, "[REDACTED]");
  assert.equal(redactedJson.entries[0].txHash, "[REDACTED]"); assert.equal(redactedJson.entries[0].memo, "[REDACTED]");
});

test("Phase 3B multi-chain helpers, swap privacy hints, and quote expiration behave deterministically", () => {
  assert.equal(formatBpsPercent(50), "0.50%"); assert.equal(formatBpsPercent(250), "2.50%");
  assert.equal(railBadgeLabel("cow"), "CoW Protocol"); assert.equal(railBadgeLabel("across"), "Across"); assert.equal(railBadgeLabel("cctp"), "CCTP");
  assert.equal(chainDisplayName(8453), "Base"); assert.equal(chainDisplayName(5042), "Arc"); assert.equal(chainIdToNetworkKey(42161), "arbitrum"); assert.equal(networkKeyToChainId("base"), 8453);
  assert.equal(isQuoteExpired(1000, 999), false); assert.equal(isQuoteExpired(1000, 1000), true);
  const ids = evaluatePhase3SwapHints({ sellAmountDecimal: "123.4567", sellSymbol: "USDC", sourceChainId: 1, destinationChainId: 8453, transportMode: "directDegraded", hasIsolatedTorCircuit: false, priceImpactBps: 180 }).map((h) => h.id);
  for (const exp of ["phase3-tor-isolation", "phase3-unique-swap-amount", "phase3-cross-chain-timing", "phase3-elevated-impact"]) assert.ok(ids.includes(exp));
  assert.equal(evaluatePhase3SwapHints({ sellAmountDecimal: "100", sellSymbol: "USDC", sourceChainId: 1, destinationChainId: 1, transportMode: "tor", hasIsolatedTorCircuit: true, priceImpactBps: 18 }).length, 0);
});

test("Phase 4C hardware formatting, 0zk-only sweep guard, and privacy audit checks behave fail-closed", () => {
  assert.equal(formatHardwareModelName("nano_s"), "Ledger Nano S (EOL)");
  assert.equal(formatHardwareModelName("nano_x"), "Ledger Nano X");
  assert.equal(formatHardwareModelName("trezor_safe_5"), "Trezor Safe 5");
  assert.equal(formatHardwareTransport("usb_hid"), "USB HID");
  assert.equal(formatHardwareTransport("bluetooth"), "Bluetooth (blocked)");
  assert.equal(formatAiTargetLabel("veniceBaseUsdc"), "Venice (Base USDC)");

  const own0zk = "0zk1qy9f8c2a4d71e5082a9b1407c3e6812d9a44f7c108e29b31654a90cd";
  const publicEoa = "0x742d35Cc6634C0532925a3b844Bc454e4438f44e";

  // Public 0x EOA strictly refused
  const eoaRes = isSweepDestinationAllowed0zk(publicEoa, own0zk);
  assert.equal(eoaRes.allowed, false);
  assert.ok(eoaRes.reason?.includes("0x EOA"));

  // Foreign 0zk refused
  const foreignRes = isSweepDestinationAllowed0zk(
    "0zk1qzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
    own0zk
  );
  assert.equal(foreignRes.allowed, false);

  // Own 0zk allowed
  assert.deepEqual(isSweepDestinationAllowed0zk(own0zk, own0zk), {
    allowed: true,
    reason: null,
  });

  const baseAudit = { chainId: 1, auditedAtUnix: 1780000000, stateFileEncryptedV2: true, statePermissionsOctal: "0600", opaqueStateFilename: true, artifactsVerifiedCount: 6, artifactsTotalPinned: 6, tamperedArtifactPaths: [] as string[], rpcQuorumCount: 3, rpcQuorumAgreed: true, chainlinkLive: true, ethUsdPrice: "2500.00", usdcUsdPrice: "1.00", oracleAgeSeconds: 30, poiPosture: "enforced", tlsResumptionDisabled: true, ephemeralVaultCount: 2, ephemeralReuseCount: 0, mainEoaCollisionCount: 0, consumedQuoteCount: 2 };
  assert.equal(evaluatePrivacyAuditChecks(baseAudit).every((c) => c.passed), true);
  const degraded = evaluatePrivacyAuditChecks({ ...baseAudit, artifactsVerifiedCount: 5, tamperedArtifactPaths: ["circuit.zkey"], ephemeralReuseCount: 1 });
  assert.equal(degraded.find((c) => c.id === "pinned-artifacts")?.passed, false);
  assert.equal(degraded.find((c) => c.id === "pinned-artifacts")?.status, "attention");
  assert.equal(degraded.find((c) => c.id === "ephemeral-isolation")?.passed, false);
  const uncached = evaluatePrivacyAuditChecks({ ...baseAudit, artifactsVerifiedCount: 0, ephemeralVaultCount: 0, consumedQuoteCount: 0 });
  assert.equal(uncached.find((c) => c.id === "pinned-artifacts")?.status, "pending");
  assert.match(uncached.find((c) => c.id === "pinned-artifacts")?.detail ?? "", /pre-warm/i);

  // Honest Kohaku POI/ASP check: disabled/none/unverified/empty never pass; unsynced or testchain stays pending.
  for (const badPosture of ["disabled", "unverified", "none", ""]) {
    const poi = evaluatePrivacyAuditChecks({ ...baseAudit, poiPosture: badPosture }).find((c) => c.id === "poi-tls");
    assert.equal(poi?.passed, false, `poiPosture=${badPosture} must never pass`);
    assert.equal(poi?.status, "attention", `poiPosture=${badPosture} must require attention`);
  }
  for (const pendingAudit of [
    { ...baseAudit, poiPosture: "local-merkle-poi", poiSynced: false },
    { ...baseAudit, poiPosture: "privacy-pools-asp-only", poiSynced: false },
    { ...baseAudit, poiPosture: "disabled-testchain" },
    { ...baseAudit, poiPosture: "local-testchain" },
  ]) {
    const poi = evaluatePrivacyAuditChecks(pendingAudit).find((c) => c.id === "poi-tls");
    assert.equal(poi?.passed, false);
    assert.equal(poi?.status, "pending");
  }
  const syncedPoi = evaluatePrivacyAuditChecks({ ...baseAudit, poiPosture: "privacy-pools-asp-only", poiSynced: true }).find((c) => c.id === "poi-tls");
  assert.equal(syncedPoi?.passed, true);
  assert.equal(syncedPoi?.status, "passed");

  // Offline Chainlink oracle reports pending (not attention/failed); online stale oracle reports attention.
  const offlineOracle = evaluatePrivacyAuditChecks({ ...baseAudit, chainlinkLive: false, ethUsdPrice: null, usdcUsdPrice: null, oracleAgeSeconds: null }, false).find((c) => c.id === "chainlink-oracle");
  assert.equal(offlineOracle?.passed, false);
  assert.equal(offlineOracle?.status, "pending");
  assert.match(offlineOracle?.detail ?? "", /offline/i);
  const onlineStaleOracle = evaluatePrivacyAuditChecks({ ...baseAudit, chainlinkLive: false, ethUsdPrice: null, usdcUsdPrice: null, oracleAgeSeconds: null }, true).find((c) => c.id === "chainlink-oracle");
  assert.equal(onlineStaleOracle?.status, "attention");

  // Adversarial privacy hints: self-address & persona collisions force ack; 18-decimal DAI dust detected.
  const ownAddr = "0x1111111111111111111111111111111111111111";
  const personaAddr = "0x2222222222222222222222222222222222222222";
  const selfCollision = evaluatePrivacyHints({ kind: "withdraw", symbol: "USDC", decimals: 6, amountUnits: "100000000", transportMode: "tor", buckets: [], recentActivity: [], notes: [], recipientAddress: ownAddr.toUpperCase(), ownDepositAddress: ownAddr });
  assert.equal(selfCollision.some((h) => h.id === "self-address-collision" && h.requiresAck), true);
  const personaCollision = evaluatePrivacyHints({ kind: "withdraw", symbol: "DAI", decimals: 18, amountUnits: "5000000000000000000", transportMode: "tor", buckets: [], recentActivity: [], notes: [], recipientAddress: personaAddr, knownPersonas: [{ label: "Venice", address: personaAddr }] });
  assert.equal(personaCollision.some((h) => h.id === "persona-collision" && h.requiresAck), true);
  assert.equal(personaCollision.some((h) => h.id === "amount-dust"), true);
});

test("Audit hardening & break-ui formatters handle positive sub-micro dust, NaN, invalid dates, and verbose RPC errors", () => {
  assert.equal(formatShieldedUnits("1", 18, "ETH"), "<0.000001 ETH"); assert.equal(formatShieldedUnits("0", 18, "ETH"), "0 ETH");
  assert.equal(formatShieldedEntry("1", 18), "0.000000000000000001"); assert.equal(ethText("1"), "<0.000001 ETH"); assert.equal(ethText("0"), "0 ETH");
  assert.equal(dollarsToCents(0.004), "<$0.01"); assert.equal(dollarsToCents(Number.NaN), "$0.00");
  assert.equal(formatMicroUsd(50), "<$0.0001"); assert.equal(formatMicroUsd(Number.POSITIVE_INFINITY), "$0.00");
  assert.equal(exactUsd(Number.NaN), "$0.00"); assert.equal(exactUsd(-500), "$0.00");
  assert.equal(formatRelativeTime("not-a-date"), "Unknown"); assert.equal(formatRelativeTime(new Date(Date.now() + 120_000).toISOString()), "just now");
  assert.ok(FALLBACK_SHIELDED_CHAINS.some((c) => c.chainId === 1 && c.hasNativeRailgunPool));
  assert.ok(FALLBACK_SHIELDED_CHAINS.some((c) => c.chainId === 8453 && !c.hasNativeRailgunPool));
  const shortErr = summarizeTechnicalError("Error: Insufficient USDC balance.");
  assert.equal(shortErr.summary, "Insufficient USDC balance."); assert.equal(shortErr.detail, null);
  const verboseErr = summarizeTechnicalError(`Error: execution reverted: custom error 0x${"ab".repeat(48)}\n{"code":-32000,"data":"0x123456"}`);
  assert.ok(verboseErr.summary.length <= 151 && verboseErr.detail && verboseErr.detail.includes("-32000"));
  // Anti-footgun guardrails: self-address, clipped persona collision, offline caution, jagged exit, grouped snap remainder
  const riskHints = evaluatePrivacyHints({
    kind: "withdraw", symbol: "USDC", decimals: 6, amountUnits: "137420000", transportMode: "offline", buckets: [],
    recentActivity: [{ id: "d1", timestamp: new Date(Date.now() - 600_000).toISOString(), kind: "deposit", symbol: "USDC", amountUnits: "137420000", decimals: 6, feeUnits: null, status: "confirmed", blockNumber: 1, counterparty: null, txHash: null, memo: null }],
    notes: [], recipientAddress: "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", ownDepositAddress: "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    availableBalanceUnits: "137420000", usesRelayer: false,
  });
  assert.ok(["transport-offline", "self-address-collision", "self-eoa-broadcast", "jagged-full-exit", "round-trip-amount"].every((id) => riskHints.some((h) => h.id === id)));
  const personaHints = evaluatePrivacyHints({ kind: "withdraw", symbol: "USDC", decimals: 6, amountUnits: "100000000", transportMode: "tor", buckets: [], recentActivity: [], notes: [], recipientAddress: "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", knownPersonas: [{ label: "Aleksandra Wiśniewska-Kowalczyk · Benachrichtigungseinstellungen", address: "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" }] });
  assert.ok(personaHints.find((h) => h.id === "persona-collision")?.title.includes("…"));
  assert.equal(snapToCleanBucket(12_345_678.9, "USDC")?.rem, "12,344,678.90 USDC");
});

test("Windows/Linux clear-sign approval gate enforces mainnet opt-in, mutation guard, risk ack, and honest hardware disclosure", () => {
  assert.equal(isMainnetChainId(1), true);
  assert.equal(isMainnetChainId(8453), true);
  assert.equal(isMainnetChainId(42161), true);
  assert.equal(isMainnetChainId(137), true);
  assert.equal(isMainnetChainId(31337), false);
  assert.equal(isMainnetChainId(11155111), false);

  const tx = {
    chainId: 1,
    nonce: 4,
    maxPriorityFeePerGasWei: "100000000",
    maxFeePerGasWei: "2000000000",
    gasLimit: 65000,
    to: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
    valueWei: "0",
    dataHex: "0x095ea7b3",
  };
  const preview = {
    requiresExplicitRiskAck: false,
    binding: {
      chainId: 1,
      txSigningHashHex: "0x11",
      txFieldsDigestHex: "0x22",
      localClearSigningDigestHex: "0x33",
      humanIntent: {
        actionSummary: "Revoke USDC allowance",
        chainId: 1,
        recipientDisplay: "0xC92E8bdf79f0507f65a392b0ab4667716BFE0110",
        assetSymbol: "USDC",
        amountDecimal: "0",
        maxNetworkFeeWei: "130000000000000",
        protocolProfileId: "cloak-eip1559-erc7730/v1",
      },
    },
  };

  assert.match(
    evaluateClearSignApprovalGate({ chainId: 1, preview, mutated: false, isOffline: false, allowMainnet: false, riskAcknowledged: false }) ?? "",
    /Mainnet broadcast is off by default/,
  );
  assert.equal(
    evaluateClearSignApprovalGate({ chainId: 1, preview, mutated: false, isOffline: false, allowMainnet: true, riskAcknowledged: false }),
    null,
  );
  const sepoliaPreview = { ...preview, binding: { ...preview.binding, chainId: 11155111 } };
  assert.equal(
    evaluateClearSignApprovalGate({ chainId: 11155111, preview: sepoliaPreview, mutated: false, isOffline: false, allowMainnet: false, riskAcknowledged: false }),
    null,
  );
  assert.match(
    evaluateClearSignApprovalGate({ chainId: 1, preview, mutated: false, isOffline: true, allowMainnet: true, riskAcknowledged: true }) ?? "",
    /Offline mode/,
  );
  assert.match(
    evaluateClearSignApprovalGate({ chainId: 1, preview: { ...preview, requiresExplicitRiskAck: true }, mutated: false, isOffline: false, allowMainnet: true, riskAcknowledged: false }) ?? "",
    /safety warning/,
  );
  // Watchdog P1-4a/b: bound requiresExplicitRiskAck on binding still blocks even if top-level flag is false or risks are empty
  assert.match(
    evaluateClearSignApprovalGate({
      chainId: 11155111,
      preview: { ...sepoliaPreview, requiresExplicitRiskAck: false, binding: { ...sepoliaPreview.binding, requiresExplicitRiskAck: true } },
      mutated: false,
      isOffline: false,
      allowMainnet: false,
      riskAcknowledged: false,
    }) ?? "",
    /safety warning/,
  );
  assert.equal(
    evaluateClearSignApprovalGate({
      chainId: 11155111,
      preview: { ...sepoliaPreview, requiresExplicitRiskAck: false, binding: { ...sepoliaPreview.binding, requiresExplicitRiskAck: true } },
      mutated: false,
      isOffline: false,
      allowMainnet: false,
      riskAcknowledged: true,
    }),
    null,
  );
  assert.equal(hasClearSignTxChanged(tx, { ...tx }), false);
  assert.equal(hasClearSignTxChanged(tx, { ...tx, nonce: 5 }), true);
  assert.equal(hasClearSignTxChanged(tx, { ...tx, valueWei: "1" }), true);
  assert.equal(hasClearSignTxChanged(tx, { ...tx, dataHex: "0x095ea7b4" }), true);
  assert.match(
    evaluateClearSignApprovalGate({ chainId: 1, preview, mutated: true, isOffline: false, allowMainnet: true, riskAcknowledged: true }) ?? "",
    /changed after review/,
  );
  assert.match(HARDWARE_TX_SIGNING_DISCLOSURE, /NOT yet been independently verified on real hardware/);
});

test("Tier A-6 & Tier B-1: PROD builds hide unsweepable ERC-5564 stealth URI and dev-gated Allowances dead-end", () => {
  const repoRoot = resolve(import.meta.dirname, "../..");
  const readLF = (rel: string) => readFileSync(resolve(repoRoot, rel), "utf8").replace(/\r\n/g, "\n");
  const winView = readLF("windows/src/views/ShieldedWalletView.tsx");
  assert.match(winView, /const stealthPromise:\s*Promise<StealthAddressInfoDto \| null>\s*=\s*import\.meta\.env\.DEV\s*\?\s*shieldedWalletIpc\.stealthAddress\(\)\s*:\s*Promise\.resolve\(null\)/);
  assert.match(winView, /import\.meta\.env\.DEV\s*&&\s*stealth\?\.stealthMetaAddressUri\s*\?\s*\["Stealth address"/);

  const gpuiPfShell = readLF("desktop/crates/cloak-desktop/src/spheres/private_funds/shell.rs");
  const gpuiPfPanels = readLF("desktop/crates/cloak-desktop/src/spheres/private_funds/rail_panels.rs");
  const gpuiPfModals = readLF("desktop/crates/cloak-desktop/src/spheres/private_funds/modals.rs");
  const gpuiSettingsSchema = readLF("desktop/crates/cloak-desktop/src/spheres/settings/schema.rs");
  const gpuiCustodyOps = readLF(
    "desktop/crates/cloak-desktop-service/src/domains/wallet_review/custody_bridge/operations.rs",
  );
  const gpuiCustodySidecar = readLF(
    "desktop/crates/cloak-desktop-service/src/domains/wallet_review/custody_bridge/sidecar.rs",
  );
  const gpuiCustodyDispatch = readLF(
    "desktop/crates/cloak-desktop-service/src/domains/wallet_review/custody_bridge/dispatch.rs",
  );
  assert.doesNotMatch(gpuiPfShell, /stealthAddress|stealthMetaAddressUri|Stealth address/);
  assert.doesNotMatch(gpuiPfPanels, /stealthAddress|stealthMetaAddressUri|Stealth address/);
  assert.doesNotMatch(gpuiPfModals, /stealthAddress|stealthMetaAddressUri|Stealth address/);
  assert.doesNotMatch(gpuiSettingsSchema, /priv\.stealth|stealthMetaAddressUri/);
  assert.doesNotMatch(gpuiCustodyOps, /wallet_rpc\("stealthAddress"|stealthMetaAddressUri/);
  // GPUI replaced the legacy Swift Allowances dead-end with live Tor-routed scan + Clear-Sign revoke.
  assert.match(gpuiPfModals, /fn render_allowance_manager_modal\(/);
  assert.match(gpuiCustodyOps, /wallet_rpc\("allowanceScan", req, true\)/);
  assert.match(gpuiCustodySidecar, /wallet_rpc\(\s*"allowanceRevokeBuild",/);
  assert.match(gpuiCustodyDispatch, /"allowanceRevokeBroadcast"/);
});

test("Audit §3: post-auth policy re-checks, strict offline enforcement, and honest broadcast recovery", () => {
  const repoRoot = resolve(import.meta.dirname, "../..");

  // 1. Windows/Linux strict offline & post-auth stability checks
  const winShielded = readFileSync(resolve(repoRoot, "windows/src-tauri/src/shielded_wallet.rs"), "utf8");
  assert.match(winShielded, /fn effective_wallet_profile\(cfg: &cloak_core::CloakConfig\)/);
  assert.match(winShielded, /compute_transport_status[\s\S]*?effective_wallet_profile\(&cfg\)/);
  assert.match(winShielded, /spawn_engine_for_network[\s\S]*?effective_wallet_profile\(&cfg\)/);
  assert.match(winShielded, /"send"\s*=>\s*\{[\s\S]*?w\.require_owner_stable\(/);
  assert.match(winShielded, /"revealPhrase"\s*=>\s*\{[\s\S]*?w\.require_owner_stable\(/);
  assert.match(winShielded, /"exportViewingKey"\s*=>\s*\{[\s\S]*?w\.require_owner_stable\(/);

  const winZcash = readFileSync(resolve(repoRoot, "windows/src-tauri/src/zcash_wallet.rs"), "utf8");
  assert.match(winZcash, /effective_wallet_profile/);
  assert.match(winZcash, /"authorizeAndSend"\s*=>\s*\{[\s\S]*?require_owner\([\s\S]*?require_terms\(\)\?/);

  // 2. Windows/Linux UI: no misleading green tone on non-confirmed Phase 3 receipts + stale chain reset
  const winSwapPanel = readFileSync(resolve(repoRoot, "windows/src/components/ShieldedPrivateSwapPanel.tsx"), "utf8");
  assert.doesNotMatch(winSwapPanel, /AlertBanner tone="ok" role="status" title=\{rec\.title\}/);
  assert.match(winSwapPanel, /rec\.status === "confirmed" \? "ok" : rec\.status === "failed" \? "err" : "warn"/);

  const winSignerPanel = readFileSync(resolve(repoRoot, "windows/src/components/WalletSignerToolsPanel.tsx"), "utf8");
  assert.match(winSignerPanel, /useEffect\(\(\)\s*=>\s*\{[\s\S]*?setReview\(null\);[\s\S]*?setOutcome\(null\);[\s\S]*?\}, \[activeChainId, publicAddress\]\)/);

  // 3. GPUI Rust post-auth re-verification, strict offline enforcement, & honest broadcast recovery
  const gpuiDispatch = readFileSync(
    resolve(repoRoot, "desktop/crates/cloak-desktop-service/src/domains/wallet_review/custody_bridge/dispatch.rs"),
    "utf8",
  );
  assert.match(
    gpuiDispatch,
    /verify_and_consume_presence\([\s\S]*?plan\.service_generation != live_gen \|\| plan\.policy_epoch != live_epoch/,
  );
  assert.match(gpuiDispatch, /if posture\.network_blocked\(\) \{/);
  assert.match(gpuiDispatch, /stage: "submitted"\.into\(\),[\s\S]*?persist_clear_sign_dispatch_outcome\(/);
  assert.match(gpuiDispatch, /outcome\.stage = if refused \{ "failed" \} else \{ "outcome_unknown" \}\.into\(\);/);
  assert.match(gpuiDispatch, /fn preview_eip1559_tx\([\s\S]*?"clearSignPreview"/);
  assert.match(gpuiDispatch, /if let Some\(updated\) = preview\.get\("tx"\)/);

  const gpuiSidecar = readFileSync(
    resolve(repoRoot, "desktop/crates/cloak-desktop-service/src/domains/wallet_review/custody_bridge/sidecar.rs"),
    "utf8",
  );
  assert.match(gpuiSidecar, /is_presence_authorized\(self\.owner_principal_id, &self\.device_id, presence, true\)/);
  assert.match(gpuiSidecar, /now\.locked \|\| now\.network_blocked\(\) \|\| now\.sgen != p\.sgen \|\| now\.epoch != p\.epoch/);

  const gpuiModals = readFileSync(
    resolve(repoRoot, "desktop/crates/cloak-desktop/src/spheres/private_funds/modals.rs"),
    "utf8",
  );
  assert.match(gpuiModals, /spawn_owner_presence_op\([\s\S]*?eval_clear_sign_guard\([\s\S]*?!g\.stale[\s\S]*?!g\.posture_blocked/);

  const gpuiModels = readFileSync(
    resolve(repoRoot, "desktop/crates/cloak-desktop/src/spheres/private_funds/models.rs"),
    "utf8",
  );
  assert.match(
    gpuiModels,
    /AwaitingSignature\s*\|\s*ActivityOutcome::Submitted\s*\|\s*ActivityOutcome::OutcomeUnknown => T::SecurityOrange/,
  );
  assert.match(gpuiModels, /ActivityOutcome::Confirmed => T::LiveGreen,/);
  assert.match(gpuiModels, /TxStatus::Confirmed if tx\.receipt_verified => ActivityOutcome::Confirmed,/);

  const gpuiBoundless = readFileSync(
    resolve(repoRoot, "desktop/crates/cloak-desktop-service/src/domains/door_gateway/boundless.rs"),
    "utf8",
  );
  assert.match(
    gpuiBoundless,
    /request_owner_presence\(&prompt, generation\)[\s\S]*?pending_presence_nonces\.remove[\s\S]*?can_use_boundless\(\)/,
  );

  const gpuiZkapi = readFileSync(
    resolve(repoRoot, "desktop/crates/cloak-desktop-service/src/domains/door_gateway/zkapi.rs"),
    "utf8",
  );
  assert.match(
    gpuiZkapi,
    /request_owner_presence\(&reason, gen_for_presence\)[\s\S]*?pending_presence_nonces\.remove[\s\S]*?quote_expires_at_ms/,
  );

  const gpuiOpenrouter = readFileSync(
    resolve(repoRoot, "desktop/crates/cloak-desktop-service/src/domains/openrouter_credits/purchase.rs"),
    "utf8",
  );
  const recheck = gpuiOpenrouter.slice(
    gpuiOpenrouter.indexOf("let recheck ="),
    gpuiOpenrouter.indexOf("request_owner_presence(&prompt, generation)"),
  );
  assert.match(recheck, /openrouter_net_posture\(requested_via_tor\)\? != posture/);
  assert.match(recheck, /quote\.validate_for_tempo_offer\(token, Utc::now\(\)\)\?/);
  const quote = readFileSync(resolve(repoRoot, "core/crates/cloak-core/src/openrouter_credits.rs"), "utf8");
  assert.match(quote, /fn validate_for_tempo_offer\([\s\S]*?self\.is_expired\(now\)/);
  assert.match(
    gpuiOpenrouter,
    /request_owner_presence\(&prompt, generation\)[\s\S]*?pending_presence_nonces\.remove[\s\S]*?recheck\(\)\?;/,
  );
  assert.match(gpuiOpenrouter, /OpenRouterPurchasePhase::PossiblySent[\s\S]*?submit_openrouter_tempo_purchase\(/);

  const gpuiCloudBridge = readFileSync(
    resolve(repoRoot, "desktop/crates/cloak-desktop/src/spheres/cloud/overview.rs"),
    "utf8",
  );
  assert.match(gpuiCloudBridge, /CrossRailBridgePolicy::validate\(/);
  assert.match(gpuiCloudBridge, /this\.service\.door_gateway_spend_policy\(\) != policy_chk/);

  // 4. Shared wallet engine single-use clear-sign / Safe consumption & unknown-outcome recording
  const engineSession = readFileSync(resolve(repoRoot, "wallet/engine/src/session.rs"), "utf8");
  assert.match(engineSession, /reserve_clear_sign_binding\("eip1559"/);
  assert.match(engineSession, /reserve_clear_sign_binding\("safe"/);
  assert.match(engineSession, /clear_sign broadcast_outcome_unknown/);
});
