// Pure domain helpers for Shielded Wallet: BigInt unit math, Privacy Hints, redacted CSV/JSON export, Phase 3B/4C helpers.
import { formatCount, formatCountdown, graphemes } from "./format.ts";
import type {
  PoolBucketDto, PrivacyAuditReportDto, ShieldedActionKind, ShieldedActivityEntryDto,
  ShieldedBridgeRail, ShieldedChainId, ShieldedNoteDto, ShieldedWalletNetwork, SupportedChainInfoDto, TransportMode,
} from "../types/shieldedWallet.ts";

const CHAINS: ReadonlyArray<[ShieldedChainId, ShieldedWalletNetwork, string, string, boolean, boolean, ShieldedBridgeRail[], string[]]> = [
  [1, "ethereum", "Ethereum", "ETH", false, true, ["direct", "cow", "across", "cctp"], ["ETH", "USDC"]],
  [42161, "arbitrum", "Arbitrum", "ETH", false, true, ["direct", "cow", "across"], ["ETH", "USDC"]],
  [137, "polygon", "Polygon", "POL", false, true, ["direct", "across"], ["POL", "USDC"]],
  [8453, "base", "Base", "ETH", false, false, ["cow", "across", "cctp"], ["ETH", "USDC"]],
  [5042, "arc", "Arc", "USDC", false, false, ["cctp", "across"], ["USDC"]],
  [4217, "tempo", "Tempo", "USDC.e", false, false, ["across", "cctp"], ["USDC.e"]],
  [11155111, "sepolia", "Sepolia", "ETH", true, true, ["direct", "cow"], ["ETH", "USDC"]],
  [31337, "testChain", "Local test chain", "ETH", true, false, [], []],
];
export const FALLBACK_SHIELDED_CHAINS: SupportedChainInfoDto[] = CHAINS.slice(0, 7).map(([chainId, , name, nativeSymbol, isTestnet, hasNativeRailgunPool, availableRails, supportedTokens]) => ({ chainId, name, nativeSymbol, isTestnet, hasNativeRailgunPool, availableRails, supportedTokens, enabled: true }));
const CHAIN_BY_ID = new Map(CHAINS.map((c) => [c[0], c] as const)), CHAIN_BY_NET = new Map(CHAINS.map((c) => [c[1], c[0]] as const));
export const chainIdToNetworkKey = (id: ShieldedChainId): ShieldedWalletNetwork => CHAIN_BY_ID.get(id)?.[1] ?? "ethereum";
export const networkKeyToChainId = (net: ShieldedWalletNetwork): ShieldedChainId => CHAIN_BY_NET.get(net) ?? 1;
export const chainDisplayName = (id: ShieldedChainId): string => CHAIN_BY_ID.get(id)?.[2] ?? `Chain ${id}`;

export function summarizeTechnicalError(raw: string): { summary: string; detail: string | null } {
  const cleaned = raw.trim().replace(/^Error:\s*/i, "");
  if (!cleaned) return { summary: "Something went wrong. Try again.", detail: null };
  const first = cleaned.split(/\r?\n/)[0]?.trim() ?? cleaned;
  const verbose = cleaned.length > 160 || cleaned.includes("\n") || /\{.*"|0x[0-9a-fA-F]{24,}|revert data|stack trace/i.test(cleaned);
  return verbose ? { summary: first.length <= 150 ? first : `${first.slice(0, 147).trimEnd()}…`, detail: cleaned } : { summary: cleaned, detail: null };
}

export interface ParsedAmountResult { ok: boolean; units?: string; reason?: "invalid" | "tooPrecise" | "zero"; }
const DIGITS = /^\d+$/, toBigInt = (raw: string) => (DIGITS.test(raw) ? BigInt(raw) : 0n);
function splitUnits(unitsStr: string, decimals: number) {
  const digits = DIGITS.test(unitsStr) ? unitsStr.replace(/^0+(?=\d)/, "") : "0", d = Math.max(0, Math.min(36, Math.trunc(decimals))), padded = digits.padStart(d + 1, "0");
  return { digits, d, whole: d === 0 ? padded : padded.slice(0, -d), fracRaw: d === 0 ? "" : padded.slice(-d) };
}
export function formatShieldedUnits(unitsStr: string, decimals: number, symbol: string, maxPlaces = 6): string {
  const { digits, whole, fracRaw } = splitUnits(unitsStr, decimals), frac = fracRaw.slice(0, maxPlaces).replace(/0+$/, "");
  if (digits !== "0" && whole === "0" && !frac && maxPlaces > 0) { const t = `0.${"0".repeat(maxPlaces - 1)}1`; return symbol ? `<${t} ${symbol}` : `<${t}`; }
  const num = `${whole.replace(/\B(?=(\d{3})+(?!\d))/g, ",")}${frac ? `.${frac}` : ""}`;
  return symbol ? `${num} ${symbol}` : num;
}
export const formatShieldedEntry = (unitsStr: string, decimals: number): string => { const { whole, fracRaw } = splitUnits(unitsStr, decimals), f = fracRaw.replace(/0+$/, ""); return f ? `${whole}.${f}` : whole; };
export function formatShieldedCeiling(unitsStr: string, decimals: number, symbol: string): string {
  const d = Math.max(0, Math.min(36, Math.trunc(decimals)));
  if (d <= 6) return formatShieldedUnits(unitsStr, d, symbol, 6);
  const v = toBigInt(unitsStr), cut = 10n ** BigInt(d - 6);
  return formatShieldedUnits((v / cut + (v % cut > 0n ? 1n : 0n)).toString(), 6, symbol, 6);
}
export function parseShieldedAmount(text: string, decimals: number): ParsedAmountResult {
  const trimmed = text.trim();
  let normalized = trimmed;
  if (trimmed.includes(",")) {
    // Reject decimal commas (e.g. European "1,5") and single-comma ambiguous values ("1,500") so they can never cause a 10x/1000x send.
    const unambiguousUsGrouped = /^\d{1,3}(,\d{3})+\.\d+$/.test(trimmed) || /^\d{1,3}(,\d{3}){2,}$/.test(trimmed);
    if (!unambiguousUsGrouped) return { ok: false, reason: "invalid" };
    normalized = trimmed.replace(/,/g, "");
  }
  const parts = normalized.split("."), [whole = "", fraction = ""] = parts;
  if ((!whole && !fraction) || parts.length > 2 || !/^\d*$/.test(whole) || !/^\d*$/.test(fraction)) return { ok: false, reason: "invalid" };
  if (fraction.length > decimals) return { ok: false, reason: "tooPrecise" };
  const value = BigInt(`${whole || "0"}${fraction.padEnd(decimals, "0")}`);
  return value > 0n ? { ok: true, units: value.toString() } : { ok: false, reason: "zero" };
}
export function shortShieldedAddress(value: string): string {
  const prefix = value.match(/^(st:[a-z0-9-]+:0x)/i)?.[1] ?? (value.startsWith("0zk") ? "0zk" : value.startsWith("0x") ? "0x" : ""), rest = graphemes(value.slice(prefix.length));
  return rest.length <= 8 ? value : `${prefix}${rest.slice(0, 4).join("")}..${rest.slice(-4).join("")}`;
}

export interface PrivacyHint { id: string; severity: "caution" | "info"; category: "transport" | "amount" | "timing" | "split"; title: string; detail: string; }
export interface PrivacyHintInput { kind: ShieldedActionKind; symbol: string; decimals: number; amountUnits: string | null; transportMode: TransportMode; buckets: PoolBucketDto[]; recentActivity: ShieldedActivityEntryDto[]; notes: ShieldedNoteDto[]; nowMs?: number; }
const mkHint = (id: string, severity: PrivacyHint["severity"], category: PrivacyHint["category"], title: string, detail: string): PrivacyHint => ({ id, severity, category, title, detail });

export function evaluatePrivacyHints(input: PrivacyHintInput): PrivacyHint[] {
  const hints: PrivacyHint[] = [], nowMs = input.nowMs ?? Date.now();
  if (input.transportMode === "directDegraded") hints.push(mkHint("transport-direct-degraded", "caution", "transport", "Direct connection (Tor is off)", "RPC, Subsquid, and Proof-of-Innocence endpoints can observe your IP address. Start Tor in Private Cloud for stronger metadata isolation."));
  if (!input.amountUnits || !DIGITS.test(input.amountUnits)) return hints;
  const amount = BigInt(input.amountUnits);
  if (amount <= 0n) return hints;
  const sym = input.symbol.toUpperCase(), buckets = input.buckets.filter((b) => b.symbol.toUpperCase() === sym && DIGITS.test(b.amountUnits));
  if (input.kind === "deposit" || input.kind === "withdraw") {
    const dust = /^(USDC|USDT|DAI)$/.test(sym) ? 10n * 10n ** BigInt(input.decimals) : /^W?ETH$/.test(sym) ? 10n ** BigInt(Math.max(0, input.decimals - 2)) : 0n;
    if (dust > 0n && amount < dust) hints.push(mkHint("amount-dust", "caution", "amount", "Small or dust amount", `Very small ${sym} amounts stand out on-chain and can lose a large share to Ethereum gas and protocol fees.`));
    else if (buckets.length > 0 && !buckets.some((b) => BigInt(b.amountUnits) === amount)) {
      const top = [...buckets].sort((a, b) => b.depositCount + b.withdrawCount - (a.depositCount + a.withdrawCount)).slice(0, 3).map((b) => b.label).join(", ");
      hints.push(mkHint("amount-unique", "info", "amount", "Unique amount stands out", top ? `Unusual ${sym} figures are easier to correlate between Shield and Unshield. Common pool buckets include ${top}.` : `Round ${sym} amounts blend in better than highly specific decimals at the public Ethereum boundary.`));
    } else if (buckets.length === 0 && (formatShieldedEntry(input.amountUnits, input.decimals).split(".")[1] ?? "").length >= 4) {
      hints.push(mkHint("amount-precise-decimals", "info", "amount", "High-precision amount is easy to link", "Exact fractional amounts rarely repeat in the shielded pool. Consider a rounder amount when moving across the public Ethereum boundary."));
    }
  }
  if (input.kind === "withdraw") {
    if (input.recentActivity.some((e) => {
      if ((e.kind !== "deposit" && e.kind !== "shield") || e.symbol.toUpperCase() !== sym) return false;
      const ts = Date.parse(e.timestamp), dep = toBigInt(e.amountUnits), diff = dep > amount ? dep - amount : amount - dep;
      return Number.isFinite(ts) && nowMs - ts <= 86_400_000 && ts <= nowMs + 60_000 && dep > 0n && (diff * 100n <= dep * 15n || nowMs - ts <= 14_400_000);
    })) hints.push(mkHint("timing-round-trip", "caution", "timing", "Quick deposit-to-withdraw round trip", "Unshielding shortly after a recent deposit narrows the pool anonymity window. Waiting longer between Shield and Unshield reduces timing correlation."));
    const maxOf = (xs: string[]) => xs.reduce((m, x) => { const v = toBigInt(x); return v > m ? v : m; }, 0n);
    const spendable = input.notes.filter((n) => n.symbol.toUpperCase() === sym && n.lockState === "spendable"), maxNote = maxOf(spendable.map((n) => n.amountUnits)), maxBucket = maxOf(buckets.map((b) => b.amountUnits));
    const multiNote = spendable.length > 1 && maxNote > 0n && amount > maxNote;
    if (multiNote || (maxBucket > 0n && amount > maxBucket)) hints.push(mkHint("split-batch", "info", "split", "Consider splitting into smaller exits", multiNote ? "This withdrawal combines multiple shielded notes at once. Splitting into standard-sized withdrawals spaced over time avoids linking separate deposits." : "This amount is larger than the most populated pool buckets. Splitting across common denominations over time preserves a larger anonymity set."));
  }
  return hints;
}

export const neutralizeCsvCell = (raw: string): string => {
  const first = raw.replace(/^ +/, "").charAt(0), safe = first && "=+-@\t\r".includes(first) ? `'${raw}` : raw;
  return /[",\n\r]/.test(safe) ? `"${safe.replace(/"/g, '""')}"` : safe;
};
const redact = (v: string | null, show: boolean, empty = "") => (show ? v ?? empty : v ? "[REDACTED]" : empty);
export const buildActivityCsv = (entries: ShieldedActivityEntryDto[], includeUnredacted = false): string =>
  `${["timestamp,kind,symbol,amount_units,decimals,fee_units,status,block_number,counterparty,tx_hash,memo", ...entries.map((e) => [e.timestamp, e.kind, e.symbol, e.amountUnits, String(e.decimals), e.feeUnits ?? "", e.status, e.blockNumber !== null ? String(e.blockNumber) : "", redact(e.counterparty, includeUnredacted), redact(e.txHash, includeUnredacted), redact(e.memo, includeUnredacted)].map(neutralizeCsvCell).join(","))].join("\n")}\n`;
export const buildActivityReceiptJson = (entries: ShieldedActivityEntryDto[], includeUnredacted = false): string =>
  JSON.stringify({ schema: "regents-cloak.shielded-wallet-receipt.v1", redacted: !includeUnredacted, exportedAt: new Date().toISOString(), entries: includeUnredacted ? entries : entries.map((e) => ({ ...e, counterparty: e.counterparty ? "[REDACTED]" : null, txHash: e.txHash ? "[REDACTED]" : null, memo: e.memo ? "[REDACTED]" : null })) }, null, 2);

export const formatBpsPercent = (bps: number) => `${(bps / 100).toFixed(2)}%`;
const RAIL_LABELS: Record<ShieldedBridgeRail, string> = { cow: "CoW Protocol", across: "Across", cctp: "CCTP", direct: "Direct Pool" };
export const railBadgeLabel = (rail: ShieldedBridgeRail) => RAIL_LABELS[rail];
export const evaluatePhase3SwapHints = (p: { sellAmountDecimal: string; sellSymbol: string; sourceChainId: ShieldedChainId; destinationChainId: ShieldedChainId; transportMode: TransportMode; hasIsolatedTorCircuit: boolean; priceImpactBps: number }): PrivacyHint[] => [
  (p.transportMode === "directDegraded" || !p.hasIsolatedTorCircuit) && mkHint("phase3-tor-isolation", "caution", "transport", "Tor circuit isolation missing", "Routing solver quotes without an isolated Tor circuit lets relayers or solvers observe your IP address."),
  (p.sellAmountDecimal.trim().split(".")[1] ?? "").length >= 4 && mkHint("phase3-unique-swap-amount", "info", "amount", "High-precision swap amount", `Highly specific ${p.sellSymbol} decimals are easier to correlate between source shielded unshield and destination fill.`),
  p.sourceChainId !== p.destinationChainId && mkHint("phase3-cross-chain-timing", "info", "timing", "Cross-chain bridge timing window", "Bridging across chains emits linked fill events on the destination chain. Use round amounts and avoid immediately sweeping to your public EOA."),
  p.priceImpactBps >= 150 && mkHint("phase3-elevated-impact", "caution", "split", `Elevated price impact (${formatBpsPercent(p.priceImpactBps)})`, "Splitting large swaps into smaller batches reduces price impact and improves anonymity bucket blending."),
].filter((x): x is PrivacyHint => Boolean(x));

export const isQuoteExpired = (expiresAtUnix: number, nowUnix = Math.floor(Date.now() / 1000)) => nowUnix >= expiresAtUnix;
const HW_MODELS: Record<string, string> = { nano_s: "Ledger Nano S (EOL)", nano_s_plus: "Ledger Nano S Plus", nano_x: "Ledger Nano X", stax: "Ledger Stax", flex: "Ledger Flex", trezor_one: "Trezor Model One", trezor_model_t: "Trezor Model T", trezor_safe_3: "Trezor Safe 3", trezor_safe_5: "Trezor Safe 5" };
const HW_TRANSPORTS: Record<string, string> = { usb_hid: "USB HID", bluetooth: "Bluetooth (blocked)", network: "Network (blocked)", nfc: "NFC (blocked)" };
const AI_TARGETS: Record<string, string> = { zkapiEth: "zkAPI (Ethereum ETH)", zkapi_eth: "zkAPI (Ethereum ETH)", veniceBaseUsdc: "Venice (Base USDC)", venice_base_usdc: "Venice (Base USDC)", boundlessTempoUsdce: "Boundless (Tempo USDC.e)", boundless_tempo_usdce: "Boundless (Tempo USDC.e)" };
export const formatHardwareModelName = (m: string) => HW_MODELS[m.trim().toLowerCase()] ?? m;
export const formatHardwareTransport = (t: string) => HW_TRANSPORTS[t.trim().toLowerCase()] ?? t;
export const formatAiTargetLabel = (t: string) => AI_TARGETS[t] ?? t;

export function isSweepDestinationAllowed0zk(destination: string, ownPrivateAddress: string): { allowed: boolean; reason: string | null } {
  const dest = destination.trim(), own = ownPrivateAddress.trim();
  if (!dest) return { allowed: false, reason: "Sweep destination is missing; only your own 0zk shielded address is permitted." };
  if (/^0x/i.test(dest)) return { allowed: false, reason: "Refused: ephemeral vaults may never be swept to a public 0x EOA. Only your own 0zk shielded pool is allowed." };
  return !dest.startsWith("0zk") || dest.length < 32 || dest !== own
    ? { allowed: false, reason: "Refused: sweep destination must exactly match your currently opened 0zk shielded address." } : { allowed: true, reason: null };
}

export type PrivacyAuditCheckStatus = "passed" | "pending" | "attention";
export interface PrivacyAuditCheckItem { id: string; label: string; passed: boolean; status: PrivacyAuditCheckStatus; detail: string; }
const auditRow = (id: string, label: string, passed: boolean, detail: string, status: PrivacyAuditCheckStatus = passed ? "passed" : "attention"): PrivacyAuditCheckItem => ({ id, label, passed, status, detail });
export const evaluatePrivacyAuditChecks = (r: PrivacyAuditReportDto): PrivacyAuditCheckItem[] => {
  const stateOk = r.stateFileEncryptedV2 && r.opaqueStateFilename && (r.statePermissionsOctal === "0600" || r.statePermissionsOctal === "0400");
  const uncached = r.artifactsTotalPinned > 0 && r.artifactsVerifiedCount === 0 && r.tamperedArtifactPaths.length === 0;
  const artOk = r.artifactsTotalPinned > 0 && r.artifactsVerifiedCount === r.artifactsTotalPinned && r.tamperedArtifactPaths.length === 0;
  return [
    auditRow("state-encryption", "Encrypted local state & opaque filename", stateOk, `v2 encryption: ${r.stateFileEncryptedV2 ? "yes" : "no"} · permissions: ${r.statePermissionsOctal} · opaque filename: ${r.opaqueStateFilename ? "yes" : "no"}`),
    auditRow("pinned-artifacts", "Pinned ZK prover artifacts", artOk, uncached ? `0/${r.artifactsTotalPinned} cached · pre-warm in Overview before proving` : `${r.artifactsVerifiedCount}/${r.artifactsTotalPinned} verified · ${r.tamperedArtifactPaths.length} tampered`, artOk ? "passed" : uncached ? "pending" : "attention"),
    auditRow("rpc-quorum", "Multi-provider RPC quorum", r.rpcQuorumAgreed && r.rpcQuorumCount > 0, `${formatCount(r.rpcQuorumCount, "provider", "providers")} · ${r.rpcQuorumAgreed ? "consensus agreed" : "consensus mismatch"}`),
    auditRow("chainlink-oracle", "Chainlink reference oracle", r.chainlinkLive, r.chainlinkLive ? `Live${r.ethUsdPrice ? ` · ETH $${r.ethUsdPrice}` : ""}${r.usdcUsdPrice ? ` · USDC $${r.usdcUsdPrice}` : ""}${r.oracleAgeSeconds !== null ? ` · ${formatCountdown(r.oracleAgeSeconds)} old` : ""}` : "Oracle unavailable or stale"),
    auditRow("poi-tls", "PoI posture & TLS session isolation", r.tlsResumptionDisabled && r.poiPosture.trim().length > 0, `PoI: ${r.poiPosture} · TLS resumption disabled: ${r.tlsResumptionDisabled ? "yes" : "no"}`),
    auditRow("ephemeral-isolation", "Ephemeral vault & main EOA separation", r.ephemeralReuseCount === 0 && r.mainEoaCollisionCount === 0, `${formatCount(r.ephemeralVaultCount, "vault", "vaults")} · ${r.ephemeralReuseCount} reused · ${r.mainEoaCollisionCount} EOA collisions · ${formatCount(r.consumedQuoteCount, "single-use quote", "single-use quotes")}`),
  ];
};
