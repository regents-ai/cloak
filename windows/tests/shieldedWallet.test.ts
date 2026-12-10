import test from "node:test";
import assert from "node:assert/strict";
import {
  FALLBACK_SHIELDED_CHAINS,
  buildActivityCsv,
  buildActivityReceiptJson,
  chainDisplayName,
  chainIdToNetworkKey,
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
  isQuoteExpired,
  isSweepDestinationAllowed0zk,
  networkKeyToChainId,
  neutralizeCsvCell,
  parseShieldedAmount,
  railBadgeLabel,
  shortShieldedAddress,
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
    {
      token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
      symbol: "USDC",
      label: "100 USDC",
      amountUnits: "100000000",
      decimals: 6,
      depositCount: 412,
      withdrawCount: 380,
      recent24hCount: 19,
    },
    {
      token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
      symbol: "USDC",
      label: "1,000 USDC",
      amountUnits: "1000000000",
      decimals: 6,
      depositCount: 289,
      withdrawCount: 254,
      recent24hCount: 11,
    },
  ];
  const nowMs = Date.parse("2026-12-06T03:00:00Z");
  const recentActivity: ShieldedActivityEntryDto[] = [
    {
      id: "dep-1",
      timestamp: "2026-12-06T01:30:00Z",
      kind: "deposit",
      token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
      symbol: "USDC",
      decimals: 6,
      amountUnits: "1500000000",
      feeUnits: "3750000",
      counterparty: "0x1111222233334444555566667777888899990000",
      txHash: "0xaaa",
      blockNumber: 26559001,
      status: "confirmed",
      memo: null,
    },
  ];
  const notes: ShieldedNoteDto[] = [
    {
      id: "n1",
      token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
      symbol: "USDC",
      decimals: 6,
      amountUnits: "800000000",
      lockState: "spendable",
      lockReason: "Spendable now.",
      unlocksAt: null,
      blockNumber: 26558000,
      commitmentShort: "0x9a1f..3c44",
      txHash: null,
    },
    {
      id: "n2",
      token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
      symbol: "USDC",
      decimals: 6,
      amountUnits: "700000000",
      lockState: "spendable",
      lockReason: "Spendable now.",
      unlocksAt: null,
      blockNumber: 26559001,
      commitmentShort: "0x4e2d..81aa",
      txHash: null,
    },
  ];

  // Withdraw 1,500 USDC under directDegraded right after deposit -> all 4 categories fire
  const withdrawHints = evaluatePrivacyHints({
    kind: "withdraw",
    symbol: "USDC",
    decimals: 6,
    amountUnits: "1500000000",
    transportMode: "directDegraded",
    buckets,
    recentActivity,
    notes,
    nowMs,
  });
  const ids = withdrawHints.map((h) => h.id);
  assert.ok(ids.includes("transport-direct-degraded"));
  assert.ok(ids.includes("amount-unique"));
  assert.ok(ids.includes("timing-round-trip"));
  assert.ok(ids.includes("split-batch"));

  // Dust deposit under Tor -> flags amount-dust only
  const dustHints = evaluatePrivacyHints({
    kind: "deposit",
    symbol: "USDC",
    decimals: 6,
    amountUnits: "2500000", // 2.5 USDC
    transportMode: "tor",
    buckets,
    recentActivity: [],
    notes: [],
    nowMs,
  });
  assert.deepEqual(
    dustHints.map((h) => h.id),
    ["amount-dust"]
  );

  // Exact common bucket under Tor -> zero hints
  const cleanHints = evaluatePrivacyHints({
    kind: "deposit",
    symbol: "USDC",
    decimals: 6,
    amountUnits: "100000000",
    transportMode: "tor",
    buckets,
    recentActivity: [],
    notes: [],
    nowMs,
  });
  assert.equal(cleanHints.length, 0);
});

test("CSV export neutralizes formula injection and redacts sensitive fields by default", () => {
  assert.equal(
    neutralizeCsvCell('=HYPERLINK("https://evil.test","click")'),
    '"\'=HYPERLINK(""https://evil.test"",""click"")"'
  );
  assert.equal(neutralizeCsvCell("+cmd|' /C calc'!A0"), "'+cmd|' /C calc'!A0");
  assert.equal(neutralizeCsvCell("-1+1"), "'-1+1");
  assert.equal(neutralizeCsvCell("@SUM(A1:A2)"), "'@SUM(A1:A2)");
  assert.equal(neutralizeCsvCell("   =1+1"), "'   =1+1");
  assert.equal(neutralizeCsvCell("confirmed"), "confirmed");

  const entries: ShieldedActivityEntryDto[] = [
    {
      id: "act-1",
      timestamp: "2026-12-06T02:15:00Z",
      kind: "withdraw",
      token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
      symbol: "USDC",
      decimals: 6,
      amountUnits: "100000000",
      feeUnits: "250000",
      counterparty: "0x1111222233334444555566667777888899990000",
      txHash: "0xdeadbeefcafebabe",
      blockNumber: 26559011,
      status: "confirmed",
      memo: "=SUM(A1:A9)",
    },
  ];

  const redactedCsv = buildActivityCsv(entries, false);
  assert.ok(redactedCsv.includes("[REDACTED]"));
  assert.ok(!redactedCsv.includes("0x11112222"));
  assert.ok(!redactedCsv.includes("0xdeadbeef"));
  assert.ok(!redactedCsv.includes("SUM"));

  const unredactedCsv = buildActivityCsv(entries, true);
  assert.ok(unredactedCsv.includes("0x1111222233334444555566667777888899990000"));
  assert.ok(unredactedCsv.includes("'=SUM(A1:A9)"));

  const redactedJson = JSON.parse(buildActivityReceiptJson(entries, false));
  assert.equal(redactedJson.redacted, true);
  assert.equal(redactedJson.entries[0].counterparty, "[REDACTED]");
  assert.equal(redactedJson.entries[0].txHash, "[REDACTED]");
  assert.equal(redactedJson.entries[0].memo, "[REDACTED]");
});

test("Phase 3B multi-chain helpers, swap privacy hints, and quote expiration behave deterministically", () => {
  assert.equal(formatBpsPercent(50), "0.50%");
  assert.equal(formatBpsPercent(250), "2.50%");
  assert.equal(railBadgeLabel("cow"), "CoW Protocol");
  assert.equal(railBadgeLabel("across"), "Across");
  assert.equal(railBadgeLabel("cctp"), "CCTP");
  assert.equal(chainDisplayName(8453), "Base");
  assert.equal(chainDisplayName(5042), "Arc");
  assert.equal(chainIdToNetworkKey(42161), "arbitrum");
  assert.equal(networkKeyToChainId("base"), 8453);

  assert.equal(isQuoteExpired(1000, 999), false);
  assert.equal(isQuoteExpired(1000, 1000), true);

  const hints = evaluatePhase3SwapHints({
    sellAmountDecimal: "123.4567",
    sellSymbol: "USDC",
    sourceChainId: 1,
    destinationChainId: 8453,
    transportMode: "directDegraded",
    hasIsolatedTorCircuit: false,
    priceImpactBps: 180,
  });
  const ids = hints.map((h) => h.id);
  assert.ok(ids.includes("phase3-tor-isolation"));
  assert.ok(ids.includes("phase3-unique-swap-amount"));
  assert.ok(ids.includes("phase3-cross-chain-timing"));
  assert.ok(ids.includes("phase3-elevated-impact"));

  const clean = evaluatePhase3SwapHints({
    sellAmountDecimal: "100",
    sellSymbol: "USDC",
    sourceChainId: 1,
    destinationChainId: 1,
    transportMode: "tor",
    hasIsolatedTorCircuit: true,
    priceImpactBps: 18,
  });
  assert.equal(clean.length, 0);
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

  // Privacy self-audit checks detect both healthy and degraded invariants
  const healthy = evaluatePrivacyAuditChecks({
    chainId: 1,
    auditedAtUnix: 1780000000,
    stateFileEncryptedV2: true,
    statePermissionsOctal: "0600",
    opaqueStateFilename: true,
    artifactsVerifiedCount: 6,
    artifactsTotalPinned: 6,
    tamperedArtifactPaths: [],
    rpcQuorumCount: 3,
    rpcQuorumAgreed: true,
    chainlinkLive: true,
    ethUsdPrice: "2500.00",
    usdcUsdPrice: "1.00",
    oracleAgeSeconds: 30,
    poiPosture: "enforced",
    tlsResumptionDisabled: true,
    ephemeralVaultCount: 2,
    ephemeralReuseCount: 0,
    mainEoaCollisionCount: 0,
    consumedQuoteCount: 2,
  });
  assert.equal(healthy.every((c) => c.passed), true);

  const degraded = evaluatePrivacyAuditChecks({
    chainId: 1,
    auditedAtUnix: 1780000000,
    stateFileEncryptedV2: true,
    statePermissionsOctal: "0600",
    opaqueStateFilename: true,
    artifactsVerifiedCount: 5,
    artifactsTotalPinned: 6,
    tamperedArtifactPaths: ["circuit.zkey"],
    rpcQuorumCount: 3,
    rpcQuorumAgreed: true,
    chainlinkLive: true,
    ethUsdPrice: "2500.00",
    usdcUsdPrice: "1.00",
    oracleAgeSeconds: 30,
    poiPosture: "enforced",
    tlsResumptionDisabled: true,
    ephemeralVaultCount: 2,
    ephemeralReuseCount: 1,
    mainEoaCollisionCount: 0,
    consumedQuoteCount: 2,
  });
  assert.equal(degraded.find((c) => c.id === "pinned-artifacts")?.passed, false);
  assert.equal(degraded.find((c) => c.id === "pinned-artifacts")?.status, "attention");
  assert.equal(degraded.find((c) => c.id === "ephemeral-isolation")?.passed, false);

  // Uncached (0/N, 0 tampered) artifacts render neutral "pending" instead of red "attention"
  const uncached = evaluatePrivacyAuditChecks({
    chainId: 1,
    auditedAtUnix: 1780000000,
    stateFileEncryptedV2: true,
    statePermissionsOctal: "0600",
    opaqueStateFilename: true,
    artifactsVerifiedCount: 0,
    artifactsTotalPinned: 6,
    tamperedArtifactPaths: [],
    rpcQuorumCount: 3,
    rpcQuorumAgreed: true,
    chainlinkLive: true,
    ethUsdPrice: "2500.00",
    usdcUsdPrice: "1.00",
    oracleAgeSeconds: 30,
    poiPosture: "enforced",
    tlsResumptionDisabled: true,
    ephemeralVaultCount: 0,
    ephemeralReuseCount: 0,
    mainEoaCollisionCount: 0,
    consumedQuoteCount: 0,
  });
  assert.equal(uncached.find((c) => c.id === "pinned-artifacts")?.status, "pending");
  assert.match(uncached.find((c) => c.id === "pinned-artifacts")?.detail ?? "", /pre-warm/i);
});

test("Audit hardening & break-ui formatters handle positive sub-micro dust, NaN, invalid dates, and verbose RPC errors", () => {
  // Positive sub-micro dust never displays as deceptive "0 ETH" or "$0.00"
  assert.equal(formatShieldedUnits("1", 18, "ETH"), "<0.000001 ETH");
  assert.equal(formatShieldedUnits("0", 18, "ETH"), "0 ETH");
  assert.equal(formatShieldedEntry("1", 18), "0.000000000000000001");
  assert.equal(ethText("1"), "<0.000001 ETH");
  assert.equal(ethText("0"), "0 ETH");
  assert.equal(dollarsToCents(0.004), "<$0.01");
  assert.equal(dollarsToCents(Number.NaN), "$0.00");
  assert.equal(formatMicroUsd(50), "<$0.0001");
  assert.equal(formatMicroUsd(Number.POSITIVE_INFINITY), "$0.00");
  assert.equal(exactUsd(Number.NaN), "$0.00");
  assert.equal(exactUsd(-500), "$0.00");

  // Date resilience
  assert.equal(formatRelativeTime("not-a-date"), "Unknown");
  assert.equal(formatRelativeTime(new Date(Date.now() + 120_000).toISOString()), "just now");

  // Canonical fallback chain catalog always has native RAILGUN pools + bridged rails
  assert.ok(FALLBACK_SHIELDED_CHAINS.some((c) => c.chainId === 1 && c.hasNativeRailgunPool));
  assert.ok(FALLBACK_SHIELDED_CHAINS.some((c) => c.chainId === 8453 && !c.hasNativeRailgunPool));

  // Verbose RPC errors collapse cleanly into summary + technical details
  const shortErr = summarizeTechnicalError("Error: Insufficient USDC balance.");
  assert.equal(shortErr.summary, "Insufficient USDC balance.");
  assert.equal(shortErr.detail, null);

  const verboseErr = summarizeTechnicalError(
    `Error: execution reverted: custom error 0x${"ab".repeat(48)}\n{"code":-32000,"data":"0x123456"}`
  );
  assert.ok(verboseErr.summary.length <= 151);
  assert.ok(verboseErr.detail && verboseErr.detail.includes("-32000"));

  // Anti-footgun guardrails: self-address, persona collision, jagged max exit, and ETH bucket snap
  const riskHints = evaluatePrivacyHints({
    kind: "withdraw", symbol: "USDC", decimals: 6, amountUnits: "137420000", transportMode: "tor", buckets: [],
    recentActivity: [{ id: "d1", timestamp: new Date(Date.now() - 600_000).toISOString(), kind: "deposit", symbol: "USDC", amountUnits: "137420000", decimals: 6, feeUnits: null, status: "confirmed", blockNumber: 1, counterparty: null, txHash: null, memo: null }],
    notes: [], recipientAddress: "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", ownDepositAddress: "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    availableBalanceUnits: "137420000", usesRelayer: false,
  });
  assert.ok(riskHints.some((h) => h.id === "self-address-collision" && h.requiresAck));
  assert.ok(riskHints.some((h) => h.id === "self-eoa-broadcast" && h.requiresAck));
  assert.ok(riskHints.some((h) => h.id === "jagged-full-exit"));
  assert.ok(riskHints.some((h) => h.id === "round-trip-amount" && h.requiresAck));
});
