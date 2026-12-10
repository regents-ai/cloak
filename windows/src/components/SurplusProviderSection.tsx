import { useEffect, useRef, useState, type ReactNode } from "react";
import { KeyRound, Play, QrCode, RefreshCw, ShieldCheck, Sparkles, Wallet } from "lucide-react";
import {
  formatMicroUsd, parseUsdToMicro, type AppStateSnapshot, type ProviderCredentialsStatusDto,
  type SurplusPermit2Status, type SurplusPrivacyLevel, type SurplusProviderCatalog,
  type SurplusRouteObjective, type SurplusRouteProbeResult, type VaultWalletDto,
} from "../types/cloak";
import { cloakIpc, SURPLUS_DEFAULT_MODEL } from "../lib/ipc";
import { useAsyncAction, useKeyedAsync } from "../lib/hooks";
import { Disclosure, SegmentedControl, StatusPill } from "./Controls";
import { AlertBanner, CopyButton, FormRow, SectionCard, SubtlePanel, ToggleRow } from "./primitives";

/** Shared encrypted provider API key form used across NEAR AI, Venice, and Surplus. */
export function ProviderApiKeyForm({ id, label, hasKey, placeholder, onSave, onClear, extra }: {
  id: string; label: ReactNode; hasKey: boolean; placeholder?: string; onSave: (key: string) => Promise<void>; onClear: () => Promise<void>; extra?: ReactNode;
}) {
  const [draft, setDraft] = useState("");
  const act = useAsyncAction(async (next: string | null) => { if (next === null) await onClear(); else { await onSave(next); setDraft(""); } });
  return (
    <form onSubmit={(e) => { e.preventDefault(); if (draft.trim() && !act.busy) void act.run(draft.trim()); }} className="space-y-2">
      <label htmlFor={id} className="text-[12.5px] font-medium block cursor-pointer">{label}</label>
      <div className="flex flex-wrap gap-2">
        <input id={id} type="password" autoComplete="off" value={draft} onChange={(e) => setDraft(e.target.value)} placeholder={hasKey ? "Saved encrypted. Paste a new key to replace it" : (placeholder ?? "Paste key. Saved encrypted and never shown again")} className="cloak-input min-w-0 w-full sm:w-auto sm:flex-1 sm:min-w-[220px]" />
        <button type="submit" disabled={act.busy || !draft.trim()} className="cloak-btn-primary">{act.busy ? "Saving…" : "Save key"}</button>
        {hasKey && <button type="button" disabled={act.busy} onClick={() => void act.run(null)} className="cloak-btn-secondary">Clear key</button>}
        {extra}
      </div>
      {act.error && <p role="alert" className="text-[12px] text-err">{act.error}</p>}
    </form>
  );
}

const InlineField = ({ label, btn, onApply, children }: { label: string; btn: string; onApply: () => void; children: ReactNode }) => (
  <FormRow label={label}><div className="flex gap-1.5">{children}<button type="button" className="cloak-btn-secondary shrink-0" onClick={onApply}>{btn}</button></div></FormRow>
);
const PRIVACY_LEVELS: Array<{ value: SurplusPrivacyLevel; label: string }> = [{ value: "none", label: "Default" }, { value: "seller_private", label: "Seller Private" }, { value: "zero_retention", label: "Zero Retention" }, { value: "confidential", label: "Confidential" }];
const ROUTE_OBJECTIVES: Array<{ value: SurplusRouteObjective; label: string }> = [{ value: "price", label: "Cheapest" }, { value: "latency", label: "Fastest" }, { value: "reliability", label: "Reliable" }, { value: "cache", label: "Cache" }];

export function SurplusProviderSection({
  state, creds, surplusWallet, canReachCloud, onStateUpdated, onCredentialsUpdated, onCreateSurplusWallet, onShowWalletQr, onRevealWalletKey, onAnnounce,
}: {
  state: AppStateSnapshot; creds: ProviderCredentialsStatusDto | null; surplusWallet: VaultWalletDto | null; canReachCloud: boolean;
  onStateUpdated: (next: AppStateSnapshot) => void; onCredentialsUpdated: (next: ProviderCredentialsStatusDto) => void;
  onCreateSurplusWallet: () => void; onShowWalletQr: (wallet: VaultWalletDto) => void; onRevealWalletKey: (wallet: VaultWalletDto) => void; onAnnounce: (msg: string) => void;
}) {
  const [drafts, setDrafts] = useState({ cap: ((state.surplusMaxTurnMicroUSD ?? 250_000) / 1_000_000).toFixed(2), disc: state.surplusMinDiscountPct != null ? String(state.surplusMinDiscountPct) : "", pin: state.surplusProviderPin ?? "" });
  const dirtyRef = useRef(new Set<"cap" | "disc" | "pin">());
  const [providers, setProviders] = useState<SurplusProviderCatalog | null>(null), [permit2, setPermit2] = useState<SurplusPermit2Status | null>(null);
  const [probeResult, setProbeResult] = useState<SurplusRouteProbeResult | null>(null), [showRouting, setShowRouting] = useState(false);
  const act = useKeyedAsync();

  useEffect(() => {
    const incoming = { cap: ((state.surplusMaxTurnMicroUSD ?? 250_000) / 1_000_000).toFixed(2), disc: state.surplusMinDiscountPct != null ? String(state.surplusMinDiscountPct) : "", pin: state.surplusProviderPin ?? "" };
    setDrafts((cur) => {
      const next = { ...cur }; let changed = false;
      for (const k of ["cap", "disc", "pin"] as const) if (!dirtyRef.current.has(k) && cur[k] !== incoming[k]) { next[k] = incoming[k]; changed = true; }
      return changed ? next : cur;
    });
  }, [state.surplusMaxTurnMicroUSD, state.surplusMinDiscountPct, state.surplusProviderPin]);
  const patchSettings = (patch: Partial<import("../types/cloak").AppSettingsPatch>, msg?: string) => void act.run("settings", async () => { onStateUpdated(await cloakIpc.updateSettings(patch)); if (msg) onAnnounce(msg); });
  const saveKey = async (key: string | null) => { const n = await cloakIpc.setSurplusApiKey(key); onCredentialsUpdated(n); onAnnounce(n.hasSurplusKey ? "Saved Surplus API key." : "Cleared Surplus API key."); };
  const runPermit2 = (approve: boolean) => void act.run("permit2", async () => { const tx = approve ? await cloakIpc.surplusPermit2Approve(50_000_000) : null; setPermit2(await cloakIpc.surplusPermit2Status()); onAnnounce(tx ? `Approved Permit2 upto allowance (${tx.slice(0, 12)}…).` : "Checked Surplus Permit2 allowance."); });
  const hasKey = creds?.hasSurplusKey ?? false, uncertain = state.surplusUncertainPayment ?? null;

  return (
    <SectionCard headingId="surplus-provider-heading" title="Surplus Intelligence" icon={<Sparkles aria-hidden="true" className="h-4 w-4 text-info" />} className="p-5 space-y-4"
      badge={<StatusPill tone={hasKey || surplusWallet ? "green" : "neutral"}>{surplusWallet ? "Isolated Base Wallet" : hasKey ? "API Key Saved" : "Not configured"}</StatusPill>}
      subtitle="Access discounted zero-retention inference across 500+ models via Base USDC x402 or an optional Surplus API key. Uses a strictly isolated Base wallet separate from Venice."
      actions={<button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!canReachCloud || act.isBusy("probe") || Boolean(uncertain)} onClick={() => void act.run("probe", async () => { setProbeResult(null); const r = await cloakIpc.probeSurplusRoute(state.chatModels.surplus || SURPLUS_DEFAULT_MODEL); setProbeResult(r); onAnnounce(r.summary); })}><Play aria-hidden="true" className="h-3.5 w-3.5" />{act.isBusy("probe") ? "Testing route…" : "Test Route ($0.05 cap)"}</button>}>
      {uncertain && (
        <AlertBanner tone="warn" role="alert" title="Surplus payment status uncertain" actions={<button type="button" className="cloak-btn-secondary shrink-0" onClick={() => patchSettings({ clearSurplusUncertainPayment: true }, "Cleared Surplus uncertain payment guard.")}>Clear alert</button>}>
          <p className="text-sec">A signed x402 payment up to {formatMicroUsd(uncertain.amountMicroUsd)} did not confirm cleanly. Check your Surplus Base USDC balance before clearing to prevent accidental double spend.</p>
        </AlertBanner>
      )}

      <SubtlePanel className="rounded-[10px] p-3.5 space-y-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2"><Wallet aria-hidden="true" className="h-4 w-4 shrink-0 text-sec" /><span className="text-[13px] font-medium">Surplus Base USDC Wallet</span><span className="text-[11px] text-muted">(Isolated from Venice Base wallet)</span></div>
          {!surplusWallet ? <button type="button" className="cloak-btn-primary" onClick={onCreateSurplusWallet}>Create Surplus Wallet</button> : (
            <div className="flex flex-wrap items-center gap-1.5">
              <CopyButton value={surplusWallet.address} label="Copy" ariaLabel="Copy Surplus Base wallet address" onAnnounce={onAnnounce} announceMsg="Copied Surplus wallet address." />
              <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => onShowWalletQr(surplusWallet)}><QrCode aria-hidden="true" className="h-3 w-3" />QR</button>
              <button type="button" className="cloak-btn-secondary" onClick={() => onRevealWalletKey(surplusWallet)}>Export Key…</button>
            </div>
          )}
        </div>
        {surplusWallet && <p className="font-mono-cloak text-[11.5px] break-all select-text text-sec">{surplusWallet.address}</p>}
      </SubtlePanel>

      <ProviderApiKeyForm id="surplus-api-key-input" hasKey={hasKey} placeholder="si_live_… (optional when using Base USDC x402)"
        label={<span className="inline-flex items-center gap-1.5 text-sec"><KeyRound aria-hidden="true" className="h-3.5 w-3.5" />Optional Surplus API key {hasKey ? "(saved)" : ""}</span>}
        onSave={saveKey} onClear={() => saveKey(null)} />

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <SubtlePanel className="rounded-[9px]"><ToggleRow title="Require Zero Data Retention" description={<>Routes via <code className="font-mono-cloak">/zdr/v1/chat/completions</code> + <code className="font-mono-cloak">x-si-require: data.zdr</code>.</>} checked={state.surplusRequireZdr ?? true} onChange={(v) => patchSettings({ surplusRequireZdr: v }, v ? "Surplus ZDR required." : "Surplus ZDR relaxed.")} /></SubtlePanel>
        <SubtlePanel className="rounded-[9px]"><ToggleRow title="Trusted providers only" description="Prefer verified upstream partners in the Surplus marketplace." checked={state.surplusTrustedOnly ?? true} onChange={(v) => patchSettings({ surplusTrustedOnly: v })} /></SubtlePanel>
      </div>

      <Disclosure title="Routing policy, per-turn cap & Permit2 exact billing" open={showRouting} onToggle={() => { const n = !showRouting; setShowRouting(n); if (n && !providers && canReachCloud) void act.run("providers", async () => { setProviders(await cloakIpc.listSurplusProviders()); }); }}>
        <div className="space-y-3.5 pt-2">
          <FormRow label="Minimum privacy tier"><SegmentedControl ariaLabel="Surplus minimum privacy tier" value={state.surplusPrivacyLevel ?? "zero_retention"} options={PRIVACY_LEVELS} onChange={(v) => patchSettings({ surplusPrivacyLevel: v })} /></FormRow>
          <FormRow label="Route objective"><SegmentedControl ariaLabel="Surplus route objective" value={state.surplusRouteObjective ?? "price"} options={ROUTE_OBJECTIVES} onChange={(v) => patchSettings({ surplusRouteObjective: v })} /></FormRow>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <InlineField label="Per-turn cap (USD)" btn="Save" onApply={() => { const m = parseUsdToMicro(drafts.cap); if (!m || m <= 0) return act.setError("Enter a positive USD amount (e.g. 0.25)."); dirtyRef.current.delete("cap"); patchSettings({ surplusMaxTurnMicroUSD: m }, `Updated Surplus per-turn cap to ${formatMicroUsd(m)}.`); }}>
              <input type="text" inputMode="decimal" value={drafts.cap} onChange={(e) => { dirtyRef.current.add("cap"); setDrafts((d) => ({ ...d, cap: e.target.value })); }} className="cloak-input min-w-0 w-full" placeholder="0.25" />
            </InlineField>
            <InlineField label="Min discount % (1–99)" btn="Set" onApply={() => { const r = drafts.disc.trim(), p = r === "" ? null : Number.parseInt(r, 10); if (p !== null && (!Number.isInteger(p) || p < 1 || p > 99)) return act.setError("Minimum discount must be 1–99% or blank."); dirtyRef.current.delete("disc"); patchSettings({ surplusMinDiscountPct: p }, "Updated Surplus minimum discount."); }}>
              <input type="number" min={1} max={99} value={drafts.disc} onChange={(e) => { dirtyRef.current.add("disc"); setDrafts((d) => ({ ...d, disc: e.target.value })); }} className="cloak-input min-w-0 w-full" placeholder="Any" />
            </InlineField>
            <InlineField label="Pin upstream provider" btn="Set" onApply={() => { dirtyRef.current.delete("pin"); patchSettings({ surplusProviderPin: drafts.pin.trim() || null }, "Updated Surplus provider pin."); }}>
              <input type="text" maxLength={200} value={drafts.pin} onChange={(e) => { dirtyRef.current.add("pin"); setDrafts((d) => ({ ...d, pin: e.target.value })); }} list="surplus-provider-pin-options" className="cloak-input min-w-0 w-full" placeholder="Auto" />
              <datalist id="surplus-provider-pin-options">{providers?.providers.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}</datalist>
            </InlineField>
          </div>
          <SubtlePanel className="rounded-[9px] space-y-2.5">
            <ToggleRow title="Prefer Permit2 exact-usage billing (upto)" description="Off by default (gasless EIP-3009 exact). Turn on to pay exact actual tokens via one-time Uniswap Permit2 approval on Base." checked={state.surplusPreferPermit2Upto ?? false} onChange={(v) => patchSettings({ surplusPreferPermit2Upto: v })} />
            {surplusWallet && (
              <div className="flex flex-wrap items-center justify-between gap-2 pt-1 text-[12px]">
                <span className="tabular-nums text-sec">{permit2 ? `Base USDC: ${formatMicroUsd(permit2.usdcBalanceMicroUsd)} · Permit2 allowance: ${formatMicroUsd(permit2.allowanceMicroUsd)}` : "Check Base USDC & Permit2 allowance status"}</span>
                <div className="flex items-center gap-1.5">
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" disabled={act.isBusy("permit2") || !canReachCloud} onClick={() => runPermit2(false)}><RefreshCw aria-hidden="true" className="h-3 w-3" />Check Allowance</button>
                  <button type="button" className="cloak-btn-secondary" disabled={act.isBusy("permit2") || !canReachCloud} onClick={() => runPermit2(true)}>Approve $50 Permit2</button>
                </div>
              </div>
            )}
          </SubtlePanel>
        </div>
      </Disclosure>

      {probeResult && (
        <AlertBanner tone="ok" role="status" title={probeResult.summary}>
          {probeResult.receipt && <p className="flex flex-wrap items-center gap-2 text-[11.5px] text-sec"><span className="inline-flex min-w-0 items-center gap-1 [overflow-wrap:anywhere]"><ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />Request {probeResult.receipt.requestId ?? "—"}</span>{probeResult.receipt.discountPct != null && <span>· {Math.round(probeResult.receipt.discountPct)}% discount</span>}{probeResult.receipt.paymentScheme && <span>· Scheme: {probeResult.receipt.paymentScheme}</span>}</p>}
        </AlertBanner>
      )}
      {act.error && <p role="alert" className="text-[12px] min-w-0 [overflow-wrap:anywhere] text-err">{act.error}</p>}
    </SectionCard>
  );
}
