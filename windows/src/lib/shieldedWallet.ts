/**
 * Pure domain helpers for Cloak Windows Shielded Wallet:
 * - Exact BigInt base-unit formatting & parsing (zero floating-point money math)
 * - Non-blocking inline Privacy Hints engine for Shield / Send / Unshield
 * - Redacted-by-default CSV & JSON receipt export with formula-injection protection
 */

import type {
  PoolBucketDto,
  PrivacyAuditReportDto,
  ShieldedActionKind,
  ShieldedActivityEntryDto,
  ShieldedBridgeRail,
  ShieldedChainId,
  ShieldedNoteDto,
  ShieldedWalletNetwork,
  SupportedChainInfoDto,
  TransportMode,
} from "../types/shieldedWallet.ts";

export const FALLBACK_SHIELDED_CHAINS: SupportedChainInfoDto[] = [
  {
    chainId: 1,
    name: "Ethereum",
    nativeSymbol: "ETH",
    isTestnet: false,
    hasNativeRailgunPool: true,
    availableRails: ["direct", "cow", "across", "cctp"],
    supportedTokens: ["ETH", "USDC"],
    enabled: true,
  },
  {
    chainId: 42161,
    name: "Arbitrum",
    nativeSymbol: "ETH",
    isTestnet: false,
    hasNativeRailgunPool: true,
    availableRails: ["direct", "cow", "across"],
    supportedTokens: ["ETH", "USDC"],
    enabled: true,
  },
  {
    chainId: 137,
    name: "Polygon",
    nativeSymbol: "POL",
    isTestnet: false,
    hasNativeRailgunPool: true,
    availableRails: ["direct", "across"],
    supportedTokens: ["POL", "USDC"],
    enabled: true,
  },
  {
    chainId: 8453,
    name: "Base",
    nativeSymbol: "ETH",
    isTestnet: false,
    hasNativeRailgunPool: false,
    availableRails: ["cow", "across", "cctp"],
    supportedTokens: ["ETH", "USDC"],
    enabled: true,
  },
  {
    chainId: 5042,
    name: "Arc",
    nativeSymbol: "USDC",
    isTestnet: false,
    hasNativeRailgunPool: false,
    availableRails: ["cctp", "across"],
    supportedTokens: ["USDC"],
    enabled: true,
  },
  {
    chainId: 11155111,
    name: "Sepolia",
    nativeSymbol: "ETH",
    isTestnet: true,
    hasNativeRailgunPool: true,
    availableRails: ["direct", "cow"],
    supportedTokens: ["ETH", "USDC"],
    enabled: true,
  },
];

/**
 * Splits verbose RPC / contract errors into a readable 1–2 line plain-English summary
 * plus an optional collapsible technical details block.
 */
export function summarizeTechnicalError(raw: string): {
  summary: string;
  detail: string | null;
} {
  const cleaned = raw.trim().replace(/^Error:\s*/i, "");
  if (!cleaned) return { summary: "Something went wrong. Try again.", detail: null };
  const firstLine = cleaned.split(/\r?\n/)[0]?.trim() ?? cleaned;
  const looksVerbose =
    cleaned.length > 160 ||
    cleaned.includes("\n") ||
    /\{.*"|0x[0-9a-fA-F]{24,}|revert data|stack trace/i.test(cleaned);
  if (!looksVerbose) {
    return { summary: cleaned, detail: null };
  }
  const summary =
    firstLine.length <= 150 ? firstLine : `${firstLine.slice(0, 147).trimEnd()}…`;
  return { summary, detail: cleaned };
}

export interface ParsedAmountResult {
  ok: boolean;
  units?: string;
  reason?: "invalid" | "tooPrecise" | "zero";
}

function groupIntegerDigits(digits: string): string {
  const parts: string[] = [];
  for (let i = digits.length; i > 0; i -= 3) {
    parts.unshift(digits.slice(Math.max(0, i - 3), i));
  }
  return parts.join(",");
}

function parseUnitsBigInt(raw: string): bigint {
  if (!/^\d+$/.test(raw)) return 0n;
  return BigInt(raw);
}

/**
 * Formats base units truncated (never rounded up) to at most `maxPlaces` decimals,
 * mirroring `ShieldedWalletValues.swift`.
 */
export function formatShieldedUnits(
  unitsStr: string,
  decimals: number,
  symbol: string,
  maxPlaces = 6
): string {
  const digits = /^\d+$/.test(unitsStr) ? unitsStr.replace(/^0+(?=\d)/, "") : "0";
  const safeDecimals = Math.max(0, Math.min(36, Math.trunc(decimals)));
  const padded = digits.padStart(safeDecimals + 1, "0");
  const whole = safeDecimals === 0 ? padded : padded.slice(0, -safeDecimals);
  let fraction = safeDecimals === 0 ? "" : padded.slice(-safeDecimals).slice(0, maxPlaces);
  fraction = fraction.replace(/0+$/, "");
  if (digits !== "0" && whole === "0" && !fraction && maxPlaces > 0) {
    const threshold = `0.${"0".repeat(maxPlaces - 1)}1`;
    return symbol ? `<${threshold} ${symbol}` : `<${threshold}`;
  }
  const formattedNumber = fraction
    ? `${groupIntegerDigits(whole)}.${fraction}`
    : groupIntegerDigits(whole);
  return symbol ? `${formattedNumber} ${symbol}` : formattedNumber;
}

/**
 * Exact entry value without grouping (used by "Max" button).
 */
export function formatShieldedEntry(unitsStr: string, decimals: number): string {
  const digits = /^\d+$/.test(unitsStr) ? unitsStr.replace(/^0+(?=\d)/, "") : "0";
  const safeDecimals = Math.max(0, Math.min(36, Math.trunc(decimals)));
  if (safeDecimals === 0) return digits;
  const padded = digits.padStart(safeDecimals + 1, "0");
  const whole = padded.slice(0, -safeDecimals);
  const fraction = padded.slice(-safeDecimals).replace(/0+$/, "");
  return fraction ? `${whole}.${fraction}` : whole;
}

/**
 * Ceiling in at most 6 decimal places so upper-bound fees never understate cost.
 */
export function formatShieldedCeiling(
  unitsStr: string,
  decimals: number,
  symbol: string
): string {
  const safeDecimals = Math.max(0, Math.min(36, Math.trunc(decimals)));
  if (safeDecimals <= 6) {
    return formatShieldedUnits(unitsStr, safeDecimals, symbol, 6);
  }
  const value = parseUnitsBigInt(unitsStr);
  const cut = 10n ** BigInt(safeDecimals - 6);
  const kept = value / cut;
  const rem = value % cut;
  const roundedUp = rem > 0n ? kept + 1n : kept;
  return formatShieldedUnits(roundedUp.toString(), 6, symbol, 6);
}

/**
 * Parses a decimal text entry into exact base-unit digits without floats.
 */
export function parseShieldedAmount(text: string, decimals: number): ParsedAmountResult {
  const cleaned = text.trim().replace(/,/g, "");
  if (!cleaned) return { ok: false, reason: "invalid" };
  const parts = cleaned.split(".");
  if (parts.length > 2) return { ok: false, reason: "invalid" };
  const whole = parts[0] ?? "";
  const fraction = parts[1] ?? "";
  if ((!whole && !fraction) || !/^\d*$/.test(whole) || !/^\d*$/.test(fraction)) {
    return { ok: false, reason: "invalid" };
  }
  if (fraction.length > decimals) {
    return { ok: false, reason: "tooPrecise" };
  }
  const combined = `${whole || "0"}${fraction.padEnd(decimals, "0")}`;
  const value = BigInt(combined);
  if (value <= 0n) {
    return { ok: false, reason: "zero" };
  }
  return { ok: true, units: value.toString() };
}

/**
 * Shortens `0zk...` or `0x...` values as prefix + 4 chars + `..` + last 4 chars.
 */
export function shortShieldedAddress(value: string): string {
  const prefix = value.startsWith("0zk")
    ? "0zk"
    : value.startsWith("0x")
      ? "0x"
      : "";
  const rest = value.slice(prefix.length);
  if (rest.length <= 8) return value;
  return `${prefix}${rest.slice(0, 4)}..${rest.slice(-4)}`;
}

// ---------------------------------------------------------------------------
// Inline Non-Blocking Privacy Hints
// ---------------------------------------------------------------------------

export interface PrivacyHint {
  id: string;
  severity: "caution" | "info";
  category: "transport" | "amount" | "timing" | "split";
  title: string;
  detail: string;
}

export interface PrivacyHintInput {
  kind: ShieldedActionKind;
  symbol: string;
  decimals: number;
  amountUnits: string | null;
  transportMode: TransportMode;
  buckets: PoolBucketDto[];
  recentActivity: ShieldedActivityEntryDto[];
  notes: ShieldedNoteDto[];
  nowMs?: number;
}

const TWENTY_FOUR_HOURS_MS = 24 * 60 * 60 * 1000;

export function evaluatePrivacyHints(input: PrivacyHintInput): PrivacyHint[] {
  const hints: PrivacyHint[] = [];
  const nowMs = input.nowMs ?? Date.now();

  // 1. Non-Tor degraded transport banner
  if (input.transportMode === "directDegraded") {
    hints.push({
      id: "transport-direct-degraded",
      severity: "caution",
      category: "transport",
      title: "Direct connection (Tor is off)",
      detail:
        "RPC, Subsquid, and Proof-of-Innocence endpoints can observe your IP address. Start Tor in Private Cloud for stronger metadata isolation.",
    });
  }

  if (!input.amountUnits || !/^\d+$/.test(input.amountUnits)) {
    return hints;
  }
  const amount = BigInt(input.amountUnits);
  if (amount <= 0n) return hints;

  const sym = input.symbol.toUpperCase();
  const isPublicBoundary = input.kind === "deposit" || input.kind === "withdraw";
  const matchingSymbolBuckets = input.buckets.filter(
    (b) => b.symbol.toUpperCase() === sym && /^\d+$/.test(b.amountUnits)
  );

  // 2. Dust & unique-amount fingerprinting hints on Shield / Unshield
  if (isPublicBoundary) {
    const dustThreshold =
      sym === "USDC" || sym === "USDT" || sym === "DAI"
        ? 10n * 10n ** BigInt(input.decimals)
        : sym === "ETH" || sym === "WETH"
          ? 10n ** BigInt(Math.max(0, input.decimals - 2)) // 0.01 ETH
          : 0n;

    if (dustThreshold > 0n && amount < dustThreshold) {
      hints.push({
        id: "amount-dust",
        severity: "caution",
        category: "amount",
        title: "Small or dust amount",
        detail: `Very small ${sym} amounts stand out on-chain and can lose a large share to Ethereum gas and protocol fees.`,
      });
    } else if (matchingSymbolBuckets.length > 0) {
      const exactBucket = matchingSymbolBuckets.find(
        (b) => BigInt(b.amountUnits) === amount
      );
      if (!exactBucket) {
        const topLabels = [...matchingSymbolBuckets]
          .sort(
            (a, b) =>
              b.depositCount + b.withdrawCount - (a.depositCount + a.withdrawCount)
          )
          .slice(0, 3)
          .map((b) => b.label)
          .join(", ");
        hints.push({
          id: "amount-unique",
          severity: "info",
          category: "amount",
          title: "Unique amount stands out",
          detail: topLabels
            ? `Unusual ${sym} figures are easier to correlate between Shield and Unshield. Common pool buckets include ${topLabels}.`
            : `Round ${sym} amounts blend in better than highly specific decimals at the public Ethereum boundary.`,
        });
      }
    } else {
      // No pool bucket data available: still check for overly specific decimals (e.g. 123.456789 USDC).
      const entry = formatShieldedEntry(input.amountUnits, input.decimals);
      const frac = entry.split(".")[1] ?? "";
      if (frac.length >= 4) {
        hints.push({
          id: "amount-precise-decimals",
          severity: "info",
          category: "amount",
          title: "High-precision amount is easy to link",
          detail:
            "Exact fractional amounts rarely repeat in the shielded pool. Consider a rounder amount when moving across the public Ethereum boundary.",
        });
      }
    }
  }

  // 3. Round-trip timing hint on Unshield
  if (input.kind === "withdraw") {
    const recentSimilarDeposit = input.recentActivity.find((entry) => {
      if (entry.kind !== "deposit") return false;
      if (entry.symbol.toUpperCase() !== sym) return false;
      const ts = Date.parse(entry.timestamp);
      if (!Number.isFinite(ts)) return false;
      if (nowMs - ts > TWENTY_FOUR_HOURS_MS || ts > nowMs + 60_000) return false;
      const dep = parseUnitsBigInt(entry.amountUnits);
      if (dep <= 0n) return false;
      // Within +/- 15% of the deposit size OR any deposit within the last 4 hours.
      const diff = dep > amount ? dep - amount : amount - dep;
      const withinAmountBand = diff * 100n <= dep * 15n;
      const veryRecent = nowMs - ts <= 4 * 60 * 60 * 1000;
      return withinAmountBand || veryRecent;
    });

    if (recentSimilarDeposit) {
      hints.push({
        id: "timing-round-trip",
        severity: "caution",
        category: "timing",
        title: "Quick deposit-to-withdraw round trip",
        detail:
          "Unshielding shortly after a recent deposit narrows the pool anonymity window. Waiting longer between Shield and Unshield reduces timing correlation.",
      });
    }

    // 4. Split-batch hint when unshielding across multiple notes or exceeding largest common bucket
    const spendableNotes = input.notes.filter(
      (n) => n.symbol.toUpperCase() === sym && n.lockState === "spendable"
    );
    const largestSingleNote = spendableNotes.reduce(
      (max, n) => {
        const v = parseUnitsBigInt(n.amountUnits);
        return v > max ? v : max;
      },
      0n
    );
    const largestBucket = matchingSymbolBuckets.reduce(
      (max, b) => {
        const v = parseUnitsBigInt(b.amountUnits);
        return v > max ? v : max;
      },
      0n
    );

    const needsMultiNoteConsolidation =
      spendableNotes.length > 1 && largestSingleNote > 0n && amount > largestSingleNote;
    const exceedsCommonBucket = largestBucket > 0n && amount > largestBucket;

    if (needsMultiNoteConsolidation || exceedsCommonBucket) {
      hints.push({
        id: "split-batch",
        severity: "info",
        category: "split",
        title: "Consider splitting into smaller exits",
        detail: needsMultiNoteConsolidation
          ? "This withdrawal combines multiple shielded notes at once. Splitting into standard-sized withdrawals spaced over time avoids linking separate deposits."
          : "This amount is larger than the most populated pool buckets. Splitting across common denominations over time preserves a larger anonymity set.",
      });
    }
  }

  return hints;
}

// ---------------------------------------------------------------------------
// Redacted-by-Default CSV / JSON Export + Formula-Injection Neutralization
// ---------------------------------------------------------------------------

/**
 * Neutralizes spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`,
 * including after leading spaces) before RFC 4180 CSV quoting.
 */
export function neutralizeCsvCell(raw: string): string {
  const trimmedStart = raw.replace(/^ +/, "");
  const first = trimmedStart.charAt(0);
  const dangerous =
    first === "=" ||
    first === "+" ||
    first === "-" ||
    first === "@" ||
    first === "\t" ||
    first === "\r";
  const safe = dangerous ? `'${raw}` : raw;
  if (/[",\n\r]/.test(safe)) {
    return `"${safe.replace(/"/g, '""')}"`;
  }
  return safe;
}

export function buildActivityCsv(
  entries: ShieldedActivityEntryDto[],
  includeUnredacted = false
): string {
  const header =
    "timestamp,kind,symbol,amount_units,decimals,fee_units,status,block_number,counterparty,tx_hash,memo";
  const rows = entries.map((entry) => {
    const counterparty = includeUnredacted
      ? entry.counterparty ?? ""
      : entry.counterparty
        ? "[REDACTED]"
        : "";
    const txHash = includeUnredacted
      ? entry.txHash ?? ""
      : entry.txHash
        ? "[REDACTED]"
        : "";
    const memo = includeUnredacted
      ? entry.memo ?? ""
      : entry.memo
        ? "[REDACTED]"
        : "";
    return [
      neutralizeCsvCell(entry.timestamp),
      neutralizeCsvCell(entry.kind),
      neutralizeCsvCell(entry.symbol),
      neutralizeCsvCell(entry.amountUnits),
      neutralizeCsvCell(String(entry.decimals)),
      neutralizeCsvCell(entry.feeUnits ?? ""),
      neutralizeCsvCell(entry.status),
      neutralizeCsvCell(entry.blockNumber !== null ? String(entry.blockNumber) : ""),
      neutralizeCsvCell(counterparty),
      neutralizeCsvCell(txHash),
      neutralizeCsvCell(memo),
    ].join(",");
  });
  return `${[header, ...rows].join("\n")}\n`;
}

export function buildActivityReceiptJson(
  entries: ShieldedActivityEntryDto[],
  includeUnredacted = false
): string {
  const sanitized = entries.map((entry) =>
    includeUnredacted
      ? entry
      : {
          ...entry,
          counterparty: entry.counterparty ? "[REDACTED]" : null,
          txHash: entry.txHash ? "[REDACTED]" : null,
          memo: entry.memo ? "[REDACTED]" : null,
        }
  );
  return JSON.stringify(
    {
      schema: "regents-cloak.shielded-wallet-receipt.v1",
      redacted: !includeUnredacted,
      exportedAt: new Date().toISOString(),
      entries: sanitized,
    },
    null,
    2
  );
}

// ---------------------------------------------------------------------------
// Phase 3B Pure Domain Helpers (Multi-Chain, Private Swaps, Fund Private AI)
// ---------------------------------------------------------------------------

export function formatBpsPercent(bps: number): string {
  return `${(bps / 100).toFixed(2)}%`;
}

export function railBadgeLabel(rail: ShieldedBridgeRail): string {
  switch (rail) {
    case "cow":
      return "CoW Protocol";
    case "across":
      return "Across";
    case "cctp":
      return "CCTP";
    case "direct":
      return "Direct Pool";
  }
}

export function chainIdToNetworkKey(chainId: ShieldedChainId): ShieldedWalletNetwork {
  switch (chainId) {
    case 1:
      return "ethereum";
    case 42161:
      return "arbitrum";
    case 137:
      return "polygon";
    case 8453:
      return "base";
    case 5042:
      return "arc";
    case 4217:
      return "tempo";
    case 11155111:
      return "sepolia";
    case 31337:
      return "testChain";
  }
}

export function networkKeyToChainId(network: ShieldedWalletNetwork): ShieldedChainId {
  switch (network) {
    case "ethereum":
      return 1;
    case "arbitrum":
      return 42161;
    case "polygon":
      return 137;
    case "base":
      return 8453;
    case "arc":
      return 5042;
    case "tempo":
      return 4217;
    case "sepolia":
      return 11155111;
    case "testChain":
      return 31337;
  }
}

export function chainDisplayName(chainId: ShieldedChainId): string {
  switch (chainId) {
    case 1:
      return "Ethereum";
    case 42161:
      return "Arbitrum";
    case 137:
      return "Polygon";
    case 8453:
      return "Base";
    case 5042:
      return "Arc";
    case 4217:
      return "Tempo";
    case 11155111:
      return "Sepolia";
    case 31337:
      return "Local test chain";
  }
}

export function evaluatePhase3SwapHints(params: {
  sellAmountDecimal: string;
  sellSymbol: string;
  sourceChainId: ShieldedChainId;
  destinationChainId: ShieldedChainId;
  transportMode: TransportMode;
  hasIsolatedTorCircuit: boolean;
  priceImpactBps: number;
}): PrivacyHint[] {
  const hints: PrivacyHint[] = [];
  if (params.transportMode === "directDegraded" || !params.hasIsolatedTorCircuit) {
    hints.push({
      id: "phase3-tor-isolation",
      severity: "caution",
      category: "transport",
      title: "Tor circuit isolation missing",
      detail:
        "Routing solver quotes without an isolated Tor circuit lets relayers or solvers observe your IP address.",
    });
  }
  const frac = params.sellAmountDecimal.trim().split(".")[1] ?? "";
  if (frac.length >= 4) {
    hints.push({
      id: "phase3-unique-swap-amount",
      severity: "info",
      category: "amount",
      title: "High-precision swap amount",
      detail: `Highly specific ${params.sellSymbol} decimals are easier to correlate between source shielded unshield and destination fill.`,
    });
  }
  if (params.sourceChainId !== params.destinationChainId) {
    hints.push({
      id: "phase3-cross-chain-timing",
      severity: "info",
      category: "timing",
      title: "Cross-chain bridge timing window",
      detail:
        "Bridging across chains emits linked fill events on the destination chain. Use round amounts and avoid immediately sweeping to your public EOA.",
    });
  }
  if (params.priceImpactBps >= 150) {
    hints.push({
      id: "phase3-elevated-impact",
      severity: "caution",
      category: "split",
      title: `Elevated price impact (${formatBpsPercent(params.priceImpactBps)})`,
      detail:
        "Splitting large swaps into smaller batches reduces price impact and improves anonymity bucket blending.",
    });
  }
  return hints;
}

export function isQuoteExpired(expiresAtUnix: number, nowUnix = Math.floor(Date.now() / 1000)): boolean {
  return nowUnix >= expiresAtUnix;
}

// ---------------------------------------------------------------------------
// Phase 4C Pure Domain Helpers (Hardware Custody, 0zk-Only Sweep, Privacy Audit)
// ---------------------------------------------------------------------------

export function formatHardwareModelName(model: string): string {
  switch (model.trim().toLowerCase()) {
    case "nano_s":
      return "Ledger Nano S (EOL)";
    case "nano_s_plus":
      return "Ledger Nano S Plus";
    case "nano_x":
      return "Ledger Nano X";
    case "stax":
      return "Ledger Stax";
    case "flex":
      return "Ledger Flex";
    case "trezor_one":
      return "Trezor Model One";
    case "trezor_model_t":
      return "Trezor Model T";
    case "trezor_safe_3":
      return "Trezor Safe 3";
    case "trezor_safe_5":
      return "Trezor Safe 5";
    default:
      return model;
  }
}

export function formatHardwareTransport(transport: string): string {
  switch (transport.trim().toLowerCase()) {
    case "usb_hid":
      return "USB HID";
    case "bluetooth":
      return "Bluetooth (blocked)";
    case "network":
      return "Network (blocked)";
    case "nfc":
      return "NFC (blocked)";
    default:
      return transport;
  }
}

export function formatAiTargetLabel(target: string): string {
  switch (target) {
    case "zkapiEth":
    case "zkapi_eth":
      return "zkAPI (Ethereum ETH)";
    case "veniceBaseUsdc":
    case "venice_base_usdc":
      return "Venice (Base USDC)";
    case "boundlessTempoUsdce":
    case "boundless_tempo_usdce":
      return "Boundless (Tempo USDC.e)";
    default:
      return target;
  }
}

/**
 * Frontend mirror of Rust's fail-closed 0zk-only sweep guard:
 * rejects any public `0x` EOA and requires exact match with the wallet's own `0zk` address.
 */
export function isSweepDestinationAllowed0zk(
  destination: string,
  ownPrivateAddress: string
): { allowed: boolean; reason: string | null } {
  const dest = destination.trim();
  const own = ownPrivateAddress.trim();
  if (!dest) {
    return {
      allowed: false,
      reason: "Sweep destination is missing; only your own 0zk shielded address is permitted.",
    };
  }
  if (/^0x/i.test(dest)) {
    return {
      allowed: false,
      reason:
        "Refused: ephemeral vaults may never be swept to a public 0x EOA. Only your own 0zk shielded pool is allowed.",
    };
  }
  if (!dest.startsWith("0zk") || dest.length < 32 || dest !== own) {
    return {
      allowed: false,
      reason:
        "Refused: sweep destination must exactly match your currently opened 0zk shielded address.",
    };
  }
  return { allowed: true, reason: null };
}

export interface PrivacyAuditCheckItem {
  id: string;
  label: string;
  passed: boolean;
  detail: string;
}

export function evaluatePrivacyAuditChecks(
  report: PrivacyAuditReportDto
): PrivacyAuditCheckItem[] {
  const artifactsClean =
    report.artifactsTotalPinned > 0 &&
    report.artifactsVerifiedCount === report.artifactsTotalPinned &&
    report.tamperedArtifactPaths.length === 0;
  const stateProtected =
    report.stateFileEncryptedV2 &&
    report.opaqueStateFilename &&
    (report.statePermissionsOctal === "0600" || report.statePermissionsOctal === "0400");
  const isolationClean =
    report.ephemeralReuseCount === 0 && report.mainEoaCollisionCount === 0;

  return [
    {
      id: "state-encryption",
      label: "Encrypted local state & opaque filename",
      passed: stateProtected,
      detail: `v2 encryption: ${report.stateFileEncryptedV2 ? "yes" : "no"} · permissions: ${report.statePermissionsOctal} · opaque filename: ${report.opaqueStateFilename ? "yes" : "no"}`,
    },
    {
      id: "pinned-artifacts",
      label: "Pinned ZK prover artifacts",
      passed: artifactsClean,
      detail: `${report.artifactsVerifiedCount}/${report.artifactsTotalPinned} verified · ${report.tamperedArtifactPaths.length} tampered`,
    },
    {
      id: "rpc-quorum",
      label: "Multi-provider RPC quorum",
      passed: report.rpcQuorumAgreed && report.rpcQuorumCount > 0,
      detail: `${report.rpcQuorumCount} providers · ${report.rpcQuorumAgreed ? "consensus agreed" : "consensus mismatch"}`,
    },
    {
      id: "chainlink-oracle",
      label: "Chainlink reference oracle",
      passed: report.chainlinkLive,
      detail: report.chainlinkLive
        ? `Live${report.ethUsdPrice ? ` · ETH \$${report.ethUsdPrice}` : ""}${report.usdcUsdPrice ? ` · USDC \$${report.usdcUsdPrice}` : ""}${report.oracleAgeSeconds !== null ? ` · ${report.oracleAgeSeconds}s old` : ""}`
        : "Oracle unavailable or stale",
    },
    {
      id: "poi-tls",
      label: "PoI posture & TLS session isolation",
      passed: report.tlsResumptionDisabled && report.poiPosture.trim().length > 0,
      detail: `PoI: ${report.poiPosture} · TLS resumption disabled: ${report.tlsResumptionDisabled ? "yes" : "no"}`,
    },
    {
      id: "ephemeral-isolation",
      label: "Ephemeral vault & main EOA separation",
      passed: isolationClean,
      detail: `${report.ephemeralVaultCount} vaults · ${report.ephemeralReuseCount} reused · ${report.mainEoaCollisionCount} EOA collisions · ${report.consumedQuoteCount} single-use quotes`,
    },
  ];
}
