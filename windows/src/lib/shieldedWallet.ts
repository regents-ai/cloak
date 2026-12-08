// Pure domain helpers for Shielded Wallet: BigInt unit math, Privacy Hints, redacted CSV/JSON export, Phase 3B/4C helpers.
import type {
  PoolBucketDto, PrivacyAuditReportDto, ShieldedActionKind, ShieldedActivityEntryDto,
  ShieldedBridgeRail, ShieldedChainId, ShieldedNoteDto, ShieldedWalletNetwork, SupportedChainInfoDto, TransportMode,
} from "../types/shieldedWallet.ts";

export const FALLBACK_SHIELDED_CHAINS: SupportedChainInfoDto[] = [
  { chainId: 1, name: "Ethereum", nativeSymbol: "ETH", isTestnet: false, hasNativeRailgunPool: true, availableRails: ["direct", "cow", "across", "cctp"], supportedTokens: ["ETH", "USDC"], enabled: true },
  { chainId: 42161, name: "Arbitrum", nativeSymbol: "ETH", isTestnet: false, hasNativeRailgunPool: true, availableRails: ["direct", "cow", "across"], supportedTokens: ["ETH", "USDC"], enabled: true },
  { chainId: 137, name: "Polygon", nativeSymbol: "POL", isTestnet: false, hasNativeRailgunPool: true, availableRails: ["direct", "across"], supportedTokens: ["POL", "USDC"], enabled: true },
  { chainId: 8453, name: "Base", nativeSymbol: "ETH", isTestnet: false, hasNativeRailgunPool: false, availableRails: ["cow", "across", "cctp"], supportedTokens: ["ETH", "USDC"], enabled: true },
  { chainId: 5042, name: "Arc", nativeSymbol: "USDC", isTestnet: false, hasNativeRailgunPool: false, availableRails: ["cctp", "across"], supportedTokens: ["USDC"], enabled: true },
  { chainId: 4217, name: "Tempo", nativeSymbol: "USDC.e", isTestnet: false, hasNativeRailgunPool: false, availableRails: ["across", "cctp"], supportedTokens: ["USDC.e"], enabled: true },
  { chainId: 11155111, name: "Sepolia", nativeSymbol: "ETH", isTestnet: true, hasNativeRailgunPool: true, availableRails: ["direct", "cow"], supportedTokens: ["ETH", "USDC"], enabled: true },
];

export function summarizeTechnicalError(raw: string): { summary: string; detail: string | null } {
  const cleaned = raw.trim().replace(/^Error:\s*/i, "");
  if (!cleaned) return { summary: "Something went wrong. Try again.", detail: null };
  const firstLine = cleaned.split(/\r?\n/)[0]?.trim() ?? cleaned;
  const verbose = cleaned.length > 160 || cleaned.includes("\n") || /\{.*"|0x[0-9a-fA-F]{24,}|revert data|stack trace/i.test(cleaned);
  return verbose ? { summary: firstLine.length <= 150 ? firstLine : `${firstLine.slice(0, 147).trimEnd()}…`, detail: cleaned } : { summary: cleaned, detail: null };
}

export interface ParsedAmountResult { ok: boolean; units?: string; reason?: "invalid" | "tooPrecise" | "zero"; }
const groupInt = (digits: string) => digits.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
const toBigInt = (raw: string) => (/^\d+$/.test(raw) ? BigInt(raw) : 0n);

export function formatShieldedUnits(unitsStr: string, decimals: number, symbol: string, maxPlaces = 6): string {
  const digits = /^\d+$/.test(unitsStr) ? unitsStr.replace(/^0+(?=\d)/, "") : "0";
  const d = Math.max(0, Math.min(36, Math.trunc(decimals))), padded = digits.padStart(d + 1, "0");
  const whole = d === 0 ? padded : padded.slice(0, -d), fraction = (d === 0 ? "" : padded.slice(-d).slice(0, maxPlaces)).replace(/0+$/, "");
  if (digits !== "0" && whole === "0" && !fraction && maxPlaces > 0) {
    const threshold = `0.${"0".repeat(maxPlaces - 1)}1`;
    return symbol ? `<${threshold} ${symbol}` : `<${threshold}`;
  }
  const num = fraction ? `${groupInt(whole)}.${fraction}` : groupInt(whole);
  return symbol ? `${num} ${symbol}` : num;
}

export function formatShieldedEntry(unitsStr: string, decimals: number): string {
  const digits = /^\d+$/.test(unitsStr) ? unitsStr.replace(/^0+(?=\d)/, "") : "0";
  const d = Math.max(0, Math.min(36, Math.trunc(decimals)));
  if (d === 0) return digits;
  const padded = digits.padStart(d + 1, "0"), fraction = padded.slice(-d).replace(/0+$/, "");
  return fraction ? `${padded.slice(0, -d)}.${fraction}` : padded.slice(0, -d);
}

export function formatShieldedCeiling(unitsStr: string, decimals: number, symbol: string): string {
  const d = Math.max(0, Math.min(36, Math.trunc(decimals)));
  if (d <= 6) return formatShieldedUnits(unitsStr, d, symbol, 6);
  const v = toBigInt(unitsStr), cut = 10n ** BigInt(d - 6);
  return formatShieldedUnits((v / cut + (v % cut > 0n ? 1n : 0n)).toString(), 6, symbol, 6);
}

export function parseShieldedAmount(text: string, decimals: number): ParsedAmountResult {
  const parts = text.trim().replace(/,/g, "").split(".");
  if ((!parts[0] && !parts[1]) || parts.length > 2) return { ok: false, reason: "invalid" };
  const [whole = "", fraction = ""] = parts;
  if (!/^\d*$/.test(whole) || !/^\d*$/.test(fraction)) return { ok: false, reason: "invalid" };
  if (fraction.length > decimals) return { ok: false, reason: "tooPrecise" };
  const value = BigInt(`${whole || "0"}${fraction.padEnd(decimals, "0")}`);
  return value > 0n ? { ok: true, units: value.toString() } : { ok: false, reason: "zero" };
}

export function shortShieldedAddress(value: string): string {
  const stealthMatch = value.match(/^(st:[a-z0-9-]+:0x)/i);
  const prefix = stealthMatch ? stealthMatch[1] : value.startsWith("0zk") ? "0zk" : value.startsWith("0x") ? "0x" : "";
  const rest = value.slice(prefix.length);
  return rest.length <= 8 ? value : `${prefix}${rest.slice(0, 4)}..${rest.slice(-4)}`;
}

export interface PrivacyHint { id: string; severity: "caution" | "info"; category: "transport" | "amount" | "timing" | "split"; title: string; detail: string; }
export interface PrivacyHintInput {
  kind: ShieldedActionKind; symbol: string; decimals: number; amountUnits: string | null;
  transportMode: TransportMode; buckets: PoolBucketDto[]; recentActivity: ShieldedActivityEntryDto[]; notes: ShieldedNoteDto[]; nowMs?: number;
}

export function evaluatePrivacyHints(input: PrivacyHintInput): PrivacyHint[] {
  const hints: PrivacyHint[] = [], nowMs = input.nowMs ?? Date.now();
  if (input.transportMode === "directDegraded") {
    hints.push({ id: "transport-direct-degraded", severity: "caution", category: "transport", title: "Direct connection (Tor is off)", detail: "RPC, Subsquid, and Proof-of-Innocence endpoints can observe your IP address. Start Tor in Private Cloud for stronger metadata isolation." });
  }
  if (!input.amountUnits || !/^\d+$/.test(input.amountUnits)) return hints;
  const amount = BigInt(input.amountUnits);
  if (amount <= 0n) return hints;
  const sym = input.symbol.toUpperCase();
  const buckets = input.buckets.filter((b) => b.symbol.toUpperCase() === sym && /^\d+$/.test(b.amountUnits));
  if (input.kind === "deposit" || input.kind === "withdraw") {
    const dust = sym === "USDC" || sym === "USDT" || sym === "DAI" ? 10n * 10n ** BigInt(input.decimals)
      : sym === "ETH" || sym === "WETH" ? 10n ** BigInt(Math.max(0, input.decimals - 2)) : 0n;
    if (dust > 0n && amount < dust) {
      hints.push({ id: "amount-dust", severity: "caution", category: "amount", title: "Small or dust amount", detail: `Very small ${sym} amounts stand out on-chain and can lose a large share to Ethereum gas and protocol fees.` });
    } else if (buckets.length > 0 && !buckets.some((b) => BigInt(b.amountUnits) === amount)) {
      const top = [...buckets].sort((a, b) => b.depositCount + b.withdrawCount - (a.depositCount + a.withdrawCount)).slice(0, 3).map((b) => b.label).join(", ");
      hints.push({ id: "amount-unique", severity: "info", category: "amount", title: "Unique amount stands out", detail: top ? `Unusual ${sym} figures are easier to correlate between Shield and Unshield. Common pool buckets include ${top}.` : `Round ${sym} amounts blend in better than highly specific decimals at the public Ethereum boundary.` });
    } else if (buckets.length === 0 && (formatShieldedEntry(input.amountUnits, input.decimals).split(".")[1] ?? "").length >= 4) {
      hints.push({ id: "amount-precise-decimals", severity: "info", category: "amount", title: "High-precision amount is easy to link", detail: "Exact fractional amounts rarely repeat in the shielded pool. Consider a rounder amount when moving across the public Ethereum boundary." });
    }
  }
  if (input.kind === "withdraw") {
    const recent = input.recentActivity.some((e) => {
      if ((e.kind !== "deposit" && e.kind !== "shield") || e.symbol.toUpperCase() !== sym) return false;
      const ts = Date.parse(e.timestamp), dep = toBigInt(e.amountUnits);
      if (!Number.isFinite(ts) || nowMs - ts > 86_400_000 || ts > nowMs + 60_000 || dep <= 0n) return false;
      const diff = dep > amount ? dep - amount : amount - dep;
      return diff * 100n <= dep * 15n || nowMs - ts <= 14_400_000;
    });
    if (recent) hints.push({ id: "timing-round-trip", severity: "caution", category: "timing", title: "Quick deposit-to-withdraw round trip", detail: "Unshielding shortly after a recent deposit narrows the pool anonymity window. Waiting longer between Shield and Unshield reduces timing correlation." });
    const spendable = input.notes.filter((n) => n.symbol.toUpperCase() === sym && n.lockState === "spendable");
    const maxOf = (xs: string[]) => xs.reduce((m, x) => { const v = toBigInt(x); return v > m ? v : m; }, 0n);
    const maxNote = maxOf(spendable.map((n) => n.amountUnits)), maxBucket = maxOf(buckets.map((b) => b.amountUnits));
    const multiNote = spendable.length > 1 && maxNote > 0n && amount > maxNote;
    if (multiNote || (maxBucket > 0n && amount > maxBucket)) {
      hints.push({
        id: "split-batch", severity: "info", category: "split", title: "Consider splitting into smaller exits",
        detail: multiNote
          ? "This withdrawal combines multiple shielded notes at once. Splitting into standard-sized withdrawals spaced over time avoids linking separate deposits."
          : "This amount is larger than the most populated pool buckets. Splitting across common denominations over time preserves a larger anonymity set.",
      });
    }
  }
  return hints;
}

export function neutralizeCsvCell(raw: string): string {
  const first = raw.replace(/^ +/, "").charAt(0);
  const safe = "=+-@\t\r".includes(first) && first !== "" ? `'${raw}` : raw;
  return /[",\n\r]/.test(safe) ? `"${safe.replace(/"/g, '""')}"` : safe;
}
const redact = (v: string | null, show: boolean, empty = "") => (show ? v ?? empty : v ? "[REDACTED]" : empty);

export function buildActivityCsv(entries: ShieldedActivityEntryDto[], includeUnredacted = false): string {
  const header = "timestamp,kind,symbol,amount_units,decimals,fee_units,status,block_number,counterparty,tx_hash,memo";
  const rows = entries.map((e) => [
    e.timestamp, e.kind, e.symbol, e.amountUnits, String(e.decimals), e.feeUnits ?? "", e.status,
    e.blockNumber !== null ? String(e.blockNumber) : "",
    redact(e.counterparty, includeUnredacted), redact(e.txHash, includeUnredacted), redact(e.memo, includeUnredacted),
  ].map(neutralizeCsvCell).join(","));
  return `${[header, ...rows].join("\n")}\n`;
}

export function buildActivityReceiptJson(entries: ShieldedActivityEntryDto[], includeUnredacted = false): string {
  const sanitized = includeUnredacted ? entries : entries.map((e) => ({ ...e, counterparty: e.counterparty ? "[REDACTED]" : null, txHash: e.txHash ? "[REDACTED]" : null, memo: e.memo ? "[REDACTED]" : null }));
  return JSON.stringify({ schema: "regents-cloak.shielded-wallet-receipt.v1", redacted: !includeUnredacted, exportedAt: new Date().toISOString(), entries: sanitized }, null, 2);
}

export const formatBpsPercent = (bps: number) => `${(bps / 100).toFixed(2)}%`;
const RAIL_LABELS: Record<ShieldedBridgeRail, string> = { cow: "CoW Protocol", across: "Across", cctp: "CCTP", direct: "Direct Pool" };
export const railBadgeLabel = (rail: ShieldedBridgeRail) => RAIL_LABELS[rail];

const CHAIN_META: Record<ShieldedChainId, { key: ShieldedWalletNetwork; name: string }> = {
  1: { key: "ethereum", name: "Ethereum" }, 42161: { key: "arbitrum", name: "Arbitrum" }, 137: { key: "polygon", name: "Polygon" },
  8453: { key: "base", name: "Base" }, 5042: { key: "arc", name: "Arc" }, 4217: { key: "tempo", name: "Tempo" },
  11155111: { key: "sepolia", name: "Sepolia" }, 31337: { key: "testChain", name: "Local test chain" },
};
const NET_TO_CHAIN: Record<ShieldedWalletNetwork, ShieldedChainId> = { ethereum: 1, arbitrum: 42161, polygon: 137, base: 8453, arc: 5042, tempo: 4217, sepolia: 11155111, testChain: 31337 };
export const chainIdToNetworkKey = (id: ShieldedChainId): ShieldedWalletNetwork => CHAIN_META[id].key;
export const networkKeyToChainId = (net: ShieldedWalletNetwork): ShieldedChainId => NET_TO_CHAIN[net];
export const chainDisplayName = (id: ShieldedChainId): string => CHAIN_META[id].name;

export function evaluatePhase3SwapHints(p: {
  sellAmountDecimal: string; sellSymbol: string; sourceChainId: ShieldedChainId; destinationChainId: ShieldedChainId;
  transportMode: TransportMode; hasIsolatedTorCircuit: boolean; priceImpactBps: number;
}): PrivacyHint[] {
  const hints: PrivacyHint[] = [];
  if (p.transportMode === "directDegraded" || !p.hasIsolatedTorCircuit) hints.push({ id: "phase3-tor-isolation", severity: "caution", category: "transport", title: "Tor circuit isolation missing", detail: "Routing solver quotes without an isolated Tor circuit lets relayers or solvers observe your IP address." });
  if ((p.sellAmountDecimal.trim().split(".")[1] ?? "").length >= 4) hints.push({ id: "phase3-unique-swap-amount", severity: "info", category: "amount", title: "High-precision swap amount", detail: `Highly specific ${p.sellSymbol} decimals are easier to correlate between source shielded unshield and destination fill.` });
  if (p.sourceChainId !== p.destinationChainId) hints.push({ id: "phase3-cross-chain-timing", severity: "info", category: "timing", title: "Cross-chain bridge timing window", detail: "Bridging across chains emits linked fill events on the destination chain. Use round amounts and avoid immediately sweeping to your public EOA." });
  if (p.priceImpactBps >= 150) hints.push({ id: "phase3-elevated-impact", severity: "caution", category: "split", title: `Elevated price impact (${formatBpsPercent(p.priceImpactBps)})`, detail: "Splitting large swaps into smaller batches reduces price impact and improves anonymity bucket blending." });
  return hints;
}

export const isQuoteExpired = (expiresAtUnix: number, nowUnix = Math.floor(Date.now() / 1000)) => nowUnix >= expiresAtUnix;
const HW_MODELS: Record<string, string> = { nano_s: "Ledger Nano S (EOL)", nano_s_plus: "Ledger Nano S Plus", nano_x: "Ledger Nano X", stax: "Ledger Stax", flex: "Ledger Flex", trezor_one: "Trezor Model One", trezor_model_t: "Trezor Model T", trezor_safe_3: "Trezor Safe 3", trezor_safe_5: "Trezor Safe 5" };
const HW_TRANSPORTS: Record<string, string> = { usb_hid: "USB HID", bluetooth: "Bluetooth (blocked)", network: "Network (blocked)", nfc: "NFC (blocked)" };
const AI_TARGET_LABELS: Record<string, string> = { zkapiEth: "zkAPI (Ethereum ETH)", zkapi_eth: "zkAPI (Ethereum ETH)", veniceBaseUsdc: "Venice (Base USDC)", venice_base_usdc: "Venice (Base USDC)", boundlessTempoUsdce: "Boundless (Tempo USDC.e)", boundless_tempo_usdce: "Boundless (Tempo USDC.e)" };
export const formatHardwareModelName = (m: string) => HW_MODELS[m.trim().toLowerCase()] ?? m;
export const formatHardwareTransport = (t: string) => HW_TRANSPORTS[t.trim().toLowerCase()] ?? t;
export const formatAiTargetLabel = (t: string) => AI_TARGET_LABELS[t] ?? t;

export function isSweepDestinationAllowed0zk(destination: string, ownPrivateAddress: string): { allowed: boolean; reason: string | null } {
  const dest = destination.trim(), own = ownPrivateAddress.trim();
  if (!dest) return { allowed: false, reason: "Sweep destination is missing; only your own 0zk shielded address is permitted." };
  if (/^0x/i.test(dest)) return { allowed: false, reason: "Refused: ephemeral vaults may never be swept to a public 0x EOA. Only your own 0zk shielded pool is allowed." };
  if (!dest.startsWith("0zk") || dest.length < 32 || dest !== own) return { allowed: false, reason: "Refused: sweep destination must exactly match your currently opened 0zk shielded address." };
  return { allowed: true, reason: null };
}

export type PrivacyAuditCheckStatus = "passed" | "pending" | "attention";
export interface PrivacyAuditCheckItem { id: string; label: string; passed: boolean; status: PrivacyAuditCheckStatus; detail: string; }
export const evaluatePrivacyAuditChecks = (r: PrivacyAuditReportDto): PrivacyAuditCheckItem[] => {
  const stateOk = r.stateFileEncryptedV2 && r.opaqueStateFilename && (r.statePermissionsOctal === "0600" || r.statePermissionsOctal === "0400");
  const artifactsUncached = r.artifactsTotalPinned > 0 && r.artifactsVerifiedCount === 0 && r.tamperedArtifactPaths.length === 0;
  const artifactsOk = r.artifactsTotalPinned > 0 && r.artifactsVerifiedCount === r.artifactsTotalPinned && r.tamperedArtifactPaths.length === 0;
  const quorumOk = r.rpcQuorumAgreed && r.rpcQuorumCount > 0;
  const poiOk = r.tlsResumptionDisabled && r.poiPosture.trim().length > 0;
  const ephOk = r.ephemeralReuseCount === 0 && r.mainEoaCollisionCount === 0;
  return [
    { id: "state-encryption", label: "Encrypted local state & opaque filename", passed: stateOk, status: stateOk ? "passed" : "attention", detail: `v2 encryption: ${r.stateFileEncryptedV2 ? "yes" : "no"} · permissions: ${r.statePermissionsOctal} · opaque filename: ${r.opaqueStateFilename ? "yes" : "no"}` },
    { id: "pinned-artifacts", label: "Pinned ZK prover artifacts", passed: artifactsOk, status: artifactsOk ? "passed" : artifactsUncached ? "pending" : "attention", detail: artifactsUncached ? `0/${r.artifactsTotalPinned} cached · pre-warm in Overview before proving` : `${r.artifactsVerifiedCount}/${r.artifactsTotalPinned} verified · ${r.tamperedArtifactPaths.length} tampered` },
    { id: "rpc-quorum", label: "Multi-provider RPC quorum", passed: quorumOk, status: quorumOk ? "passed" : "attention", detail: `${r.rpcQuorumCount} providers · ${r.rpcQuorumAgreed ? "consensus agreed" : "consensus mismatch"}` },
    { id: "chainlink-oracle", label: "Chainlink reference oracle", passed: r.chainlinkLive, status: r.chainlinkLive ? "passed" : "attention", detail: r.chainlinkLive ? `Live${r.ethUsdPrice ? ` · ETH $${r.ethUsdPrice}` : ""}${r.usdcUsdPrice ? ` · USDC $${r.usdcUsdPrice}` : ""}${r.oracleAgeSeconds !== null ? ` · ${r.oracleAgeSeconds}s old` : ""}` : "Oracle unavailable or stale" },
    { id: "poi-tls", label: "PoI posture & TLS session isolation", passed: poiOk, status: poiOk ? "passed" : "attention", detail: `PoI: ${r.poiPosture} · TLS resumption disabled: ${r.tlsResumptionDisabled ? "yes" : "no"}` },
    { id: "ephemeral-isolation", label: "Ephemeral vault & main EOA separation", passed: ephOk, status: ephOk ? "passed" : "attention", detail: `${r.ephemeralVaultCount} vaults · ${r.ephemeralReuseCount} reused · ${r.mainEoaCollisionCount} EOA collisions · ${r.consumedQuoteCount} single-use quotes` },
  ];
};
