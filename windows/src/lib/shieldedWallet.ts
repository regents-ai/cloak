// Pure domain helpers for Shielded Wallet: BigInt unit math, Privacy Hints, redacted CSV/JSON export, Phase 3B/4C helpers.
import { formatCount, formatCountdown, graphemes } from "./format.ts";
import type {
  ClearSignPreviewResponseDto, ClearSignUnsignedTxDto, PoolBucketDto, PrivacyAuditReportDto,
  ShieldedActionKind, ShieldedActivityEntryDto, ShieldedBridgeRail, ShieldedChainId,
  ShieldedNoteDto, ShieldedWalletNetwork, SupportedChainInfoDto, TransportMode,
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

export interface PrivacyHint { id: string; severity: "caution" | "info"; category: "transport" | "amount" | "timing" | "split" | "address"; title: string; detail: string; requiresAck?: boolean; suggestedAmount?: string; }
export interface PrivacyHintInput {
  kind: ShieldedActionKind; symbol: string; decimals: number; amountUnits: string | null; transportMode: TransportMode;
  buckets: PoolBucketDto[]; recentActivity: ShieldedActivityEntryDto[]; notes: ShieldedNoteDto[]; nowMs?: number;
  recipientAddress?: string | null; ownDepositAddress?: string | null; knownPersonas?: Array<{ label: string; address: string }>;
  availableBalanceUnits?: string | null; usesRelayer?: boolean; isRagequit?: boolean; aspLeafCount?: number | null;
}
const mkHint = (id: string, severity: PrivacyHint["severity"], category: PrivacyHint["category"], title: string, detail: string, extra?: { requiresAck?: boolean; suggestedAmount?: string }): PrivacyHint => ({ id, severity, category, title, detail, ...extra });
const DEFAULT_USD_BUCKETS = [5, 10, 25, 50, 100, 250, 500, 1000], DEFAULT_ETH_BUCKETS = [0.01, 0.05, 0.1, 0.25, 0.5, 1, 5];

export function snapToCleanBucket(amountNum: number, symbol: string, liveBuckets: PoolBucketDto[] = []): { suggested: string; rem: string | null } | null {
  if (!Number.isFinite(amountNum) || amountNum <= 0) return null;
  const sym = symbol.toUpperCase(), isEth = /^W?ETH$/.test(sym), places = isEth ? 4 : 2;
  const fmt = (v: number) => { const s = v.toFixed(places); return isEth ? s.replace(/\.?0+$/, "") : s; };
  const fmtGrouped = (v: number) => new Intl.NumberFormat("en-US", { minimumFractionDigits: isEth ? 0 : 2, maximumFractionDigits: places }).format(v);
  const live = liveBuckets.filter((b) => b.symbol.toUpperCase() === sym && b.depositCount + b.withdrawCount >= 5)
    .map((b) => Number(formatShieldedEntry(b.amountUnits, b.decimals))).filter((n) => Number.isFinite(n) && n > 0);
  const denoms = (live.length > 0 ? live : (isEth ? DEFAULT_ETH_BUCKETS : DEFAULT_USD_BUCKETS)).sort((a, b) => a - b);
  if (denoms.some((d) => Math.abs(d - amountNum) <= Math.max(amountNum * 0.005, 1e-6))) return null;
  const best = [...denoms].reverse().find((d) => d <= amountNum);
  if (!best) return null;
  const rem = amountNum - best, eps = isEth ? 0.0001 : 0.005;
  return { suggested: fmt(best), rem: rem > eps ? `${fmtGrouped(rem)} ${sym}` : null };
}

const clipPersona = (s: string, max = 40) => { const t = s.trim(); return t.length <= max ? t : `${t.slice(0, max - 1)}…`; };

export function evaluatePrivacyHints(input: PrivacyHintInput): PrivacyHint[] {
  const hints: PrivacyHint[] = [], nowMs = input.nowMs ?? Date.now();
  if (input.transportMode === "directDegraded") hints.push(mkHint("transport-direct-degraded", "caution", "transport", "Direct connection (Tor is off)", "RPC, Subsquid, and Proof-of-Innocence endpoints can observe your IP address. Start Tor in Private Cloud for stronger metadata isolation."));
  else if (input.transportMode !== "tor") hints.push(mkHint("transport-offline", "caution", "transport", "Offline or Tor not connected", "Start Tor before preparing or broadcasting shielded transactions."));
  if (input.isRagequit) hints.push(mkHint("ragequit-public", "caution", "address", "Ragequit publicly exits to depositor", "Ragequit exits straight to your original deposit address and permanently links this note publicly.", { requiresAck: true }));
  else if (input.kind === "withdraw" && input.usesRelayer === false) hints.push(mkHint("self-eoa-broadcast", "caution", "address", "Self-broadcast exposes your public wallet", "Paying exit gas from your public wallet links it on-chain. Use a relayer or pinned broadcaster instead.", { requiresAck: true }));
  const rcpt = input.recipientAddress?.trim().toLowerCase() ?? "";
  if (input.kind === "withdraw" && !input.isRagequit && rcpt) {
    if (input.ownDepositAddress && input.ownDepositAddress.trim().toLowerCase() === rcpt) {
      hints.push(mkHint("self-address-collision", "caution", "address", "Withdrawing back to your deposit address", "Exiting to the exact public wallet that deposited links deposit and withdrawal on-chain. Use a fresh one-time address instead.", { requiresAck: true }));
    } else {
      const p = input.knownPersonas?.find((k) => k.address.trim().toLowerCase() === rcpt);
      if (p) { const lbl = clipPersona(p.label); hints.push(mkHint("persona-collision", "caution", "address", `Destination is your ${lbl} wallet`, `Withdrawing straight into ${lbl} links this shielded exit directly to that Cloak persona. Use a fresh one-time address instead.`, { requiresAck: true })); }
    }
  }
  if (!input.amountUnits || !DIGITS.test(input.amountUnits)) return hints;
  const amount = BigInt(input.amountUnits);
  if (amount <= 0n) return hints;
  const sym = input.symbol.toUpperCase(), buckets = input.buckets.filter((b) => b.symbol.toUpperCase() === sym && DIGITS.test(b.amountUnits));
  const amountNum = Number(formatShieldedEntry(input.amountUnits, input.decimals));
  const snap = snapToCleanBucket(amountNum, sym, buckets);
  if (input.kind === "deposit" || input.kind === "withdraw") {
    const dust = /^(USDC|USDT|DAI)$/.test(sym) ? 10n * 10n ** BigInt(input.decimals) : /^W?ETH$/.test(sym) ? 10n ** BigInt(Math.max(0, input.decimals - 2)) : 0n;
    if (dust > 0n && amount < dust) hints.push(mkHint("amount-dust", "caution", "amount", "Small or dust amount", `Very small ${sym} amounts stand out on-chain and can lose a large share to Ethereum gas and protocol fees.`));
    else if (buckets.length > 0 && !buckets.some((b) => BigInt(b.amountUnits) === amount)) {
      const top = [...buckets].sort((a, b) => b.depositCount + b.withdrawCount - (a.depositCount + a.withdrawCount)).slice(0, 3).map((b) => b.label).join(", ");
      hints.push(mkHint("amount-unique", "info", "amount", "Unique amount stands out", top ? `Unusual ${sym} figures are easier to correlate between Shield and Unshield. Common pool buckets include ${top}.` : `Round ${sym} amounts blend in better than highly specific decimals at the public Ethereum boundary.`, { suggestedAmount: snap?.suggested }));
    } else if (buckets.length === 0 && snap) {
      hints.push(mkHint("amount-precise-decimals", "info", "amount", "Unique amount is easy to link", `Exact amounts like ${formatShieldedEntry(input.amountUnits, input.decimals)} ${sym} rarely repeat in the pool. Snap to ${snap.suggested} ${sym}${snap.rem ? ` (leave ${snap.rem})` : ""}.`, { suggestedAmount: snap.suggested }));
    }
  }
  if (input.kind === "withdraw") {
    if (input.availableBalanceUnits && DIGITS.test(input.availableBalanceUnits)) {
      const avail = BigInt(input.availableBalanceUnits);
      if (avail > 0n && amount * 100n >= avail * 98n && snap) hints.push(mkHint("jagged-full-exit", "caution", "amount", "Withdrawing full jagged balance", `Exiting 100% of an odd balance skips change notes. Snap to ${snap.suggested} ${sym} and leave change shielded.`, { suggestedAmount: snap.suggested }));
    }
    const deps = input.recentActivity.filter((e) => (e.kind === "deposit" || e.kind === "shield") && e.symbol.toUpperCase() === sym).map((e) => ({ ts: e.timestamp ? Date.parse(e.timestamp) : NaN, amt: toBigInt(e.amountUnits) })).filter((d) => d.amt > 0n);
    const within5 = (a: bigint, b: bigint) => { const d = a > b ? a - b : b - a; return b > 0n && d * 20n <= b; };
    const matchedSingle = deps.find((d) => within5(amount, d.amt));
    let matchedSubset = false;
    if (!matchedSingle && deps.length >= 2) {
      for (let i = 0; i < Math.min(deps.length, 10) && !matchedSubset; i++) for (let j = i + 1; j < Math.min(deps.length, 10); j++) if (within5(amount, deps[i]!.amt + deps[j]!.amt)) { matchedSubset = true; break; }
    }
    if (matchedSingle || matchedSubset) {
      const bandOthers = buckets.filter((b) => within5(BigInt(b.amountUnits), amount)).reduce((s, b) => s + b.depositCount, 0);
      hints.push(mkHint("round-trip-amount", "caution", "amount", matchedSubset ? "Exit matches sum of recent deposits" : "Exit matches your deposit (±5%)", "Matching your own deposit amount makes deposit↔withdraw correlation easy. Snap to a different common bucket or split across spaced exits.", { requiresAck: bandOthers < 20, suggestedAmount: snap?.suggested }));
    }
    const recentExits = input.recentActivity.filter((e) => (e.kind === "withdraw" || e.kind === "unshield") && e.symbol.toUpperCase() === sym);
    if (recentExits.some((ex) => { const ts = Date.parse(ex.timestamp), exA = toBigInt(ex.amountUnits); return Number.isFinite(ts) && nowMs - ts >= 0 && nowMs - ts <= 86_400_000 && deps.some((d) => within5(amount + exA, d.amt)); })) {
      hints.push(mkHint("split-round-trip", "caution", "timing", "Split exit reconstructs a prior deposit", "Combining this withdrawal with another exit within 24h matches one of your deposits. Space exits further apart or alter amounts.", { requiresAck: true }));
    }
    if (deps.some((d) => Number.isFinite(d.ts) && nowMs - d.ts <= 86_400_000 && d.ts <= nowMs + 60_000 && ((d.amt > amount ? d.amt - amount : amount - d.amt) * 100n <= d.amt * 15n || nowMs - d.ts <= 14_400_000))) {
      hints.push(mkHint("timing-round-trip", "caution", "timing", "Quick deposit-to-withdraw round trip", "Unshielding shortly after a recent deposit narrows the pool anonymity window. Wait 12–36h or until 15+ newer deposits enter the pool.", { requiresAck: true }));
    }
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
  JSON.stringify({ schema: "regents-cloak.shielded-wallet-receipt.v1", redacted: !includeUnredacted, exportedAt: new Date().toISOString(), entries: includeUnredacted ? entries : entries.map((e) => ({ ...e, counterparty: redact(e.counterparty, false, null as unknown as string) || null, txHash: redact(e.txHash, false, null as unknown as string) || null, memo: redact(e.memo, false, null as unknown as string) || null })) }, null, 2);

export const formatBpsPercent = (bps: number) => `${(bps / 100).toFixed(2)}%`;
const RAIL_LABELS: Record<ShieldedBridgeRail, string> = { cow: "CoW Protocol", across: "Across", cctp: "CCTP", direct: "Direct Pool" };
export const railBadgeLabel = (rail: ShieldedBridgeRail) => RAIL_LABELS[rail];
export const evaluatePhase3SwapHints = (p: { sellAmountDecimal: string; sellSymbol: string; sourceChainId: ShieldedChainId; destinationChainId: ShieldedChainId; transportMode: TransportMode; hasIsolatedTorCircuit: boolean; priceImpactBps: number }): PrivacyHint[] => [
  (p.transportMode === "directDegraded" || !p.hasIsolatedTorCircuit) && mkHint("phase3-tor-isolation", "caution", "transport", "Tor circuit isolation missing", "Routing solver quotes without an isolated Tor circuit lets relayers or solvers observe your IP address."),
  (p.sellAmountDecimal.trim().split(".")[1] ?? "").length >= 4 && mkHint("phase3-unique-swap-amount", "info", "amount", "High-precision swap amount", `Highly specific ${p.sellSymbol} decimals are easier to correlate between source shielded unshield and destination fill.`),
  p.sourceChainId !== p.destinationChainId && mkHint("phase3-cross-chain-timing", "info", "timing", "Cross-chain bridge timing window", "Bridging across chains emits linked fill events on the destination chain. Use round amounts and avoid immediately sweeping to your public wallet."),
  p.priceImpactBps >= 150 && mkHint("phase3-elevated-impact", "caution", "split", `Elevated price impact (${formatBpsPercent(p.priceImpactBps)})`, "Splitting large swaps into smaller batches reduces price impact and improves anonymity bucket blending."),
].filter((x): x is PrivacyHint => Boolean(x));

export const isQuoteExpired = (expiresAtUnix: number, nowUnix = Math.floor(Date.now() / 1000)) => nowUnix >= expiresAtUnix;
const HW_MODELS: Record<string, string> = { nano_s: "Ledger Nano S (EOL)", nano_s_plus: "Ledger Nano S Plus", nano_x: "Ledger Nano X", stax: "Ledger Stax", flex: "Ledger Flex", trezor_one: "Trezor Model One", trezor_model_t: "Trezor Model T", trezor_safe_3: "Trezor Safe 3", trezor_safe_5: "Trezor Safe 5" };
const HW_TRANSPORTS: Record<string, string> = { usb_hid: "USB HID", bluetooth: "Bluetooth (blocked)", network: "Network (blocked)", nfc: "NFC (blocked)" };
const AI_TARGETS: Record<string, string> = { zkapieth: "zkAPI (Ethereum ETH)", venicebaseusdc: "Venice (Base USDC)", surplusbaseusdc: "Surplus (Base USDC)", opengradientbaseopg: "OpenGradient (Base $OPG)", boundlesstempousdce: "Boundless (Tempo USDC.e)", darkbloompayout: "Darkbloom Payout" };
export const formatHardwareModelName = (m: string) => HW_MODELS[m.trim().toLowerCase()] ?? m;
export const formatHardwareTransport = (t: string) => HW_TRANSPORTS[t.trim().toLowerCase()] ?? t;
export const formatAiTargetLabel = (t: string) => AI_TARGETS[t.replace(/[\s_]+/g, "").toLowerCase()] ?? t;
export const isValidEvmAddress = (raw: string): boolean => /^0x[0-9a-fA-F]{40}$/.test(raw.trim());
export const isNonZeroEvmAddress = (raw: string): boolean => isValidEvmAddress(raw) && !/^0x0{40}$/i.test(raw.trim());
export function classifySettlementStatus(status: string | null | undefined): { kind: "reverted" | "pending" | "confirmed"; tone: "red" | "amber" | "green" } {
  const s = (status ?? "").toLowerCase();
  return s.includes("revert") || s.includes("fail") ? { kind: "reverted", tone: "red" }
    : s.includes("in_flight") || s.includes("pending") || s.includes("screening") ? { kind: "pending", tone: "amber" }
    : { kind: "confirmed", tone: "green" };
}
export const formatVaultLiveBalances = (v: { liveUsdcDecimal: string; liveEthDecimal: string; liveWethDecimal?: string | null }): string =>
  [`${v.liveUsdcDecimal} USDC`, `${v.liveEthDecimal} ETH`, ...(v.liveWethDecimal && Number(v.liveWethDecimal) > 0 ? [`${v.liveWethDecimal} WETH`] : [])].join(" · ");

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
export const evaluatePrivacyAuditChecks = (r: PrivacyAuditReportDto, onlineAllowed = true): PrivacyAuditCheckItem[] => {
  const stateOk = r.stateFileEncryptedV2 && r.opaqueStateFilename && (r.statePermissionsOctal === "0600" || r.statePermissionsOctal === "0400");
  const uncached = r.artifactsTotalPinned > 0 && r.artifactsVerifiedCount === 0 && r.tamperedArtifactPaths.length === 0;
  const artOk = r.artifactsTotalPinned > 0 && r.artifactsVerifiedCount === r.artifactsTotalPinned && r.tamperedArtifactPaths.length === 0;
  const posture = r.poiPosture.trim().toLowerCase(), poiTestchain = posture === "local-testchain" || posture === "disabled-testchain" || posture === "test-chain-no-poi";
  const poiDisabled = !r.tlsResumptionDisabled || !posture || posture === "disabled" || posture === "none" || posture === "unverified";
  const poiPending = !poiDisabled && (r.poiSynced === false || poiTestchain);
  const poiStatus: PrivacyAuditCheckStatus = poiDisabled ? "attention" : poiPending ? "pending" : "passed";
  const poiDetail = poiPending
    ? (poiTestchain ? `PoI: ${r.poiPosture} (no external POI) · TLS resumption disabled: yes` : `PoI: ${r.poiPosture} (not synced yet — sync wallet) · TLS resumption disabled: yes`)
    : `PoI: ${r.poiPosture || "missing"} · TLS resumption disabled: ${r.tlsResumptionDisabled ? "yes" : "no"}`;
  const oracleStatus: PrivacyAuditCheckStatus = r.chainlinkLive ? "passed" : !onlineAllowed ? "pending" : "attention";
  const oracleDetail = r.chainlinkLive
    ? `Live${r.ethUsdPrice ? ` · ETH $${r.ethUsdPrice}` : ""}${r.usdcUsdPrice ? ` · USDC $${r.usdcUsdPrice}` : ""}${r.oracleAgeSeconds !== null ? ` · ${formatCountdown(r.oracleAgeSeconds)} old` : ""}`
    : (!onlineAllowed ? "Offline — check when online" : "Oracle unavailable or stale");
  return [
    auditRow(
      "state-encryption",
      "Encrypted local state & opaque filename",
      stateOk,
      `v2 encryption: ${r.stateFileEncryptedV2 ? "yes" : "no"} · permissions: ${
        r.statePermissionsOctal
      } · opaque filename: ${r.opaqueStateFilename ? "yes" : "no"}`
    ),
    auditRow("pinned-artifacts", "Pinned ZK prover artifacts", artOk, uncached ? `0/${r.artifactsTotalPinned} cached · pre-warm in Overview before proving` : `${r.artifactsVerifiedCount}/${r.artifactsTotalPinned} verified · ${r.tamperedArtifactPaths.length} tampered`, artOk ? "passed" : uncached ? "pending" : "attention"),
    auditRow("rpc-quorum", "Multi-provider RPC quorum", r.rpcQuorumAgreed && r.rpcQuorumCount > 0, `${formatCount(r.rpcQuorumCount, "provider", "providers")} · ${r.rpcQuorumAgreed ? "consensus agreed" : "consensus mismatch"}`, r.rpcQuorumAgreed && r.rpcQuorumCount > 0 ? "passed" : !onlineAllowed ? "pending" : "attention"),
    auditRow("chainlink-oracle", "Chainlink reference oracle", r.chainlinkLive, oracleDetail, oracleStatus),
    auditRow("poi-tls", "PoI posture & TLS session isolation", poiStatus === "passed", poiDetail, poiStatus),
    auditRow("ephemeral-isolation", "Ephemeral vault & main EOA separation", r.ephemeralReuseCount === 0 && r.mainEoaCollisionCount === 0, `${formatCount(r.ephemeralVaultCount, "vault", "vaults")} · ${r.ephemeralReuseCount} reused · ${r.mainEoaCollisionCount} EOA collisions · ${formatCount(r.consumedQuoteCount, "single-use quote", "single-use quotes")}`),
  ];
};

export const HARDWARE_TX_SIGNING_DISCLOSURE =
  "USB HID transaction and EIP-712 framing (Ledger 0x04/0x0C, Trezor 452/464) has been verified with protocol unit tests and mock HID vectors, and has NOT yet been independently verified on real hardware devices.";

export const isMainnetChainId = (chainId: number): boolean =>
  chainId === 1 || chainId === 42161 || chainId === 137 || chainId === 8453;

export function hasClearSignTxChanged(
  reviewed: ClearSignUnsignedTxDto,
  current: ClearSignUnsignedTxDto,
): boolean {
  return (
    reviewed.chainId !== current.chainId
    || reviewed.nonce !== current.nonce
    || reviewed.gasLimit !== current.gasLimit
    || reviewed.maxFeePerGasWei !== current.maxFeePerGasWei
    || reviewed.maxPriorityFeePerGasWei !== current.maxPriorityFeePerGasWei
    || reviewed.to.toLowerCase() !== current.to.toLowerCase()
    || reviewed.valueWei !== current.valueWei
    || reviewed.dataHex.toLowerCase() !== current.dataHex.toLowerCase()
  );
}

export interface ClearSignApprovalGateInput {
  chainId: number;
  preview: Pick<ClearSignPreviewResponseDto, "requiresExplicitRiskAck" | "binding">;
  mutated: boolean;
  isOffline: boolean;
  allowMainnet: boolean;
  riskAcknowledged: boolean;
  isPreviewOnly?: boolean;
}

export function evaluateClearSignApprovalGate(input: ClearSignApprovalGateInput): string | null {
  if (input.isOffline) {
    return "Offline mode is active — network signing and broadcast are paused.";
  }
  if (input.mutated || input.chainId !== input.preview.binding.chainId) {
    return "Transaction changed after review. Close and re-verify before confirming.";
  }
  if (!input.isPreviewOnly && isMainnetChainId(input.chainId) && !input.allowMainnet) {
    return "Mainnet broadcast is off by default. Enable mainnet opt-in above to continue.";
  }
  if ((input.preview.requiresExplicitRiskAck || input.preview.binding.requiresExplicitRiskAck === true) && !input.riskAcknowledged) {
    return "Confirm that you understand the safety warning above first.";
  }
  return null;
}
