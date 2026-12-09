import { useCallback, useEffect, useState } from "react";
import { AlertTriangle, Copy, Eye, KeyRound, Lock, RefreshCw, Send, Shield, ShieldAlert, Trash2 } from "lucide-react";
import { HoldToConfirmButton, Modal, StatusPill } from "../components/Controls";
import { AlertBanner, ConfirmActionBar, FormRow, SectionCard, SubtlePanel, TechnicalErrorBanner } from "../components/primitives";
import { rpc } from "../lib/rpc";
import { errText } from "../lib/format";
import type { CloakPlatform } from "../lib/platform";
import type { TransportMode } from "../types/shieldedWallet";

interface ZcashSecretBackingDto { backing: string; label: string; description: string; isOsManaged: boolean; requiresPassphrase: boolean }
interface ZcashBalancesDto { totalZatoshis: number; availableZatoshis: number; pendingZatoshis: number; lockedZatoshis: number; syncedHeight: number; chainTipHeight: number }
interface ZcashHistoryItemDto { id: string; txid: string; direction: string; status: string; amountZatoshis: number; feeZatoshis?: number; height?: number; memoUntrusted?: string }
interface ZcashPreparedPaymentDto { reviewId: string; recipient: string; poolEffect: string; amountZatoshis: number; feeZatoshis: number; totalZatoshis: number; expiryHeight: number; expectedConfirmations: number; memo?: string }
interface ZcashStatusDto {
  network: "testnet" | "mainnet"; mainnetEnabled: boolean; hasWallet: boolean; isOpen: boolean; state: string;
  transportMode: TransportMode; zcashAllowDirectWithoutTor: boolean; endpoint: string; secretBacking: ZcashSecretBackingDto;
  sidecarPresent: boolean; sidecarVerified: boolean; sidecarMessage: string | null;
  opened: { unifiedAddress?: string } | null; balances: ZcashBalancesDto | null;
  receiveAddress: { unifiedAddress: string; shieldedOnly: boolean } | null; history: ZcashHistoryItemDto[]; pendingTxids: string[];
}

const zcashRpc = <T,>(op: string, payload?: unknown): Promise<T> => rpc("zcash_wallet_call", payload === undefined ? { op } : { op, payload });
export function formatZatoshis(zats: number | undefined | null): string {
  const n = Math.max(0, Math.trunc(zats ?? 0)), frac = String(n % 100_000_000).padStart(8, "0").replace(/0+$/, "");
  return `${Math.floor(n / 100_000_000)}.${frac.length < 2 ? frac.padEnd(2, "0") : frac} ZEC`;
}

export function ZcashWalletView({ platform: _p, onOpenPrivateCloud, onOpenGeneral, onAnnounce }: {
  platform: CloakPlatform; onOpenPrivateCloud: () => void; onOpenGeneral: () => void; onAnnounce: (msg: string) => void;
}) {
  const [status, setStatus] = useState<ZcashStatusDto | null>(null);
  const [error, setError] = useState<string | null>(null), [busy, setBusy] = useState(false), [unlockPass, setUnlockPass] = useState("");
  const [modal, setModal] = useState<null | "create" | "restore" | "send" | "endpoint" | "forget">(null);
  const [createdSeed, setCreatedSeed] = useState<{ mnemonic24: string; birthdayHeight: number; useQsk: boolean } | null>(null);
  const [restoreForm, setRestoreForm] = useState({ phrase: "", birthday: "", bip39Pass: "" });
  const [sendForm, setSendForm] = useState({ recipient: "", amountZec: "", memo: "" });
  const [review, setReview] = useState<ZcashPreparedPaymentDto | null>(null), [endpointDraft, setEndpointDraft] = useState(""), [revealedSeed, setRevealedSeed] = useState<string | null>(null);

  const refresh = useCallback(async () => { try { setError(null); setStatus(await zcashRpc<ZcashStatusDto>("status")); } catch (e) { setError(errText(e)); } }, []);
  useEffect(() => { void refresh(); }, [refresh]);
  const run = async (fn: () => Promise<void>) => { setBusy(true); setError(null); try { await fn(); } catch (e) { setError(errText(e)); } finally { setBusy(false); } };

  if (!status) return <div className="py-8 text-[13px] text-sec">Loading Zcash Private Funds…</div>;
  const onlineAllowed = status.transportMode === "tor" || status.transportMode === "directDegraded", ua = status.receiveAddress?.unifiedAddress ?? status.opened?.unifiedAddress ?? null;
  const tBadge = status.transportMode === "tor" ? { tone: "green" as const, label: "Tor" } : status.transportMode === "offline" ? { tone: "neutral" as const, label: "Offline · Local Only" } : status.transportMode === "directDegraded" ? { tone: "amber" as const, label: "Direct · Opt-in" } : { tone: "red" as const, label: "Tor required" };

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-hairline bg-subtle px-4 py-3">
        <div className="flex flex-wrap items-center gap-2">
          <StatusPill tone="amber">Zcash Testnet Beta</StatusPill><StatusPill tone={tBadge.tone}>{tBadge.label}</StatusPill>
          <StatusPill tone={status.secretBacking.isOsManaged ? "green" : "amber"} icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>{status.secretBacking.label}</StatusPill>
        </div>
        <div className="flex items-center gap-2">
          <button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => { setEndpointDraft(status.endpoint); setModal("endpoint"); }}>Server: {status.endpoint}</button>
          {status.isOpen && <button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => void run(async () => setStatus(await zcashRpc("lock")))}>Lock</button>}
        </div>
      </div>
      <SubtlePanel className="text-[12px] text-sec space-y-1">
        <p><strong className="text-ink">Strict Custody Isolation:</strong> Zcash uses an independent 24-word ZIP-32 seed and separate 32-byte SQLCipher DB key. Existing 12-word EVM phrases and <code>.cloakvault</code> v1 exports do not cover Zcash. Mainnet remains locked until Phase 4 audit completes.</p>
        <p>{status.secretBacking.description}</p>
      </SubtlePanel>
      {status.transportMode === "torRequiredUnavailable" && <AlertBanner tone="err" role="alert" icon={<AlertTriangle aria-hidden="true" className="h-4 w-4" />} title="Tor is required by default for Zcash" actions={<button type="button" className="cloak-btn-secondary" onClick={onOpenPrivateCloud}>Open Cloud &amp; Credits</button>}><p className="text-sec">Cloak never silently degrades Zcash into Direct mode when Tor is stopped. Start Tor first, or explicitly opt into Direct mode below.</p></AlertBanner>}
      {status.transportMode === "offline" && <AlertBanner tone="neutral" icon={<Lock aria-hidden="true" className="h-4 w-4" />} title="Offline (Local Only)" actions={<button type="button" className="cloak-btn-secondary" onClick={onOpenGeneral}>Allowed connections…</button>}><p className="text-sec">Network access is hard-blocked. Saved Zcash SQLCipher state stays readable locally.</p></AlertBanner>}
      {!status.sidecarVerified && status.sidecarMessage && <AlertBanner tone="warn" role="alert" icon={<ShieldAlert aria-hidden="true" className="h-4 w-4" />} title="cloak-zcash-wallet not staged or SHA-256 unverified"><p className="text-sec">{status.sidecarMessage}</p></AlertBanner>}
      {status.pendingTxids.length > 0 && <AlertBanner tone="warn" role="alert" title="Post-Broadcast Reconciliation Required" actions={<button type="button" className="cloak-btn-primary" disabled={!onlineAllowed || busy} onClick={() => void run(async () => { await zcashRpc("reconcile"); await refresh(); onAnnounce("Zcash reconciliation completed"); })}>Reconcile ({status.pendingTxids.length})</button>}><p className="text-sec">Signed transaction(s) persisted locally before broadcast confirmation completed. Reconcile before retrying.</p></AlertBanner>}
      <TechnicalErrorBanner error={error} />
      {status.secretBacking.requiresPassphrase && (
        <SectionCard title="Explicit Zcash Unlock Passphrase (Linux)" subtitle="Freedesktop Secret Service is unavailable. Cloak refuses silent LocalKeyFile fallback and requires an explicit passphrase (≥12 chars)." className="p-4">
          <input type="password" value={unlockPass} onChange={(e) => setUnlockPass(e.target.value)} placeholder="Enter unlock passphrase (≥12 characters)" className="cloak-input w-full" />
        </SectionCard>
      )}
      {!status.hasWallet ? (
        <section className="cloak-card p-7 text-center space-y-4">
          <div className="mx-auto inline-flex h-11 w-11 items-center justify-center rounded-[12px] bg-subtle border border-hairline"><Shield aria-hidden="true" className="h-5 w-5" /></div>
          <div className="mx-auto max-w-md space-y-1"><h2 className="text-[16px] font-semibold">Shielded Zcash (ZEC) Wallet</h2><p className="text-[12.5px] text-sec">Independent 24-word ZIP-32 custody, SQLCipher DB encryption, and Tor-first lightwalletd/Zaino routing.</p></div>
          <div className="flex flex-wrap justify-center gap-2">
            <button type="button" className="cloak-btn-primary" disabled={busy || !status.sidecarVerified} onClick={() => void run(async () => { const res = await zcashRpc<{ mnemonic24: string; birthdayHeight: number; useQsk: boolean; status: ZcashStatusDto }>("create", { unlockPassphrase: unlockPass || undefined }); setCreatedSeed({ mnemonic24: res.mnemonic24, birthdayHeight: res.birthdayHeight, useQsk: res.useQsk }); setStatus(res.status); setModal("create"); })}>Create 24-word Wallet</button>
            <button type="button" className="cloak-btn-secondary" disabled={busy || !status.sidecarVerified} onClick={() => setModal("restore")}>Restore 24-word Seed</button>
          </div>
        </section>
      ) : !status.isOpen ? (
        <SectionCard title="Zcash Wallet Locked" subtitle="Unlock the local SQLCipher vault to view shielded balances, receive address, and history." className="p-5">
          <button type="button" className="cloak-btn-primary" disabled={busy || !status.sidecarVerified} onClick={() => void run(async () => setStatus(await zcashRpc("unlock", { unlockPassphrase: unlockPass || undefined })))}>Unlock Zcash Wallet</button>
        </SectionCard>
      ) : (
        <>
          <SectionCard title="Shielded Balance (Integer Zatoshis)" subtitle={status.balances ? `Synced height ${status.balances.syncedHeight.toLocaleString()} / ${status.balances.chainTipHeight.toLocaleString()}` : "Ready to sync"} className="p-5 space-y-3"
            actions={<div className="flex gap-2"><button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!onlineAllowed || busy} onClick={() => setModal("send")}><Send aria-hidden="true" className="h-3.5 w-3.5" /><span>Send ZEC</span></button><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!onlineAllowed || busy} onClick={() => void run(async () => setStatus(await zcashRpc("sync")))}><RefreshCw aria-hidden="true" className="h-3.5 w-3.5" /><span>Sync</span></button></div>}>
            <p className="text-[24px] font-semibold tabular-nums">{formatZatoshis(status.balances?.availableZatoshis)}</p>
            <div className="flex flex-wrap gap-4 text-[12px] tabular-nums text-sec"><span>Total: {formatZatoshis(status.balances?.totalZatoshis)}</span><span>Pending: {formatZatoshis(status.balances?.pendingZatoshis)}</span><span>Locked: {formatZatoshis(status.balances?.lockedZatoshis)}</span></div>
          </SectionCard>
          {ua && (
            <SectionCard title="Shielded-Only Unified Address" subtitle="Never includes a transparent receiver." className="p-4">
              <div className="flex items-center justify-between gap-3 rounded-[7px] bg-subtle border border-hairline px-3 py-2">
                <code className="font-mono-cloak text-[12px] break-all">{ua}</code>
                <button type="button" className="cloak-btn-secondary shrink-0 inline-flex items-center gap-1" onClick={() => void run(async () => { const s = await zcashRpc<number>("copySecret", { text: ua, sensitive: false }); onAnnounce(`Unified address copied (clears in ${s}s)`); })}><Copy aria-hidden="true" className="h-3.5 w-3.5" /><span>Copy</span></button>
              </div>
            </SectionCard>
          )}
          <SectionCard title="History & Untrusted Memos" subtitle="Memos render strictly as inert plain text and are never forwarded to Chat or MCP." className="p-5 space-y-3">
            {status.history.length === 0 ? <p className="text-[12.5px] text-sec">No Zcash shielded transactions synced yet.</p> : (
              <ul className="divide-y divide-hairline">
                {status.history.map((item) => (
                  <li key={item.id} className="py-2.5 space-y-1">
                    <div className="flex items-center justify-between gap-2 text-[13px]"><div className="flex items-center gap-2"><strong className="capitalize">{item.direction}</strong><StatusPill tone={item.status === "confirmed" ? "green" : "amber"}>{item.status}</StatusPill></div><span className="font-semibold tabular-nums">{formatZatoshis(item.amountZatoshis)}</span></div>
                    <p className="font-mono-cloak text-[11px] text-sec break-all">{item.txid}</p>
                    {item.memoUntrusted && <p className="rounded bg-subtle border border-hairline px-2.5 py-1.5 font-mono-cloak text-[11.5px] text-ink whitespace-pre-wrap break-words"><span className="block text-[10px] text-sec">Untrusted memo (plain text):</span>{item.memoUntrusted}</p>}
                  </li>
                ))}
              </ul>
            )}
          </SectionCard>
          <SectionCard title="Transport & Recovery" className="p-4 space-y-3"
            actions={<div className="flex gap-2"><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => void run(async () => { setRevealedSeed((await zcashRpc<{ mnemonic24: string }>("revealSeed", { unlockPassphrase: unlockPass || undefined })).mnemonic24); })}><Eye aria-hidden="true" className="h-3.5 w-3.5" /><span>Reveal 24-word Seed</span></button><button type="button" className="cloak-btn-danger inline-flex items-center gap-1" onClick={() => setModal("forget")}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /><span>Forget</span></button></div>}>
            <label className="inline-flex items-center gap-2 text-[12.5px] cursor-pointer"><input type="checkbox" checked={status.zcashAllowDirectWithoutTor} onChange={(e) => void run(async () => setStatus(await zcashRpc("setTransportPolicy", { zcashAllowDirectWithoutTor: e.target.checked })))} /><span>Explicitly allow Direct clearnet in Private Cloud (off by default; ignored in Local Only / Anon Only)</span></label>
            {revealedSeed && <div className="rounded-[7px] bg-subtle border border-hairline p-3 space-y-2"><p className="font-mono-cloak text-[12px] break-words">{revealedSeed}</p><div className="flex gap-2"><button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => void run(async () => { const s = await zcashRpc<number>("copySecret", { text: revealedSeed, sensitive: true }); onAnnounce(`Zcash seed copied (auto-clears in ${s}s)`); })}>Copy (clears in 30s)</button><button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => setRevealedSeed(null)}>Hide</button></div></div>}
          </SectionCard>
        </>
      )}
      <Modal open={modal === "create" && createdSeed !== null} onClose={() => { setModal(null); setCreatedSeed(null); }} title="Back up your 24-word Zcash seed" subtitle="Separate from EVM 12-word phrases and .cloakvault v1 exports.">
        {createdSeed && <div className="space-y-3 text-[12.5px]"><p className="rounded-[7px] bg-subtle border border-hairline p-3 font-mono-cloak break-words">{createdSeed.mnemonic24}</p><p className="text-sec">Birthday height: {createdSeed.birthdayHeight} · use_qsk: {String(createdSeed.useQsk)}</p><div className="flex justify-end"><button type="button" className="cloak-btn-primary" onClick={() => { setModal(null); setCreatedSeed(null); }}>I wrote down all 24 words</button></div></div>}
      </Modal>
      <Modal open={modal === "restore"} onClose={() => setModal(null)} title="Restore 24-word Zcash Wallet" subtitle="12-word EVM Private Funds phrases are never valid for Zcash.">
        <div className="space-y-3">
          <FormRow label="24-word BIP-39 Zcash seed"><input type="password" value={restoreForm.phrase} onChange={(e) => setRestoreForm((p) => ({ ...p, phrase: e.target.value }))} className="cloak-input font-mono-cloak w-full" /></FormRow>
          <FormRow label="Birthday height (optional)"><input type="text" value={restoreForm.birthday} onChange={(e) => setRestoreForm((p) => ({ ...p, birthday: e.target.value }))} className="cloak-input w-full" /></FormRow>
          <FormRow label="BIP-39 passphrase (unsupported in v1 — leave blank)"><input type="password" value={restoreForm.bip39Pass} onChange={(e) => setRestoreForm((p) => ({ ...p, bip39Pass: e.target.value }))} className="cloak-input w-full" /></FormRow>
          <ConfirmActionBar confirmLabel="Restore Zcash Wallet" busy={busy} onCancel={() => setModal(null)} onConfirm={() => void run(async () => { const b = restoreForm.birthday.trim() ? Number(restoreForm.birthday.trim()) : undefined; setStatus(await zcashRpc("restore", { mnemonic24: restoreForm.phrase, birthdayHeight: Number.isFinite(b) ? b : undefined, bip39Passphrase: restoreForm.bip39Pass || undefined, unlockPassphrase: unlockPass || undefined })); setRestoreForm({ phrase: "", birthday: "", bip39Pass: "" }); setModal(null); onAnnounce("Zcash wallet restored"); })} />
        </div>
      </Modal>
      <Modal open={modal === "send"} onClose={() => { setModal(null); setReview(null); }} title={review ? "Review Exact Zcash Send" : "Send Zcash (ZEC)"}>
        {review ? (
          <div className="space-y-3 text-[12.5px]">
            <p><strong className="text-ink">Recipient:</strong> <code className="font-mono-cloak break-all">{review.recipient}</code></p>
            <p><strong className="text-ink">Pool / Privacy:</strong> {review.poolEffect}</p>
            <p className="tabular-nums"><strong className="text-ink">Amount:</strong> {formatZatoshis(review.amountZatoshis)} · <strong className="text-ink">Fee:</strong> {formatZatoshis(review.feeZatoshis)} · <strong className="text-ink">Total:</strong> {formatZatoshis(review.totalZatoshis)}</p>
            <p className="text-sec">Expiry height: {review.expiryHeight} (~{review.expectedConfirmations} confirmations)</p>
            {review.memo && <p className="font-mono-cloak rounded bg-subtle p-2">Memo: {review.memo}</p>}
            <ConfirmActionBar confirmLabel="Approve & Broadcast" busyLabel="Proving & Broadcasting…" busy={busy} onCancel={() => { setReview(null); setModal(null); }} onConfirm={() => void run(async () => { await zcashRpc("authorizeAndSend", { reviewId: review.reviewId }); setReview(null); setModal(null); await refresh(); onAnnounce("Zcash shielded transaction submitted"); })} />
          </div>
        ) : (
          <div className="space-y-3">
            <FormRow label="Shielded Unified Address or ZIP-321 URI"><input type="text" value={sendForm.recipient} onChange={(e) => setSendForm((p) => ({ ...p, recipient: e.target.value }))} className="cloak-input font-mono-cloak w-full" /></FormRow>
            <FormRow label="Amount (ZEC, up to 8 decimals)"><input type="text" value={sendForm.amountZec} onChange={(e) => setSendForm((p) => ({ ...p, amountZec: e.target.value }))} className="cloak-input w-full" /></FormRow>
            <FormRow label="Shielded memo (optional)"><input type="text" value={sendForm.memo} onChange={(e) => setSendForm((p) => ({ ...p, memo: e.target.value }))} className="cloak-input w-full" /></FormRow>
            <ConfirmActionBar confirmLabel="Review Send" busy={busy} onCancel={() => setModal(null)} onConfirm={() => void run(async () => setReview(await zcashRpc<ZcashPreparedPaymentDto>("preparePayment", sendForm)))} />
          </div>
        )}
      </Modal>
      <Modal open={modal === "endpoint"} onClose={() => setModal(null)} title="Zcash lightwalletd / Zaino Server" subtitle="Supports :443, :9067, or validated custom TLS port ≥1024 (single-endpoint isolation).">
        <div className="space-y-3">
          <FormRow label="host:port (blank = default)"><input type="text" value={endpointDraft} onChange={(e) => setEndpointDraft(e.target.value)} className="cloak-input font-mono-cloak w-full" /></FormRow>
          <ConfirmActionBar confirmLabel="Save Server" busy={busy} onCancel={() => setModal(null)} onConfirm={() => void run(async () => { setStatus(await zcashRpc("setEndpoint", { endpoint: endpointDraft })); setModal(null); })} />
        </div>
      </Modal>
      <Modal open={modal === "forget"} onClose={() => setModal(null)} title="Forget Zcash Wallet?" maxWidth="max-w-md">
        <div className="space-y-4 text-[13px]"><p className="text-sec">Removes the local Zcash SQLCipher database and sealed seed/DB key for {status.network}. EVM wallets are unaffected.</p><div className="flex justify-end gap-2"><button type="button" className="cloak-btn-secondary" onClick={() => setModal(null)}>Cancel</button><HoldToConfirmButton className="cloak-btn-danger" onConfirm={() => void run(async () => { setStatus(await zcashRpc("forget")); setModal(null); setRevealedSeed(null); })} holdingLabel="Keep holding…">Hold to Forget Zcash</HoldToConfirmButton></div></div>
      </Modal>
    </div>
  );
}
export default ZcashWalletView;
