import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, Copy, Eye, KeyRound, Lock, RefreshCw, Send, Shield, ShieldAlert, Trash2 } from "lucide-react";
import { HoldToConfirmButton, Modal, StatusPill } from "../components/Controls";
import { AlertBanner, ConfirmActionBar, FormRow, SectionCard, ShowMoreFooter, SubtlePanel, TechnicalErrorBanner } from "../components/primitives";
import { formatInt } from "../lib/format";
import { cloakIpc, plural } from "../lib/ipc";
import { rpc } from "../lib/rpc";
import { useKeyedAsync, useTauriEvent } from "../lib/hooks";
import type { CloakPlatform } from "../lib/platform";
import type { TransportMode } from "../types/shieldedWallet";

interface ZcashStatusDto {
  network: "testnet" | "mainnet"; mainnetEnabled: boolean; hasWallet: boolean; isOpen: boolean; state: string;
  transportMode: TransportMode; zcashAllowDirectWithoutTor: boolean; endpoint: string;
  secretBacking: { backing: string; label: string; description: string; isOsManaged: boolean; requiresPassphrase: boolean };
  sidecarPresent: boolean; sidecarVerified: boolean; sidecarMessage: string | null; opened: { unifiedAddress?: string } | null;
  balances: { totalZatoshis: number; availableZatoshis: number; pendingZatoshis: number; lockedZatoshis: number; syncedHeight: number; chainTipHeight: number } | null;
  receiveAddress: { unifiedAddress: string; shieldedOnly: boolean } | null;
  history: Array<{ id: string; txid: string; direction: string; status: string; amountZatoshis: number; feeZatoshis?: number; height?: number; memoUntrusted?: string }>;
  pendingTxids: string[];
}
interface ZcashPreparedPaymentDto { reviewId: string; recipient: string; poolEffect: string; amountZatoshis: number; feeZatoshis: number; totalZatoshis: number; expiryHeight: number; expectedConfirmations: number; memo?: string }

const zcashRpc = <T,>(op: string, payload?: unknown): Promise<T> => rpc("zcash_wallet_call", payload === undefined ? { op } : { op, payload });
const formatZatoshis = (zats: number | undefined | null): string => {
  if (zats == null || !Number.isFinite(zats)) return "0.00 ZEC";
  const trunc = Math.trunc(zats), sign = trunc < 0 ? "-" : "", abs = Math.abs(trunc);
  const whole = Math.floor(abs / 100_000_000).toLocaleString("en-US");
  const frac = String(abs % 100_000_000).padStart(8, "0").replace(/0+$/, "");
  return `${sign}${whole}.${frac.length < 2 ? frac.padEnd(2, "0") : frac} ZEC`;
};
const T_BADGE: Record<TransportMode, { tone: "green" | "neutral" | "amber" | "red"; label: string }> = {
  tor: { tone: "green", label: "Tor" }, offline: { tone: "neutral", label: "Offline · Local Only" },
  directDegraded: { tone: "amber", label: "Direct · Opt-in" }, torRequiredUnavailable: { tone: "red", label: "Tor required" },
};

export function ZcashWalletView({ platform: _p, onOpenPrivateCloud, onStartTor, onOpenGeneral, onAnnounce }: { platform: CloakPlatform; onOpenPrivateCloud: () => void; onStartTor?: () => void; onOpenGeneral: () => void; onAnnounce: (msg: string) => void; }) {
  const [status, setStatus] = useState<ZcashStatusDto | null>(null), [unlockPass, setUnlockPass] = useState(""), [modal, setModal] = useState<null | "create" | "restore" | "send" | "endpoint" | "forget">(null);
  const [createdSeed, setCreatedSeed] = useState<{ mnemonic24: string; birthdayHeight: number; useQsk: boolean } | null>(null);
  const [restoreForm, setRestoreForm] = useState({ phrase: "", birthday: "", bip39Pass: "" }), [sendForm, setSendForm] = useState({ recipient: "", amountZec: "", memo: "" });
  const [review, setReview] = useState<ZcashPreparedPaymentDto | null>(null), [endpointDraft, setEndpointDraft] = useState(""), [revealedSeed, setRevealedSeed] = useState<string | null>(null);
  const [historyLimit, setHistoryLimit] = useState(50), [expandedMemos, setExpandedMemos] = useState<Record<string, boolean>>({});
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
  if (!status) return <div className="py-8 text-[13px] text-sec">Loading Zcash Private Funds…</div>;
  const sending = op.isBusy("send"), preparing = op.isBusy("prepare"), locking = op.isBusy("lock") || op.isBusy("forget"), txLocked = sending || locking;
  const onlineAllowed = status.transportMode === "tor" || status.transportMode === "directDegraded", ua = status.receiveAddress?.unifiedAddress ?? status.opened?.unifiedAddress ?? null, tBadge = T_BADGE[status.transportMode];

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-hairline bg-subtle px-4 py-3">
        <div className="flex flex-wrap items-center gap-2"><StatusPill tone="amber">Zcash Testnet Beta</StatusPill><StatusPill tone={tBadge.tone}>{tBadge.label}</StatusPill><StatusPill tone={status.secretBacking.isOsManaged ? "green" : "amber"} icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>{status.secretBacking.label}</StatusPill></div>
        <div className="flex items-center gap-2">
          <button type="button" disabled={txLocked} title={status.endpoint} className="cloak-btn-secondary max-w-[260px] truncate text-[12px]" onClick={() => { setEndpointDraft(status.endpoint); openModal("endpoint"); }}>Server: {status.endpoint}</button>
          {status.isOpen && <button type="button" disabled={txLocked || op.isBusy("sync")} className="cloak-btn-secondary text-[12px]" onClick={() => runStatus("lock", () => zcashRpc<ZcashStatusDto>("lock"), () => { setRevealedSeed(null); clearSensitiveClipboard(); })}>Lock</button>}
        </div>
      </div>
      <SubtlePanel className="text-[12px] text-sec space-y-1"><p><strong className="text-ink">Strict Custody Isolation:</strong> Zcash uses an independent 24-word ZIP-32 seed and separate 32-byte SQLCipher DB key. Existing 12-word EVM phrases and <code>.cloakvault</code> v1 exports do not cover Zcash. Mainnet remains locked until Phase 4 audit completes.</p><p>{status.secretBacking.description}</p></SubtlePanel>
      {status.transportMode === "torRequiredUnavailable" && <AlertBanner tone="err" role="alert" icon={<AlertTriangle aria-hidden="true" className="h-4 w-4" />} title="Tor is required by default for Zcash" actions={<div className="flex flex-wrap items-center gap-1.5">{onStartTor && <button type="button" className="cloak-btn-primary" onClick={onStartTor}>Start Tor</button>}<button type="button" className="cloak-btn-secondary" onClick={onOpenPrivateCloud}>Open Cloud AI</button></div>}><p className="text-sec">Cloak never silently degrades Zcash into Direct mode when Tor is stopped. Start Tor first, or explicitly opt into Direct mode below.</p></AlertBanner>}
      {status.transportMode === "offline" && <AlertBanner tone="neutral" icon={<Lock aria-hidden="true" className="h-4 w-4" />} title="Offline (Local Only)" actions={<button type="button" className="cloak-btn-secondary" onClick={onOpenGeneral}>Allowed connections…</button>}><p className="text-sec">Network access is hard-blocked. Saved Zcash SQLCipher state stays readable locally.</p></AlertBanner>}
      {!status.sidecarVerified && status.sidecarMessage && <AlertBanner tone="warn" role="alert" icon={<ShieldAlert aria-hidden="true" className="h-4 w-4" />} title="cloak-zcash-wallet not staged or SHA-256 unverified"><p className="text-sec">{status.sidecarMessage}</p></AlertBanner>}
      {status.pendingTxids.length > 0 && <AlertBanner tone="warn" role="alert" title="Post-Broadcast Reconciliation Required" actions={<button type="button" className="cloak-btn-primary" disabled={!onlineAllowed || txLocked || op.isBusy("reconcile")} onClick={() => runKey("reconcile", async () => { await zcashRpc("reconcile"); const seq = ++statusSeqRef.current; const next = await zcashRpc<ZcashStatusDto>("status"); if (statusSeqRef.current === seq) setStatus(next); onAnnounce("Zcash reconciliation completed"); })}>Reconcile ({formatInt(status.pendingTxids.length)})</button>}><p className="text-sec">{plural(status.pendingTxids.length, "transaction", "transactions")} signed and persisted locally before broadcast confirmation completed. Reconcile before retrying.</p></AlertBanner>}
      <TechnicalErrorBanner error={op.error} />
      {status.secretBacking.requiresPassphrase && <SectionCard title="Explicit Zcash Unlock Passphrase (Linux)" subtitle="Freedesktop Secret Service is unavailable. Cloak refuses silent LocalKeyFile fallback and requires an explicit passphrase (≥12 chars)." className="p-4"><input type="password" value={unlockPass} onChange={(e) => setUnlockPass(e.target.value)} placeholder="Enter unlock passphrase (≥12 characters)" className="cloak-input w-full" /></SectionCard>}
      {!status.hasWallet ? (
        <section className="cloak-card p-7 text-center space-y-4">
          <div className="mx-auto inline-flex h-11 w-11 items-center justify-center rounded-[12px] bg-subtle border border-hairline"><Shield aria-hidden="true" className="h-5 w-5" /></div>
          <div className="mx-auto max-w-md space-y-1"><h2 className="text-[16px] font-semibold">Shielded Zcash (ZEC) Wallet</h2><p className="text-[12.5px] text-sec">Independent 24-word ZIP-32 custody, SQLCipher DB encryption, and Tor-first lightwalletd/Zaino routing.</p></div>
          <div className="flex flex-wrap justify-center gap-2">
            <button type="button" className="cloak-btn-primary" disabled={op.isBusy("create") || op.isBusy("restore") || !status.sidecarVerified} onClick={() => runKey("create", async () => { const seq = ++statusSeqRef.current; const res = await zcashRpc<{ mnemonic24: string; birthdayHeight: number; useQsk: boolean; status: ZcashStatusDto }>("create", { unlockPassphrase: unlockPass || undefined }); setCreatedSeed({ mnemonic24: res.mnemonic24, birthdayHeight: res.birthdayHeight, useQsk: res.useQsk }); if (statusSeqRef.current === seq) setStatus(res.status); openModal("create"); })}>Create 24-word Wallet</button>
            <button type="button" className="cloak-btn-secondary" disabled={op.isBusy("create") || op.isBusy("restore") || !status.sidecarVerified} onClick={() => openModal("restore")}>Restore 24-word Seed</button>
          </div>
        </section>
      ) : !status.isOpen ? (
        <SectionCard title="Zcash Wallet Locked" subtitle="Unlock the local SQLCipher vault to view shielded balances, receive address, and history." className="p-5"><button type="button" className="cloak-btn-primary" disabled={op.isBusy("unlock") || !status.sidecarVerified} onClick={() => runStatus("unlock", () => zcashRpc<ZcashStatusDto>("unlock", { unlockPassphrase: unlockPass || undefined }))}>Unlock Zcash Wallet</button></SectionCard>
      ) : <>
        <SectionCard title="Shielded Balance (Integer Zatoshis)" subtitle={status.balances ? `Synced height ${status.balances.syncedHeight.toLocaleString()} / ${status.balances.chainTipHeight.toLocaleString()}` : "Ready to sync"} className="p-5 space-y-3" actions={<div className="flex gap-2"><button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!onlineAllowed || txLocked} onClick={() => openModal("send")}><Send aria-hidden="true" className="h-3.5 w-3.5" /><span>Send ZEC</span></button><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!onlineAllowed || txLocked || op.isBusy("sync")} onClick={() => runStatus("sync", () => zcashRpc<ZcashStatusDto>("sync"))}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${op.isBusy("sync") ? "animate-spin" : ""}`} /><span>Sync</span></button></div>}>
          <p className="text-[24px] font-semibold tabular-nums">{formatZatoshis(status.balances?.availableZatoshis)}</p>
          <div className="flex flex-wrap gap-4 text-[12px] tabular-nums text-sec"><span>Total: {formatZatoshis(status.balances?.totalZatoshis)}</span><span>Pending: {formatZatoshis(status.balances?.pendingZatoshis)}</span><span>Locked: {formatZatoshis(status.balances?.lockedZatoshis)}</span></div>
        </SectionCard>
        {ua && <SectionCard title="Shielded-Only Unified Address" subtitle="Never includes a transparent receiver." className="p-4"><div className="flex items-center justify-between gap-3 rounded-[7px] bg-subtle border border-hairline px-3 py-2"><code className="min-w-0 flex-1 font-mono-cloak text-[12px] break-all">{ua}</code><button type="button" disabled={op.isBusy("copy")} className="cloak-btn-secondary shrink-0 inline-flex items-center gap-1" onClick={() => copyZcash(ua, false, "Unified address")}><Copy aria-hidden="true" className="h-3.5 w-3.5" /><span>Copy</span></button></div></SectionCard>}
        <SectionCard title="History & Untrusted Memos" subtitle="Memos render strictly as inert plain text and are never forwarded to Chat or MCP." className="p-5 space-y-3">
          {!status.history.length ? <p className="text-[12.5px] text-sec">No Zcash shielded transactions synced yet.</p> : (
            <>
              <ul className="divide-y divide-hairline">{status.history.slice(0, historyLimit).map((item) => {
                const expanded = Boolean(expandedMemos[item.id]);
                const longMemo = Boolean(item.memoUntrusted && (item.memoUntrusted.length > 100 || item.memoUntrusted.includes("\n")));
                return (
                  <li key={item.id} className="py-2.5 space-y-1">
                    <div className="flex items-center justify-between gap-2 text-[13px]"><div className="flex items-center gap-2"><strong className="capitalize">{item.direction}</strong><StatusPill tone={item.status === "confirmed" ? "green" : "amber"}>{item.status}</StatusPill></div><span className="shrink-0 font-semibold tabular-nums">{formatZatoshis(item.amountZatoshis)}</span></div>
                    <p className="font-mono-cloak text-[11px] text-sec break-all">{item.txid}</p>
                    {item.memoUntrusted && (
                      <div className="rounded bg-subtle border border-hairline px-2.5 py-1.5 space-y-1">
                        <span className="block text-[10px] text-sec">Untrusted memo (plain text):</span>
                        <p dir="auto" className={`font-mono-cloak text-[11.5px] text-ink whitespace-pre-wrap [overflow-wrap:anywhere] ${expanded ? "" : "line-clamp-3"}`}>{item.memoUntrusted}</p>
                        {longMemo && <button type="button" onClick={() => setExpandedMemos((p) => ({ ...p, [item.id]: !p[item.id] }))} className="text-[11px] font-medium text-sec underline cursor-pointer">{expanded ? "Show less" : "Show full memo"}</button>}
                      </div>
                    )}
                  </li>
                );
              })}</ul>
              <ShowMoreFooter shown={historyLimit} total={status.history.length} onMore={() => setHistoryLimit((n) => n + 50)} />
            </>
          )}
        </SectionCard>
        <SectionCard title="Transport & Recovery" className="p-4 space-y-3" actions={<div className="flex gap-2"><button type="button" disabled={txLocked || op.isBusy("reveal")} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => runKey("reveal", async () => setRevealedSeed((await zcashRpc<{ mnemonic24: string }>("revealSeed", { unlockPassphrase: unlockPass || undefined })).mnemonic24))}><Eye aria-hidden="true" className="h-3.5 w-3.5" /><span>Reveal 24-word Seed</span></button><button type="button" disabled={txLocked} className="cloak-btn-danger inline-flex items-center gap-1" onClick={() => openModal("forget")}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /><span>Forget</span></button></div>}>
          <label className="inline-flex items-center gap-2 text-[12.5px] cursor-pointer"><input type="checkbox" disabled={txLocked || op.isBusy("policy")} checked={status.zcashAllowDirectWithoutTor} onChange={(e) => runStatus("policy", () => zcashRpc<ZcashStatusDto>("setTransportPolicy", { zcashAllowDirectWithoutTor: e.target.checked }))} /><span>Explicitly allow Direct clearnet in Private Cloud (off by default; ignored in Local Only / Anon Only)</span></label>
          {revealedSeed && <div className="rounded-[7px] bg-subtle border border-hairline p-3 space-y-2"><p className="font-mono-cloak text-[12px] break-words">{revealedSeed}</p><div className="flex gap-2"><button type="button" disabled={op.isBusy("copy")} className="cloak-btn-secondary text-[12px]" onClick={() => copyZcash(revealedSeed, true, "Zcash seed")}>Copy (clears in 30s)</button><button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => setRevealedSeed(null)}>Hide</button></div></div>}
        </SectionCard>
      </>}
      <Modal open={modal === "create" && createdSeed !== null} onClose={() => { setModal(null); setCreatedSeed(null); }} title="Back up your 24-word Zcash seed" subtitle="Separate from EVM 12-word phrases and .cloakvault v1 exports.">
        {createdSeed && <div className="space-y-3 text-[12.5px]"><p className="rounded-[7px] bg-subtle border border-hairline p-3 font-mono-cloak break-words">{createdSeed.mnemonic24}</p><p className="text-sec tabular-nums">Birthday height: {formatInt(createdSeed.birthdayHeight)} · use_qsk: {String(createdSeed.useQsk)}</p><div className="flex justify-end"><button type="button" className="cloak-btn-primary" onClick={() => { setModal(null); setCreatedSeed(null); }}>I wrote down all 24 words</button></div></div>}
      </Modal>
      <Modal open={modal === "restore"} onClose={() => { if (!op.isBusy("restore")) closeModal(); }} title="Restore 24-word Zcash Wallet" subtitle="12-word EVM Private Funds phrases are never valid for Zcash.">
        <div className="space-y-3">
          <TechnicalErrorBanner error={op.error} />
          {([["phrase", "24-word BIP-39 Zcash seed", "password", " font-mono-cloak"], ["birthday", "Birthday height (optional)", "text", ""], ["bip39Pass", "BIP-39 passphrase (unsupported in v1 — leave blank)", "password", ""]] as const).map(([k, lbl, t, cls]) => <FormRow key={k} label={lbl}><input type={t} value={restoreForm[k]} onChange={(e) => setRestoreForm((p) => ({ ...p, [k]: e.target.value }))} className={`cloak-input w-full${cls}`} /></FormRow>)}
          <ConfirmActionBar confirmLabel="Restore Zcash Wallet" busy={op.isBusy("restore")} onCancel={() => { if (!op.isBusy("restore")) closeModal(); }} onConfirm={() => runStatus("restore", () => { const b = restoreForm.birthday.trim() ? Number(restoreForm.birthday.trim()) : undefined; return zcashRpc<ZcashStatusDto>("restore", { mnemonic24: restoreForm.phrase, birthdayHeight: Number.isFinite(b) ? b : undefined, bip39Passphrase: restoreForm.bip39Pass || undefined, unlockPassphrase: unlockPass || undefined }); }, () => { setRestoreForm({ phrase: "", birthday: "", bip39Pass: "" }); closeModal(); onAnnounce("Zcash wallet restored"); })} />
        </div>
      </Modal>
      <Modal open={modal === "send"} onClose={() => { if (!sending && !preparing) { closeModal(); setReview(null); } }} title={review ? "Review Exact Zcash Send" : "Send Zcash (ZEC)"}>
        <div className="space-y-3 text-[12.5px]">
          <TechnicalErrorBanner error={op.error} />
          {review ? <>
            <p><strong className="text-ink">Recipient:</strong> <code className="font-mono-cloak break-all">{review.recipient}</code></p>
            <p><strong className="text-ink">Pool / Privacy:</strong> {review.poolEffect}</p>
            <p className="tabular-nums"><strong className="text-ink">Amount:</strong> {formatZatoshis(review.amountZatoshis)} · <strong className="text-ink">Fee:</strong> {formatZatoshis(review.feeZatoshis)} · <strong className="text-ink">Total:</strong> {formatZatoshis(review.totalZatoshis)}</p>
            <p className="text-sec tabular-nums">Expiry height: {formatInt(review.expiryHeight)} (~{plural(review.expectedConfirmations, "confirmation", "confirmations")})</p>
            {review.memo && <p className="font-mono-cloak rounded bg-subtle p-2 whitespace-pre-wrap [overflow-wrap:anywhere]">Memo: {review.memo}</p>}
            <ConfirmActionBar confirmLabel="Approve & Broadcast" busyLabel="Proving & Broadcasting…" busy={sending} onCancel={() => { if (!sending) { setReview(null); closeModal(); } }} onConfirm={() => runKey("send", async () => { await zcashRpc("authorizeAndSend", { reviewId: review.reviewId }); setReview(null); closeModal(); const seq = ++statusSeqRef.current; const next = await zcashRpc<ZcashStatusDto>("status"); if (statusSeqRef.current === seq) setStatus(next); onAnnounce("Zcash shielded transaction submitted"); })} />
          </> : <>
            {([["recipient", "Shielded Unified Address or ZIP-321 URI", " font-mono-cloak"], ["amountZec", "Amount (ZEC, up to 8 decimals)", ""], ["memo", "Shielded memo (optional)", ""]] as const).map(([k, lbl, cls]) => <FormRow key={k} label={lbl}><input type="text" value={sendForm[k]} onChange={(e) => setSendForm((p) => ({ ...p, [k]: e.target.value }))} className={`cloak-input w-full${cls}`} /></FormRow>)}
            <ConfirmActionBar confirmLabel="Review Send" busy={preparing} onCancel={() => { if (!preparing) closeModal(); }} onConfirm={() => runKey("prepare", async () => setReview(await zcashRpc<ZcashPreparedPaymentDto>("preparePayment", sendForm)))} />
          </>}
        </div>
      </Modal>
      <Modal open={modal === "endpoint"} onClose={() => { if (!op.isBusy("endpoint")) closeModal(); }} title="Zcash lightwalletd / Zaino Server" subtitle="Supports :443, :9067, or validated custom TLS port ≥1024 (single-endpoint isolation).">
        <div className="space-y-3"><TechnicalErrorBanner error={op.error} /><FormRow label="host:port (blank = default)"><input type="text" value={endpointDraft} onChange={(e) => setEndpointDraft(e.target.value)} className="cloak-input font-mono-cloak w-full" /></FormRow><ConfirmActionBar confirmLabel="Save Server" busy={op.isBusy("endpoint")} onCancel={() => { if (!op.isBusy("endpoint")) closeModal(); }} onConfirm={() => runStatus("endpoint", () => zcashRpc<ZcashStatusDto>("setEndpoint", { endpoint: endpointDraft }), () => closeModal())} /></div>
      </Modal>
      <Modal open={modal === "forget"} onClose={() => { if (!op.isBusy("forget")) closeModal(); }} title="Forget Zcash Wallet?" maxWidth="max-w-md">
        <div className="space-y-4 text-[13px]"><TechnicalErrorBanner error={op.error} /><p className="text-sec">Removes the local Zcash SQLCipher database and sealed seed/DB key for {status.network}. EVM wallets are unaffected.</p><div className="flex justify-end gap-2"><button type="button" disabled={op.isBusy("forget")} className="cloak-btn-secondary" onClick={closeModal}>Cancel</button><HoldToConfirmButton disabled={txLocked} className="cloak-btn-danger" onConfirm={() => runStatus("forget", () => zcashRpc<ZcashStatusDto>("forget"), () => { closeModal(); setRevealedSeed(null); clearSensitiveClipboard(); })} holdingLabel="Keep holding…">Hold to Forget Zcash</HoldToConfirmButton></div></div>
      </Modal>
    </div>
  );
}
export default ZcashWalletView;
