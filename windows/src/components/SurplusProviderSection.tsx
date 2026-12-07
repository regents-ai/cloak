import { useEffect, useState } from "react";
import { KeyRound, Play, QrCode, RefreshCw, ShieldCheck, Sparkles, Wallet } from "lucide-react";
import {
  formatMicroUsd, parseUsdToMicro, type AppSettingsPatch, type AppStateSnapshot, type ProviderCredentialsStatusDto,
  type SurplusPermit2Status, type SurplusPrivacyLevel, type SurplusProviderCatalog,
  type SurplusRouteObjective, type SurplusRouteProbeResult, type VaultWalletDto,
} from "../types/cloak";
import { errText } from "../lib/format";
import { cloakIpc } from "../lib/ipc";
import { SURPLUS_DEFAULT_MODEL } from "../lib/models";
import { Disclosure, SegmentedControl, StatusPill, Switch } from "./Controls";
import { AlertBanner, CopyButton, SectionCard, SubtlePanel } from "./primitives";

const PRIVACY_LEVELS: Array<{ value: SurplusPrivacyLevel; label: string }> = [
  { value: "none", label: "Default" },
  { value: "seller_private", label: "Seller Private" },
  { value: "zero_retention", label: "Zero Retention" },
  { value: "confidential", label: "Confidential" },
];

const ROUTE_OBJECTIVES: Array<{ value: SurplusRouteObjective; label: string }> = [
  { value: "price", label: "Cheapest" },
  { value: "latency", label: "Fastest" },
  { value: "reliability", label: "Reliable" },
  { value: "cache", label: "Cache" },
];

interface SurplusProviderSectionProps {
  state: AppStateSnapshot; creds: ProviderCredentialsStatusDto | null; surplusWallet: VaultWalletDto | null;
  canReachCloud: boolean; onStateUpdated: (next: AppStateSnapshot) => void;
  onCredentialsUpdated: (next: ProviderCredentialsStatusDto) => void; onCreateSurplusWallet: () => void;
  onShowWalletQr: (wallet: VaultWalletDto) => void; onRevealWalletKey: (wallet: VaultWalletDto) => void;
  onAnnounce: (msg: string) => void;
}

export function SurplusProviderSection({
  state, creds, surplusWallet, canReachCloud, onStateUpdated, onCredentialsUpdated,
  onCreateSurplusWallet, onShowWalletQr, onRevealWalletKey, onAnnounce,
}: SurplusProviderSectionProps) {
  const [apiKeyDraft, setApiKeyDraft] = useState("");
  const [savingKey, setSavingKey] = useState(false);
  const [capDraft, setCapDraft] = useState(((state.surplusMaxTurnMicroUSD ?? 250_000) / 1_000_000).toFixed(2));
  const [minDiscountDraft, setMinDiscountDraft] = useState(state.surplusMinDiscountPct != null ? String(state.surplusMinDiscountPct) : "");
  const [providerPinDraft, setProviderPinDraft] = useState(state.surplusProviderPin ?? "");
  const [providers, setProviders] = useState<SurplusProviderCatalog | null>(null);
  const [permit2, setPermit2] = useState<SurplusPermit2Status | null>(null);
  const [permit2Busy, setPermit2Busy] = useState(false);
  const [probing, setProbing] = useState(false);
  const [probeResult, setProbeResult] = useState<SurplusRouteProbeResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [showRouting, setShowRouting] = useState(false);

  const requireZdr = state.surplusRequireZdr ?? true;
  const trustedOnly = state.surplusTrustedOnly ?? true;
  const privacyLevel = state.surplusPrivacyLevel ?? "zero_retention";
  const routeObjective = state.surplusRouteObjective ?? "price";
  const preferPermit2 = state.surplusPreferPermit2Upto ?? false;
  const uncertainPayment = state.surplusUncertainPayment ?? null;
  const hasKey = creds?.hasSurplusKey ?? false;

  useEffect(() => {
    setCapDraft(((state.surplusMaxTurnMicroUSD ?? 250_000) / 1_000_000).toFixed(2));
    setMinDiscountDraft(state.surplusMinDiscountPct != null ? String(state.surplusMinDiscountPct) : "");
    setProviderPinDraft(state.surplusProviderPin ?? "");
  }, [state.surplusMaxTurnMicroUSD, state.surplusMinDiscountPct, state.surplusProviderPin]);

  const updateSettings = async (patch: AppSettingsPatch, msg?: string) => {
    setError(null);
    try { onStateUpdated(await cloakIpc.updateSettings(patch)); if (msg) onAnnounce(msg); }
    catch (err) { setError(errText(err)); }
  };

  const handleSaveKey = async () => {
    setSavingKey(true); setError(null);
    try {
      const next = await cloakIpc.setSurplusApiKey(apiKeyDraft.trim() || null);
      onCredentialsUpdated(next); setApiKeyDraft("");
      onAnnounce(next.hasSurplusKey ? "Saved Surplus API key." : "Cleared Surplus API key.");
    } catch (err) { setError(errText(err)); }
    finally { setSavingKey(false); }
  };

  const runPermit2 = async (approve: boolean) => {
    setPermit2Busy(true); setError(null);
    try {
      const tx = approve ? await cloakIpc.surplusPermit2Approve(50_000_000) : null;
      setPermit2(await cloakIpc.surplusPermit2Status());
      onAnnounce(tx ? `Approved Permit2 upto allowance (${tx.slice(0, 12)}…).` : "Checked Surplus Permit2 allowance.");
    } catch (err) { setError(errText(err)); }
    finally { setPermit2Busy(false); }
  };

  const handleProbe = async () => {
    setProbing(true); setError(null); setProbeResult(null);
    try {
      const result = await cloakIpc.probeSurplusRoute(state.chatModels.surplus || SURPLUS_DEFAULT_MODEL);
      setProbeResult(result); onAnnounce(result.summary);
    } catch (err) { setError(errText(err)); }
    finally { setProbing(false); }
  };

  return (
    <SectionCard
      headingId="surplus-provider-heading"
      title="Surplus Intelligence"
      icon={<Sparkles aria-hidden="true" className="h-4 w-4 text-info" />}
      badge={<StatusPill tone={hasKey || surplusWallet ? "green" : "neutral"}>{surplusWallet ? "Isolated Base Wallet" : hasKey ? "API Key Saved" : "Not configured"}</StatusPill>}
      subtitle="Access discounted zero-retention inference across 500+ models via Base USDC x402 or an optional Surplus API key. Uses a strictly isolated Base wallet separate from Venice."
      actions={
        <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5"
          disabled={!canReachCloud || probing || Boolean(uncertainPayment)} onClick={() => void handleProbe()}>
          <Play aria-hidden="true" className="h-3.5 w-3.5" />
          {probing ? "Testing route…" : "Test Route ($0.05 cap)"}
        </button>
      }
      className="p-5 space-y-4"
    >
      {uncertainPayment && (
        <AlertBanner tone="warn" role="alert" title="Surplus payment status uncertain"
          actions={
            <button type="button" className="cloak-btn-secondary shrink-0" onClick={async () => {
              setError(null);
              try { onStateUpdated(await cloakIpc.updateSettings({ clearSurplusUncertainPayment: true })); onAnnounce("Cleared Surplus uncertain payment guard."); }
              catch (err) { setError(errText(err)); }
            }}>Clear alert</button>
          }>
          <p className="text-sec">
            A signed x402 payment up to {formatMicroUsd(uncertainPayment.amountMicroUsd)} did not confirm cleanly. Check your Surplus Base USDC balance before clearing to prevent accidental double spend.
          </p>
        </AlertBanner>
      )}

      <SubtlePanel className="rounded-[10px] p-3.5 space-y-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Wallet aria-hidden="true" className="h-4 w-4 text-sec" />
            <span className="text-[13px] font-medium">Surplus Base USDC Wallet</span>
            <span className="text-[11px] text-muted">(Isolated from Venice Base wallet)</span>
          </div>
          {!surplusWallet ? (
            <button type="button" className="cloak-btn-primary" onClick={onCreateSurplusWallet}>Create Surplus Wallet</button>
          ) : (
            <div className="flex flex-wrap items-center gap-1.5">
              <CopyButton value={surplusWallet.address} label="Copy" ariaLabel="Copy Surplus Base wallet address"
                onAnnounce={onAnnounce} announceMsg="Copied Surplus wallet address." />
              <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => onShowWalletQr(surplusWallet)}>
                <QrCode aria-hidden="true" className="h-3 w-3" />QR
              </button>
              <button type="button" className="cloak-btn-secondary" onClick={() => onRevealWalletKey(surplusWallet)}>Export Key…</button>
            </div>
          )}
        </div>
        {surplusWallet && <p className="font-mono-cloak text-[11.5px] break-all select-text text-sec">{surplusWallet.address}</p>}
      </SubtlePanel>

      <div className="flex flex-wrap items-end gap-2">
        <label className="min-w-[220px] flex-1 space-y-1">
          <span className="flex items-center gap-1.5 text-[12px] font-medium text-sec">
            <KeyRound aria-hidden="true" className="h-3.5 w-3.5" />Optional Surplus API key {hasKey ? "(saved)" : ""}
          </span>
          <input type="password" autoComplete="off" value={apiKeyDraft} onChange={(e) => setApiKeyDraft(e.target.value)}
            placeholder={hasKey ? "Saved — enter new key to replace or leave blank to clear" : "si_live_… (optional when using Base USDC x402)"}
            className="cloak-input w-full" />
        </label>
        <button type="button" className="cloak-btn-secondary" disabled={savingKey || (!apiKeyDraft.trim() && !hasKey)} onClick={() => void handleSaveKey()}>
          {savingKey ? "Saving…" : apiKeyDraft.trim() ? "Save key" : "Clear key"}
        </button>
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <SubtlePanel className="flex items-center justify-between gap-3 rounded-[9px]">
          <div>
            <p className="text-[12.5px] font-medium">Require Zero Data Retention</p>
            <p className="text-[11.5px] text-sec">Routes via <code className="font-mono-cloak">/zdr/v1/chat/completions</code> + <code className="font-mono-cloak">x-si-require: data.zdr</code>.</p>
          </div>
          <Switch id="surplus-zdr-switch" label="Require Zero Data Retention" checked={requireZdr}
            onChange={(v) => void updateSettings({ surplusRequireZdr: v }, v ? "Surplus ZDR required." : "Surplus ZDR relaxed.")} />
        </SubtlePanel>
        <SubtlePanel className="flex items-center justify-between gap-3 rounded-[9px]">
          <div>
            <p className="text-[12.5px] font-medium">Trusted providers only</p>
            <p className="text-[11.5px] text-sec">Prefer verified upstream partners in the Surplus marketplace.</p>
          </div>
          <Switch id="surplus-trusted-switch" label="Trusted providers only" checked={trustedOnly}
            onChange={(v) => void updateSettings({ surplusTrustedOnly: v })} />
        </SubtlePanel>
      </div>

      <Disclosure title="Routing policy, per-turn cap & Permit2 exact billing" open={showRouting}
        onToggle={() => {
          const next = !showRouting;
          setShowRouting(next);
          if (next && !providers && canReachCloud) void cloakIpc.listSurplusProviders().then(setProviders).catch((err) => setError(errText(err)));
        }}>
        <div className="space-y-3.5 pt-2">
          <div className="space-y-1.5">
            <span className="block text-[12px] font-medium text-sec">Minimum privacy tier</span>
            <SegmentedControl ariaLabel="Surplus minimum privacy tier" value={privacyLevel} options={PRIVACY_LEVELS}
              onChange={(v) => void updateSettings({ surplusPrivacyLevel: v })} />
          </div>
          <div className="space-y-1.5">
            <span className="block text-[12px] font-medium text-sec">Route objective</span>
            <SegmentedControl ariaLabel="Surplus route objective" value={routeObjective} options={ROUTE_OBJECTIVES}
              onChange={(v) => void updateSettings({ surplusRouteObjective: v })} />
          </div>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <label className="space-y-1">
              <span className="block text-[12px] font-medium text-sec">Per-turn cap (USD)</span>
              <div className="flex gap-1.5">
                <input type="text" inputMode="decimal" value={capDraft} onChange={(e) => setCapDraft(e.target.value)} className="cloak-input w-full" placeholder="0.25" />
                <button type="button" className="cloak-btn-secondary shrink-0" onClick={() => {
                  const micros = parseUsdToMicro(capDraft);
                  if (!micros || micros <= 0) return setError("Enter a positive USD amount (e.g. 0.25).");
                  void updateSettings({ surplusMaxTurnMicroUSD: micros }, `Updated Surplus per-turn cap to ${formatMicroUsd(micros)}.`);
                }}>Save</button>
              </div>
            </label>
            <label className="space-y-1">
              <span className="block text-[12px] font-medium text-sec">Min discount % (1–99)</span>
              <div className="flex gap-1.5">
                <input type="number" min={1} max={99} value={minDiscountDraft} onChange={(e) => setMinDiscountDraft(e.target.value)} className="cloak-input w-full" placeholder="Any" />
                <button type="button" className="cloak-btn-secondary shrink-0" onClick={() => {
                  const raw = minDiscountDraft.trim();
                  const parsed = raw === "" ? null : Number.parseInt(raw, 10);
                  if (parsed !== null && (!Number.isInteger(parsed) || parsed < 1 || parsed > 99)) return setError("Minimum discount must be 1–99% or blank.");
                  void updateSettings({ surplusMinDiscountPct: parsed }, "Updated Surplus minimum discount.");
                }}>Set</button>
              </div>
            </label>
            <label className="space-y-1">
              <span className="block text-[12px] font-medium text-sec">Pin upstream provider</span>
              <div className="flex gap-1.5">
                <input type="text" value={providerPinDraft} onChange={(e) => setProviderPinDraft(e.target.value)}
                  list="surplus-provider-pin-options" className="cloak-input w-full" placeholder="Auto" />
                <datalist id="surplus-provider-pin-options">
                  {providers?.providers.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
                </datalist>
                <button type="button" className="cloak-btn-secondary shrink-0"
                  onClick={() => void updateSettings({ surplusProviderPin: providerPinDraft.trim() || null }, "Updated Surplus provider pin.")}>Set</button>
              </div>
            </label>
          </div>

          <SubtlePanel className="rounded-[9px] space-y-2.5">
            <div className="flex items-center justify-between gap-3">
              <div>
                <p className="text-[12.5px] font-medium">Prefer Permit2 exact-usage billing (upto)</p>
                <p className="text-[11.5px] text-sec">Off by default (gasless EIP-3009 exact). Turn on to pay exact actual tokens via one-time Uniswap Permit2 approval on Base.</p>
              </div>
              <Switch id="surplus-permit2-switch" label="Prefer Permit2 exact-usage billing" checked={preferPermit2}
                onChange={(v) => void updateSettings({ surplusPreferPermit2Upto: v })} />
            </div>
            {surplusWallet && (
              <div className="flex flex-wrap items-center justify-between gap-2 pt-1 text-[12px]">
                <span className="text-sec">
                  {permit2
                    ? `Base USDC: ${formatMicroUsd(permit2.usdcBalanceMicroUsd)} · Permit2 allowance: ${formatMicroUsd(permit2.allowanceMicroUsd)}`
                    : "Check Base USDC & Permit2 allowance status"}
                </span>
                <div className="flex items-center gap-1.5">
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" disabled={permit2Busy || !canReachCloud} onClick={() => void runPermit2(false)}>
                    <RefreshCw aria-hidden="true" className="h-3 w-3" />Check Allowance
                  </button>
                  <button type="button" className="cloak-btn-secondary" disabled={permit2Busy || !canReachCloud} onClick={() => void runPermit2(true)}>
                    Approve $50 Permit2
                  </button>
                </div>
              </div>
            )}
          </SubtlePanel>
        </div>
      </Disclosure>

      {probeResult && (
        <AlertBanner tone="ok" role="status" title={probeResult.summary}>
          {probeResult.receipt && (
            <p className="flex flex-wrap items-center gap-2 text-[11.5px] text-sec">
              <span className="inline-flex items-center gap-1"><ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />Request {probeResult.receipt.requestId ?? "—"}</span>
              {probeResult.receipt.discountPct != null && <span>· {Math.round(probeResult.receipt.discountPct)}% discount</span>}
              {probeResult.receipt.paymentScheme && <span>· Scheme: {probeResult.receipt.paymentScheme}</span>}
            </p>
          )}
        </AlertBanner>
      )}

      {error && <p role="alert" className="text-[12px] min-w-0 [overflow-wrap:anywhere] text-err">{error}</p>}
    </SectionCard>
  );
}
