import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, ArrowDownLeft, ArrowUpRight, Copy, Droplet, Eye, EyeOff, HelpCircle, KeyRound, Lock, RefreshCw, Send, Shield, ShieldAlert, Trash2 } from "lucide-react";
import { HoldToConfirmButton, Modal, StatusPill } from "../components/Controls";
import { AlertBanner, ConfirmActionBar, FormRow, ProgressBar, QrCodeSvg, SectionCard, ShowMoreFooter, SubtlePanel, TechnicalErrorBanner } from "../components/primitives";
import { formatInt, shortMiddle } from "../lib/format";
import { cloakIpc, plural } from "../lib/ipc";
import { rpc } from "../lib/rpc";
import { useKeyedAsync, useTauriEvent } from "../lib/hooks";
import type { CloakPlatform } from "../lib/platform";
import type { TransportMode } from "../types/shieldedWallet";

interface ZcashStatusDto {
  network: "testnet" | "mainnet"; mainnetEnabled: boolean; hasWallet: boolean; isOpen: boolean; state: string;
  transportMode: TransportMode; zcashAllowDirectWithoutTor: boolean; endpoint: string;
  secretBacking: { backing: string; label: string; description: string; isOsManaged: boolean; requiresPassphrase: boolean };
  sidecarPresent: boolean; sidecarVerified: boolean; sidecarMessage: string | null; opened: { unifiedAddress?: string; birthdayHeight?: number; useQsk?: boolean } | null;
  balances: { totalZatoshis: number; availableZatoshis: number; pendingZatoshis: number; lockedZatoshis: number; syncedHeight: number; chainTipHeight: number } | null;
  receiveAddress: { unifiedAddress: string; shieldedOnly: boolean; receivers?: string[] } | null;
  history: Array<{ id: string; txid: string; direction: string; status: string; amountZatoshis: number; feeZatoshis?: number; height?: number; pool?: string; memoUntrusted?: string }>;
  pendingTxids: string[];
}
interface ZcashPreparedPaymentDto { reviewId: string; recipient: string; poolEffect: string; amountZatoshis: number; feeZatoshis: number; totalZatoshis: number; expiryHeight: number; expectedConfirmations: number; memo?: string }

const zcashRpc = <T,>(op: string, payload?: unknown): Promise<T> => rpc("zcash_wallet_call", payload === undefined ? { op } : { op, payload });
const utf8Bytes = (s: string) => new TextEncoder().encode(s.trim()).length;
const LOCALE_DEC = new Intl.NumberFormat().formatToParts(1.1).find((p) => p.type === "decimal")?.value ?? ".";
const formatZatoshis = (zats: number | undefined | null): string => {
  if (zats == null || !Number.isFinite(zats)) return `0${LOCALE_DEC}00 ZEC`;
  const trunc = Math.trunc(zats), sign = trunc < 0 ? "−" : "", abs = Math.abs(trunc);
  const whole = formatInt(Math.floor(abs / 100_000_000));
  const frac = String(abs % 100_000_000).padStart(8, "0").replace(/0+$/, "");
  return `${sign}${whole}${LOCALE_DEC}${frac.length < 2 ? frac.padEnd(2, "0") : frac} ZEC`;
};
const humanToken = (raw: string): string => {
  const l = raw.trim().toLowerCase(), known: Record<string, string> = { confirmed: "Confirmed", pending: "Pending", pending_confirmation: "Pending confirmation", expired: "Expired", orchard: "Orchard", sapling: "Sapling", p2sh: "P2SH" };
  return known[l] ?? l.replace(/[_-]+/g, " ").split(/\s+/).filter(Boolean).map((w, i) => (w === "p2sh" ? "P2SH" : w === "nu7" ? "NU7" : i === 0 ? w[0].toUpperCase() + w.slice(1) : w)).join(" ");
};
const formatEndpointLabel = (ep: string): string => {
  const c = ep.replace(/^https?:\/\//i, ""), m = c.match(/^(.*)(:\d+(?:\/.*)?)$/);
  return m && c.length > 34 ? (m[1].length > 22 ? `${shortMiddle(m[1], 12, 10)}${m[2]}` : c) : c.length > 34 ? shortMiddle(c, 14, 14) : c;
};
const parseBirthday = (raw: string): { ok: true; value: number | undefined } | { ok: false; error: string } => {
  const c = raw.trim().replace(/[,\s]+/g, "");
  if (!c) return { ok: true, value: undefined };
  if (!/^\d+$/.test(c)) return { ok: false, error: "Birthday height must be a whole non-negative block number (digits only)." };
  const n = Number(c); return Number.isSafeInteger(n) ? { ok: true, value: n } : { ok: false, error: "Birthday height is out of valid block range." };
};
const Ltr = ({ children, className = "" }: { children: string; className?: string }) => <span dir="ltr" className={`inline-block [unicode-bidi:isolate] ${className}`}>{children}</span>;
const T_BADGE: Record<TransportMode, { tone: "green" | "neutral" | "amber" | "red"; label: string }> = {
  tor: { tone: "green", label: "Tor" }, offline: { tone: "neutral", label: "Offline · Local Only" },
  directDegraded: { tone: "amber", label: "Direct · Opt-in" }, torRequiredUnavailable: { tone: "red", label: "Tor required" },
};
const GUIDE_ITEMS: ReadonlyArray<[string, string]> = [
  ["Testnet Beta & Mainnet lock", "Zcash in Cloak currently runs on Testnet (utest1… shielded Unified Addresses). Mainnet is compile-time locked until Phase 4 independent security audit completes."],
  ["Isolated 24-word ZIP-32 custody", "Uses a dedicated 24-word seed, birthday height, and separate 32-byte SQLCipher DB key sealed by your OS vault (or explicit ≥12-char Linux passphrase; never LocalKeyFile). Existing 12-word EVM phrases and .cloakvault v1 exports never cover Zcash."],
  ["Tor-first single-endpoint confinement", "The SHA-256-verified cloak-zcash-wallet worker runs confined to one active lightwalletd/Zaino TLS server over Tor by default and never silently downgrades to Direct clearnet."],
  ["Pre-broadcast journal & reconciliation", "Amounts and fees use exact integer zatoshis with 2-step review, OS owner confirmation, and durable pre-broadcast journaling. If a broadcast drops mid-flight, reconcile before retrying."],
  ["Inert untrusted memos", "Encrypted memos render strictly as plain text (dir=\"auto\") and are never forwarded to Chat, Local Context, or Connected Apps / MCP."],
];
const ZcashSeedGrid = ({ phrase }: { phrase: string }) => (
  <ol aria-label="24-word Zcash recovery seed" className="grid grid-cols-2 sm:grid-cols-3 gap-1.5 rounded-[8px] bg-subtle border border-hairline p-3">
    {phrase.trim().split(/\s+/).filter(Boolean).map((w, i) => (
      <li key={`${i}-${w}`} className="flex items-center gap-2 rounded-[6px] bg-card border border-hairline px-2 py-1">
        <span className="w-5 text-right text-[0.6875rem] tabular-nums text-muted">{i + 1}</span>
        <span className="font-mono-cloak text-xs font-medium">{w}</span>
      </li>
    ))}
  </ol>
);

export function ZcashWalletView({ platform: _p, onOpenPrivateCloud, onStartTor, onOpenGeneral, onAnnounce }: { platform: CloakPlatform; onOpenPrivateCloud: () => void; onStartTor?: () => void; onOpenGeneral: () => void; onAnnounce: (msg: string) => void; }) {
  const [status, setStatus] = useState<ZcashStatusDto | null>(null), [unlockPass, setUnlockPass] = useState(""), [modal, setModal] = useState<null | "create" | "restore" | "send" | "endpoint" | "forget" | "guide" | "faucet">(null);
  const [createdSeed, setCreatedSeed] = useState<{ mnemonic24: string; birthdayHeight: number; useQsk: boolean } | null>(null);
  const [restoreForm, setRestoreForm] = useState({ phrase: "", birthday: "", bip39Pass: "" }), [showRestorePhrase, setShowRestorePhrase] = useState(false), [sendForm, setSendForm] = useState({ recipient: "", amountZec: "", memo: "" });
  const [review, setReview] = useState<ZcashPreparedPaymentDto | null>(null), [endpointDraft, setEndpointDraft] = useState(""), [revealedSeed, setRevealedSeed] = useState<string | null>(null);
  const [historyLimit, setHistoryLimit] = useState(50), [expandedMemos, setExpandedMemos] = useState<Record<string, boolean>>({}), [showAllPending, setShowAllPending] = useState(false);
  const op = useKeyedAsync(), statusSeqRef = useRef(0), copiedSensitiveRef = useRef(false);
  const clearSensitiveClipboard = useCallback(() => {
    if (copiedSensitiveRef.current) { copiedSensitiveRef.current = false; void cloakIpc.clearClipboard().catch(() => {}); }
  }, []);
  const refresh = useCallback(() => {
    const seq = ++statusSeqRef.current;
    return op.run("status", async () => { const next = await zcashRpc<ZcashStatusDto>("status"); if (statusSeqRef.current === seq) setStatus(next); });
  }, [op.run]);
  useEffect(() => { void refresh(); return () => { setRevealedSeed(null); clearSensitiveClipboard(); }; }, [refresh, clearSensitiveClipboard]);
  useTauriEvent(cloakIpc.onStateChanged, () => { void refresh(); });
  useTauriEvent(cloakIpc.onTorChanged, () => { void refresh(); });
  const runKey = (key: string, fn: () => Promise<void>) => void op.run(key, fn);
  const runStatus = (key: string, fn: () => Promise<ZcashStatusDto>, after?: () => void) => void op.run(key, async () => {
    const seq = ++statusSeqRef.current; const next = await fn();
    if (statusSeqRef.current === seq) setStatus(next);
    after?.();
  });
  const openModal = (m: typeof modal) => { op.clearError(); setModal(m); };
  const closeModal = () => { op.clearError(); setModal(null); };

  const copyZcash = (text: string, sensitive: boolean, label: string) => runKey("copy", async () => {
    const s = await zcashRpc<number>("copySecret", { text, sensitive });
    if (sensitive) copiedSensitiveRef.current = true;
    onAnnounce(`${label} copied (${sensitive ? "auto-" : ""}clears in ${s}s)`);
  });
  if (!status) return <div className="py-8 text-[0.8125rem] text-sec">Loading Zcash Private Funds…</div>;
  const sending = op.isBusy("send"), preparing = op.isBusy("prepare"), locking = op.isBusy("lock") || op.isBusy("forget"), txLocked = sending || locking;
  const onlineAllowed = status.transportMode === "tor" || status.transportMode === "directDegraded", ua = status.receiveAddress?.unifiedAddress ?? status.opened?.unifiedAddress ?? null, tBadge = T_BADGE[status.transportMode];
  const hasUnknown = status.pendingTxids.length > 0, restoreWords = restoreForm.phrase.trim() ? restoreForm.phrase.trim().split(/\s+/).length : 0, memoByteCount = utf8Bytes(sendForm.memo);
  const passphraseMissing = status.secretBacking.requiresPassphrase && unlockPass.trim().length < 12;
  const birthdayCheck = parseBirthday(restoreForm.birthday);
  const displayTip = status.balances ? Math.max(status.balances.syncedHeight, status.balances.chainTipHeight) : 0;
  const syncPct = status.balances && displayTip > 0 ? Math.max(0, Math.min(100, Math.round((status.balances.syncedHeight / displayTip) * 100))) : null;
  const visiblePending = showAllPending ? status.pendingTxids : status.pendingTxids.slice(0, 3);

  return (
    <div className="space-y-4 min-w-0">
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-hairline bg-subtle px-4 py-3 min-w-0">
        <div className="flex flex-wrap items-center gap-2 min-w-0 max-w-full"><StatusPill tone="amber">Zcash Testnet Beta</StatusPill><StatusPill tone={tBadge.tone}>{tBadge.label}</StatusPill><StatusPill tone={status.secretBacking.isOsManaged ? "green" : "amber"} icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>{status.secretBacking.label}</StatusPill></div>
        <div className="flex flex-wrap items-center gap-2 min-w-0 max-w-full">
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-xs" onClick={() => openModal("guide")}><HelpCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>How it works</span></button>
          <button type="button" disabled={txLocked} title={status.endpoint} className="cloak-btn-secondary inline-flex items-center gap-1 max-w-full sm:max-w-[280px] min-w-0 text-xs" onClick={() => { setEndpointDraft(status.endpoint); openModal("endpoint"); }}><span className="shrink-0">Server:</span><Ltr className="min-w-0 flex-1 truncate">{formatEndpointLabel(status.endpoint)}</Ltr></button>
          {status.isOpen && <button type="button" disabled={txLocked || op.isBusy("sync")} className="cloak-btn-secondary text-xs" onClick={() => runStatus("lock", () => zcashRpc<ZcashStatusDto>("lock"), () => { setRevealedSeed(null); clearSensitiveClipboard(); })}>Lock</button>}
        </div>
      </div>
      <SubtlePanel className="text-xs text-sec space-y-1"><p><strong className="text-ink">Strict custody isolation:</strong> Shielded-only Zcash on Testnet Beta using an independent 24-word ZIP-32 seed and separate 32-byte SQLCipher DB key. Existing 12-word EVM phrases and <code>.cloakvault</code> v1 backups never apply to Zcash. Mainnet stays locked until Phase 4 audit completes.</p><p>{status.secretBacking.description}</p></SubtlePanel>
      {status.transportMode === "torRequiredUnavailable" && <AlertBanner tone="err" role="alert" icon={<AlertTriangle aria-hidden="true" className="h-4 w-4" />} title="Tor is required by default for Zcash" actions={<div className="flex flex-wrap items-center gap-1.5">{onStartTor && <button type="button" className="cloak-btn-primary" onClick={onStartTor}>Start Tor</button>}<button type="button" className="cloak-btn-secondary" onClick={onOpenPrivateCloud}>Open Cloud AI</button></div>}><p className="text-sec">Cloak never silently degrades Zcash into Direct mode when Tor is stopped. Start Tor first, or explicitly opt into Direct mode below.</p></AlertBanner>}
      {status.transportMode === "offline" && <AlertBanner tone="neutral" icon={<Lock aria-hidden="true" className="h-4 w-4" />} title="Offline (Local Only)" actions={<button type="button" className="cloak-btn-secondary" onClick={onOpenGeneral}>Allowed connections…</button>}><p className="text-sec">Network access is hard-blocked. Saved Zcash SQLCipher state stays readable locally.</p></AlertBanner>}
      {!status.sidecarVerified && status.sidecarMessage && <AlertBanner tone="warn" role="alert" icon={<ShieldAlert aria-hidden="true" className="h-4 w-4" />} title="cloak-zcash-wallet not staged or SHA-256 unverified"><p className="text-sec">{status.sidecarMessage}</p><a href="https://github.com/regents-ai/cloak/releases" target="_blank" rel="noreferrer" className="mt-1 block font-mono-cloak text-[0.6875rem] text-ink underline break-all">https://github.com/regents-ai/cloak/releases</a></AlertBanner>}
      {hasUnknown && (
        <AlertBanner tone="warn" role="alert" title="Post-Broadcast Reconciliation Required" actions={<button type="button" className="cloak-btn-primary" disabled={!onlineAllowed || txLocked || op.isBusy("reconcile")} onClick={() => runKey("reconcile", async () => { await zcashRpc("reconcile"); const seq = ++statusSeqRef.current; const next = await zcashRpc<ZcashStatusDto>("status"); if (statusSeqRef.current === seq) setStatus(next); onAnnounce("Zcash reconciliation completed"); })}>Reconcile ({formatInt(status.pendingTxids.length)})</button>}>
          <p className="text-sec">{plural(status.pendingTxids.length, "transaction", "transactions")} signed and persisted locally before broadcast confirmation completed. Reconcile before sending again.</p>
          <ul className="mt-1.5 space-y-1">
            {visiblePending.map((txid) => (
              <li key={txid} className="flex items-center justify-between gap-2 rounded bg-card/70 border border-hairline px-2 py-1 text-[0.6875rem]">
                <code dir="ltr" title={txid} className="font-mono-cloak min-w-0 truncate [unicode-bidi:isolate]">{shortMiddle(txid, 14, 10)}</code>
                <button type="button" aria-label="Copy pending transaction ID" className="shrink-0 text-sec hover:text-ink" onClick={() => copyZcash(txid, false, "Pending transaction ID")}><Copy aria-hidden="true" className="h-3 w-3" /></button>
              </li>
            ))}
          </ul>
          {status.pendingTxids.length > 3 && <button type="button" onClick={() => setShowAllPending((v) => !v)} className="mt-1 text-[0.6875rem] font-medium text-ink underline cursor-pointer">{showAllPending ? "Show fewer pending IDs" : `Show all ${formatInt(status.pendingTxids.length)} pending IDs`}</button>}
        </AlertBanner>
      )}
      <TechnicalErrorBanner error={op.error} />
      {status.secretBacking.requiresPassphrase && <SectionCard title="Explicit Zcash Unlock Passphrase (Linux)" subtitle="Freedesktop Secret Service is unavailable. Cloak refuses silent LocalKeyFile fallback and requires an explicit passphrase (≥12 non-whitespace chars)." className="p-4 space-y-1.5"><input type="password" value={unlockPass} onChange={(e) => setUnlockPass(e.target.value)} placeholder="Enter unlock passphrase (≥12 characters)" className="cloak-input w-full" />{passphraseMissing && <p className="text-[0.71875rem] text-warn">Enter at least 12 non-whitespace characters above before creating, restoring, or unlocking.</p>}</SectionCard>}
      {!status.hasWallet ? (
        <section className="cloak-card p-7 text-center space-y-4">
          <div className="mx-auto inline-flex h-11 w-11 items-center justify-center rounded-[12px] bg-subtle border border-hairline"><Shield aria-hidden="true" className="h-5 w-5" /></div>
          <div className="mx-auto max-w-md space-y-1"><h2 className="text-base font-semibold tracking-tight">Shielded Zcash (ZEC) Wallet</h2><p className="text-[0.8125rem] text-sec">Shielded-only Unified Addresses (Orchard), isolated 24-word ZIP-32 custody, SQLCipher DB encryption, and Tor-first lightwalletd/Zaino routing.</p></div>
          <div className="flex flex-wrap justify-center gap-2">
            <button type="button" className="cloak-btn-primary" disabled={op.isBusy("create") || op.isBusy("restore") || !status.sidecarVerified || passphraseMissing} onClick={() => runKey("create", async () => { const seq = ++statusSeqRef.current; const res = await zcashRpc<{ mnemonic24: string; birthdayHeight: number; useQsk: boolean; status: ZcashStatusDto }>("create", { unlockPassphrase: unlockPass || undefined }); setCreatedSeed({ mnemonic24: res.mnemonic24, birthdayHeight: res.birthdayHeight, useQsk: res.useQsk }); if (statusSeqRef.current === seq) setStatus(res.status); openModal("create"); })}>Create 24-word Wallet</button>
            <button type="button" className="cloak-btn-secondary" disabled={op.isBusy("create") || op.isBusy("restore") || !status.sidecarVerified || passphraseMissing} onClick={() => openModal("restore")}>Restore 24-word Seed</button>
          </div>
        </section>
      ) : !status.isOpen ? (
        <SectionCard title="Zcash Wallet Locked" subtitle="Unlock the local SQLCipher vault to view shielded balances, receive address, and activity." className="p-5"><button type="button" className="cloak-btn-primary" disabled={op.isBusy("unlock") || !status.sidecarVerified || passphraseMissing} onClick={() => runStatus("unlock", () => zcashRpc<ZcashStatusDto>("unlock", { unlockPassphrase: unlockPass || undefined }))}>Unlock Zcash Wallet</button></SectionCard>
      ) : <>
        <SectionCard title="Shielded Balance" subtitle={syncPct != null && status.balances ? `Synced height ${formatInt(status.balances.syncedHeight)} / ${formatInt(displayTip)} (${syncPct}%)` : "Not synced yet — click Sync to scan over Tor"} className="p-5 space-y-3" actions={<div className="flex flex-wrap gap-2"><button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!onlineAllowed || txLocked || hasUnknown} title={hasUnknown ? "Reconcile pending broadcast before sending again" : undefined} onClick={() => openModal("send")}><Send aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>Send ZEC</span></button><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!onlineAllowed || txLocked || op.isBusy("sync")} onClick={() => runStatus("sync", () => zcashRpc<ZcashStatusDto>("sync"))}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 shrink-0 ${op.isBusy("sync") ? "animate-spin" : ""}`} /><span>{op.isBusy("sync") ? "Syncing…" : "Sync"}</span></button>{status.network === "testnet" && (status.balances?.totalZatoshis ?? 0) === 0 && (status.balances?.pendingZatoshis ?? 0) === 0 && ua && <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" title="Copies your shielded Unified Address and opens the public Zcash Testnet faucet in your browser." onClick={() => openModal("faucet")}><Droplet aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>Get Testnet ZEC</span></button>}</div>}>
          <div className="min-w-0"><p className="text-[0.6875rem] font-medium text-sec">Spendable (exact integer zatoshis)</p><p className="text-[clamp(1.25rem,5.5vw,1.625rem)] leading-tight font-semibold tracking-tight tabular-nums [overflow-wrap:anywhere]"><Ltr>{formatZatoshis(status.balances?.availableZatoshis)}</Ltr></p></div>
          <div className="flex flex-wrap gap-x-4 gap-y-1 text-xs tabular-nums text-sec"><span>Total: <Ltr>{formatZatoshis(status.balances?.totalZatoshis)}</Ltr></span><span className={(status.balances?.pendingZatoshis ?? 0) > 0 ? "text-warn font-medium" : undefined}>Pending: <Ltr>{formatZatoshis(status.balances?.pendingZatoshis)}</Ltr></span><span>Locked: <Ltr>{formatZatoshis(status.balances?.lockedZatoshis)}</Ltr></span></div>
          {syncPct != null && <ProgressBar percent={syncPct} tone="info" label="Zcash sync progress" />}
        </SectionCard>
        {ua && <SectionCard title="Receive (Shielded-Only Unified Address)" subtitle="Orchard shielded receiver only — never exposes a transparent t-address." className="p-4"><div className="flex flex-col sm:flex-row sm:items-center gap-4 min-w-0"><div className="shrink-0"><QrCodeSvg value={ua} size={112} ariaLabel="Zcash shielded Unified Address QR code" /></div><div className="min-w-0 w-full sm:flex-1 space-y-2"><div className="rounded-[7px] bg-subtle border border-hairline px-3 py-2 min-w-0"><code dir="ltr" className="block font-mono-cloak text-xs break-all [unicode-bidi:isolate]">{ua}</code></div><button type="button" disabled={op.isBusy("copy")} className="cloak-btn-secondary inline-flex items-center gap-1 text-xs" onClick={() => copyZcash(ua, false, "Unified address")}><Copy aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>Copy address</span></button></div></div></SectionCard>}
        <SectionCard title="Shielded Activity" subtitle="Encrypted memos render strictly as inert plain text and are never forwarded to Chat or MCP." className="p-5 space-y-3">
          {!status.history.length ? <p className="text-[0.8125rem] text-sec">No shielded transactions synced yet. Copy your Unified Address above to receive Testnet ZEC, then click Sync.</p> : (
            <>
              <ul className="divide-y divide-hairline">{status.history.slice(0, historyLimit).map((item) => {
                const isIn = item.direction.toLowerCase() === "incoming" || item.direction.toLowerCase() === "received", expanded = Boolean(expandedMemos[item.id]);
                const trimmedMemo = item.memoUntrusted?.trim() ?? "";
                const longMemo = trimmedMemo.length > 55 || Boolean(item.memoUntrusted?.includes("\n"));
                return (
                  <li key={item.id} className="py-2.5 space-y-1.5 min-w-0">
                    <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1 text-[0.8125rem] min-w-0">
                      <div className="flex flex-wrap items-center gap-1.5 min-w-0 max-w-full">
                        {isIn ? <ArrowDownLeft aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-ok" /> : <ArrowUpRight aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-sec" />}
                        <strong className="capitalize">{item.direction}</strong>
                        <StatusPill tone={item.status === "confirmed" ? "green" : "amber"}>{humanToken(item.status)}</StatusPill>
                        {item.pool && <StatusPill tone="neutral">{humanToken(item.pool)}</StatusPill>}
                      </div>
                      <Ltr className="shrink-0 font-semibold tabular-nums">{`${isIn ? "+" : "−"}${formatZatoshis(Math.abs(item.amountZatoshis))}`}</Ltr>
                    </div>
                    <div className="flex flex-wrap items-center justify-between gap-2 text-[0.6875rem] text-sec min-w-0">
                      <div className="flex min-w-0 max-w-full items-center gap-1.5"><code dir="ltr" title={item.txid} className="truncate font-mono-cloak [unicode-bidi:isolate]">{shortMiddle(item.txid, 14, 10)}</code><button type="button" aria-label="Copy transaction ID" className="shrink-0 text-sec hover:text-ink" onClick={() => copyZcash(item.txid, false, "Transaction ID")}><Copy aria-hidden="true" className="h-3 w-3" /></button></div>
                      <div className="flex flex-wrap gap-3 tabular-nums">{item.height != null && <span>Block {formatInt(item.height)}</span>}{item.feeZatoshis != null && item.feeZatoshis > 0 && <span>Fee <Ltr>{formatZatoshis(item.feeZatoshis)}</Ltr></span>}</div>
                    </div>
                    {trimmedMemo && (
                      <div className="rounded bg-subtle border border-hairline px-2.5 py-1.5 space-y-1 min-w-0">
                        <span className="block text-[0.625rem] text-sec">Untrusted memo · plain text only · never sent to Chat or MCP</span>
                        <p dir="auto" className={`font-mono-cloak text-[0.71875rem] text-ink whitespace-pre-wrap [overflow-wrap:anywhere] ${expanded ? "" : "line-clamp-3"}`}>{item.memoUntrusted}</p>
                        {longMemo && <button type="button" onClick={() => setExpandedMemos((p) => ({ ...p, [item.id]: !p[item.id] }))} className="text-[0.6875rem] font-medium text-sec underline cursor-pointer">{expanded ? "Show less" : "Show full memo"}</button>}
                      </div>
                    )}
                  </li>
                );
              })}</ul>
              <ShowMoreFooter shown={historyLimit} total={status.history.length} onMore={() => setHistoryLimit((n) => n + 50)} />
            </>
          )}
        </SectionCard>
        <SectionCard title="Transport & Isolated Recovery" subtitle={status.opened?.birthdayHeight != null ? `Birthday height ${formatInt(status.opened.birthdayHeight)} · Quantum-safe key (QSK): ${status.opened.useQsk === false ? "Off" : "Enabled"}` : undefined} className="p-4 space-y-3" actions={<div className="flex flex-wrap gap-2"><button type="button" disabled={txLocked || op.isBusy("reveal")} className="cloak-btn-secondary inline-flex items-center gap-1.5 text-xs" onClick={() => runKey("reveal", async () => setRevealedSeed((await zcashRpc<{ mnemonic24: string }>("revealSeed", { unlockPassphrase: unlockPass || undefined })).mnemonic24))}><Eye aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>Reveal 24-word Seed</span></button><button type="button" disabled={txLocked} className="cloak-btn-danger inline-flex items-center gap-1.5 text-xs" onClick={() => openModal("forget")}><Trash2 aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>Forget</span></button></div>}>
          <label className="inline-flex items-start gap-2 text-[0.8125rem] cursor-pointer"><input type="checkbox" className="mt-0.5 shrink-0" disabled={txLocked || op.isBusy("policy")} checked={status.zcashAllowDirectWithoutTor} onChange={(e) => runStatus("policy", () => zcashRpc<ZcashStatusDto>("setTransportPolicy", { zcashAllowDirectWithoutTor: e.target.checked }))} /><span>Explicitly allow Direct clearnet in All modes (off by default; ignored in Local only / Anon only)</span></label>
          {revealedSeed && <div className="space-y-2"><ZcashSeedGrid phrase={revealedSeed} /><div className="flex flex-wrap gap-2"><button type="button" disabled={op.isBusy("copy")} className="cloak-btn-secondary text-xs" onClick={() => copyZcash(revealedSeed, true, "Zcash seed")}>Copy (clears in 30s)</button><button type="button" className="cloak-btn-secondary text-xs" onClick={() => setRevealedSeed(null)}>Hide</button></div></div>}
        </SectionCard>
      </>}
      <Modal open={modal === "create" && createdSeed !== null} onClose={() => { setModal(null); setCreatedSeed(null); }} title="Back up your 24-word Zcash seed" subtitle="Write down all 24 words and your birthday height. Separate from EVM 12-word phrases and .cloakvault v1 exports.">
        {createdSeed && <div className="space-y-3 text-[0.8125rem]"><ZcashSeedGrid phrase={createdSeed.mnemonic24} /><p className="text-sec tabular-nums">Birthday height: {formatInt(createdSeed.birthdayHeight)} · Quantum-safe key (QSK): {createdSeed.useQsk ? "Enabled" : "Off"}</p><div className="flex flex-wrap items-center justify-between gap-2"><button type="button" disabled={op.isBusy("copy")} className="cloak-btn-secondary text-xs" onClick={() => copyZcash(createdSeed.mnemonic24, true, "Zcash seed")}>Copy (clears in 30s)</button><button type="button" className="cloak-btn-primary" onClick={() => { setModal(null); setCreatedSeed(null); }}>I wrote down all 24 words</button></div></div>}
      </Modal>
      <Modal open={modal === "restore"} busy={op.isBusy("restore")} onClose={() => { if (!op.isBusy("restore")) closeModal(); }} title="Restore 24-word Zcash Wallet" subtitle="12-word EVM Private Funds phrases are never valid for Zcash.">
        <div className="space-y-3">
          <TechnicalErrorBanner error={op.error} />
          <FormRow label={`24-word BIP-39 Zcash seed (${restoreWords} / 24 words)`} actions={<button type="button" className="inline-flex items-center gap-1 text-[0.6875rem] font-medium text-sec hover:text-ink cursor-pointer" onClick={() => setShowRestorePhrase((v) => !v)}>{showRestorePhrase ? <EyeOff aria-hidden="true" className="h-3 w-3" /> : <Eye aria-hidden="true" className="h-3 w-3" />}{showRestorePhrase ? "Hide" : "Show"}</button>}>
            {showRestorePhrase ? <textarea rows={3} value={restoreForm.phrase} onChange={(e) => setRestoreForm((p) => ({ ...p, phrase: e.target.value }))} placeholder="word1 word2 … word24" className="cloak-input font-mono-cloak w-full resize-y" /> : <input type="password" value={restoreForm.phrase} onChange={(e) => setRestoreForm((p) => ({ ...p, phrase: e.target.value }))} placeholder="word1 word2 … word24" className="cloak-input font-mono-cloak w-full" />}
            {restoreWords === 12 && <p className="text-[0.71875rem] text-warn">That looks like a 12-word EVM phrase. Zcash requires its own 24-word seed.</p>}
          </FormRow>
          <FormRow label="Birthday height (optional — speeds up initial scan)" error={!birthdayCheck.ok ? birthdayCheck.error : undefined}><input type="text" value={restoreForm.birthday} onChange={(e) => setRestoreForm((p) => ({ ...p, birthday: e.target.value }))} placeholder="e.g. 2800000" className="cloak-input w-full tabular-nums" /></FormRow>
          <FormRow label="BIP-39 passphrase (unsupported in Beta v1 — leave blank)"><input type="password" value={restoreForm.bip39Pass} onChange={(e) => setRestoreForm((p) => ({ ...p, bip39Pass: e.target.value }))} placeholder="Leave blank" className="cloak-input w-full" /></FormRow>
          <ConfirmActionBar confirmLabel="Restore Zcash Wallet" busy={op.isBusy("restore")} disabled={restoreWords !== 24 || !birthdayCheck.ok} onCancel={() => { if (!op.isBusy("restore")) closeModal(); }} onConfirm={() => { if (!birthdayCheck.ok) return; runStatus("restore", () => zcashRpc<ZcashStatusDto>("restore", { mnemonic24: restoreForm.phrase, birthdayHeight: birthdayCheck.value, bip39Passphrase: restoreForm.bip39Pass || undefined, unlockPassphrase: unlockPass || undefined }), () => { setRestoreForm({ phrase: "", birthday: "", bip39Pass: "" }); setShowRestorePhrase(false); closeModal(); onAnnounce("Zcash wallet restored"); }); }} />
        </div>
      </Modal>
      <Modal open={modal === "send"} busy={sending || preparing} editing={Boolean(review)} onClose={() => { if (!sending && !preparing) { closeModal(); setReview(null); } }} title={review ? "Review Exact Zcash Send" : "Send Zcash (ZEC)"} subtitle={review ? "Verify every field before owner confirmation." : `Available: ${formatZatoshis(status.balances?.availableZatoshis)} · Route: ${tBadge.label}`}>
        <div className="space-y-3 text-[0.8125rem]">
          <TechnicalErrorBanner error={op.error} />
          {review ? <>
            <p><strong className="text-ink">Recipient:</strong> <code dir="ltr" className="font-mono-cloak break-all [unicode-bidi:isolate]">{review.recipient}</code></p>
            <p><strong className="text-ink">Pool / Privacy:</strong> {review.poolEffect} · <strong className="text-ink">Route:</strong> {tBadge.label}</p>
            <p className="tabular-nums"><strong className="text-ink">Amount:</strong> <Ltr>{formatZatoshis(review.amountZatoshis)}</Ltr> · <strong className="text-ink">Fee:</strong> <Ltr>{formatZatoshis(review.feeZatoshis)}</Ltr> · <strong className="text-ink">Exact Total:</strong> <Ltr>{formatZatoshis(review.totalZatoshis)}</Ltr></p>
            <p className="text-sec tabular-nums">Expiry height: {formatInt(review.expiryHeight)} (~{plural(review.expectedConfirmations, "confirmation", "confirmations")})</p>
            {review.memo?.trim() && <p dir="auto" className="font-mono-cloak rounded bg-subtle border border-hairline p-2 whitespace-pre-wrap [overflow-wrap:anywhere]">Encrypted memo: {review.memo}</p>}
            <ConfirmActionBar left={<button type="button" disabled={sending} className="cloak-btn-secondary" onClick={() => setReview(null)}>Back</button>} confirmLabel="Approve & Broadcast" busyLabel="Proving & Broadcasting…" busy={sending} onCancel={() => { if (!sending) { setReview(null); closeModal(); } }} onConfirm={() => runKey("send", async () => { await zcashRpc("authorizeAndSend", { reviewId: review.reviewId }); setReview(null); closeModal(); const seq = ++statusSeqRef.current; const next = await zcashRpc<ZcashStatusDto>("status"); if (statusSeqRef.current === seq) setStatus(next); onAnnounce("Zcash shielded transaction submitted"); })} />
          </> : <>
            <FormRow label="Shielded Unified Address or ZIP-321 URI"><input type="text" value={sendForm.recipient} onChange={(e) => setSendForm((p) => ({ ...p, recipient: e.target.value }))} placeholder="utest1… or zcash:…" className="cloak-input font-mono-cloak w-full" /></FormRow>
            <FormRow label="Amount (ZEC, up to 8 decimal places)"><input type="text" value={sendForm.amountZec} onChange={(e) => setSendForm((p) => ({ ...p, amountZec: e.target.value }))} placeholder="0.01" className="cloak-input w-full tabular-nums" /></FormRow>
            <FormRow label={`Encrypted shielded memo (optional · ${memoByteCount} / 512 bytes)`}><textarea rows={3} value={sendForm.memo} onChange={(e) => setSendForm((p) => ({ ...p, memo: e.target.value }))} placeholder="Optional encrypted memo" className="cloak-input w-full resize-y" />{memoByteCount > 512 && <p className="text-[0.71875rem] text-err">Memo exceeds Zcash’s 512-byte encrypted limit.</p>}</FormRow>
            <ConfirmActionBar confirmLabel="Review Send" busy={preparing} disabled={!sendForm.recipient.trim() || !sendForm.amountZec.trim() || memoByteCount > 512} onCancel={() => { if (!preparing) closeModal(); }} onConfirm={() => runKey("prepare", async () => setReview(await zcashRpc<ZcashPreparedPaymentDto>("preparePayment", sendForm)))} />
          </>}
        </div>
      </Modal>
      <Modal open={modal === "endpoint"} busy={op.isBusy("endpoint")} onClose={() => { if (!op.isBusy("endpoint")) closeModal(); }} title="Zcash lightwalletd / Zaino Server" subtitle="Single-endpoint isolation: :443, :9067, or validated custom TLS port ≥1024.">
        <div className="space-y-3">
          <TechnicalErrorBanner error={op.error} />
          <div className="flex flex-wrap gap-2 text-xs">
            <button type="button" className="cloak-btn-secondary" onClick={() => setEndpointDraft("")}>Default (testnet.zec.rocks:443)</button>
            <button type="button" className="cloak-btn-secondary" onClick={() => setEndpointDraft("lightwalletd.testnet.electriccoin.co:9067")}>Fallback (:9067)</button>
          </div>
          <FormRow label="host:port (blank = default)"><input type="text" value={endpointDraft} onChange={(e) => setEndpointDraft(e.target.value)} placeholder="testnet.zec.rocks:443" className="cloak-input font-mono-cloak w-full" /></FormRow>
          <ConfirmActionBar confirmLabel="Save Server" busy={op.isBusy("endpoint")} onCancel={() => { if (!op.isBusy("endpoint")) closeModal(); }} onConfirm={() => runStatus("endpoint", () => zcashRpc<ZcashStatusDto>("setEndpoint", { endpoint: endpointDraft }), () => closeModal())} />
        </div>
      </Modal>
      <Modal open={modal === "guide"} onClose={closeModal} title="How Zcash Works in Cloak" subtitle="Shielded-only architecture, custody isolation, and honest beta boundaries.">
        <div className="space-y-3 text-[0.8125rem]">
          <ul className="space-y-2.5">{GUIDE_ITEMS.map(([title, body]) => <li key={title} className="rounded-[8px] border border-hairline bg-subtle p-3 space-y-0.5"><p className="font-semibold text-ink">{title}</p><p className="text-sec leading-relaxed">{body}</p></li>)}</ul>
          <div className="flex flex-wrap items-center justify-between gap-2 pt-1"><span className="text-[0.71875rem] text-sec">Full guide: <code>docs/zcash-wallet.md</code></span><button type="button" className="cloak-btn-primary" onClick={closeModal}>Done</button></div>
        </div>
      </Modal>
      <Modal open={modal === "faucet" && ua !== null} onClose={closeModal} title="Testnet Faucet" maxWidth="max-w-md">
        {ua && <div className="space-y-4 text-[0.8125rem]"><p className="text-sec leading-relaxed break-words">Cloak will copy your shielded Testnet Unified Address and open https://faucet.testnet.z.cash in your browser. External faucets can observe your IP unless opened over Tor Browser.</p><div className="flex flex-wrap justify-end gap-2"><button type="button" className="cloak-btn-secondary" onClick={closeModal}>Cancel</button><a href="https://faucet.testnet.z.cash" target="_blank" rel="noreferrer" data-autofocus onClick={() => { copyZcash(ua, false, "Unified address"); setModal(null); }} className="cloak-btn-primary inline-flex items-center no-underline">Copy Address &amp; Open Faucet</a></div></div>}
      </Modal>
      <Modal open={modal === "forget"} busy={op.isBusy("forget")} onClose={() => { if (!op.isBusy("forget")) closeModal(); }} title="Forget Zcash Wallet?" maxWidth="max-w-md">
        <div className="space-y-4 text-[0.8125rem]"><TechnicalErrorBanner error={op.error} /><p className="text-sec">Removes the local Zcash SQLCipher database and sealed seed/DB key for {status.network}. EVM wallets are unaffected.</p><div className="flex flex-wrap justify-end gap-2"><button type="button" disabled={op.isBusy("forget")} className="cloak-btn-secondary" onClick={closeModal}>Cancel</button><HoldToConfirmButton disabled={txLocked} className="cloak-btn-danger" onConfirm={() => runStatus("forget", () => zcashRpc<ZcashStatusDto>("forget"), () => { closeModal(); setRevealedSeed(null); clearSensitiveClipboard(); })} holdingLabel="Keep holding…">Hold to Forget Zcash</HoldToConfirmButton></div></div>
      </Modal>
    </div>
  );
}
export default ZcashWalletView;
