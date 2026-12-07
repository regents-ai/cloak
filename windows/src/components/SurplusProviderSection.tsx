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
  { value: "none", label: "Default" }, { value: "seller_private", label: "Seller Private" },
  { value: "zero_retention", label: "Zero Retention" }, { value: "confidential", label: "Confidential" },
];
const ROUTE_OBJECTIVES: Array<{ value: SurplusRouteObjective; label: string }> = [
  { value: "price", label: "Cheapest" }, { value: "latency", label: "Fastest" },
  { value: "reliability", label: "Reliable" }, { value: "cache", label: "Cache" },
];

export function SurplusProviderSection({
  state, creds, surplusWallet, canReachCloud, onStateUpdated, onCredentialsUpdated,
  onCreateSurplusWallet, onShowWalletQr, onRevealWalletKey, onAnnounce,
}: {
  state: AppStateSnapshot; creds: ProviderCredentialsStatusDto | null; surplusWallet: VaultWalletDto | null;
  canReachCloud: boolean; onStateUpdated: (next: AppStateSnapshot) => void;
  onCredentialsUpdated: (next: ProviderCredentialsStatusDto) => void; onCreateSurplusWallet: () => void;
  onShowWalletQr: (wallet: VaultWalletDto) => void; onRevealWalletKey: (wallet: VaultWalletDto) => void;
  onAnnounce: (msg: string) => void;
}) {
  const [apiKeyDraft, setApiKeyDraft] = useState("");
  const [capDraft, setCapDraft] = useState(((state.surplusMaxTurnMicroUSD ?? 250_000) / 1_000_000).toFixed(2));
  const [minDiscountDraft, setMinDiscountDraft] = useState(state.surplusMinDiscountPct != null ? String(state.surplusMinDiscountPct) : "");
  const [providerPinDraft, setProviderPinDraft] = useState(state.surplusProviderPin ?? "");
  const [providers, setProviders] = useState<SurplusProviderCatalog | null>(null);
  const [permit2, setPermit2] = useState<SurplusPermit2Status | null>(null);
  const [probeResult, setProbeResult] = useState<SurplusRouteProbeResult | null>(null);
  const [busy, setBusy] = useState<"key" | "permit2" | "probe" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [showRouting, setShowRouting] = useState(false);

  const uncertainPayment = state.surplusUncertainPayment ?? null;
  const hasKey = creds?.hasSurplusKey ?? false;

  useEffect(() => {
    setCapDraft(((state.surplusMaxTurnMicroUSD ?? 250_000) / 1_000_000).toFixed(2));
    setMinDiscountDraft(state.surplusMinDiscountPct != null ? String(state.surplusMinDiscountPct) : "");
    setProviderPinDraft(state.surplusProviderPin ?? "");
  }, [state.surplusMaxTurnMicroUSD, state.surplusMinDiscountPct, state.surplusProviderPin]);

  const run = async (kind: typeof busy, fn: () => Promise<void>) => {
    setBusy(kind); setError(null);
    try { await fn(); } catch (err) { setError(errText(err)); } finally { setBusy(null); }
  };

  const updateSettings = (patch: AppSettingsPatch, msg?: string) =>
    void run(null, async () => { onStateUpdated(await cloakIpc.updateSettings(patch)); if (msg) onAnnounce(msg); });

  return (
    <SectionCard
      headingId="surplus-provider-heading"
      title="Surplus Intelligence"
      icon={<Sparkles aria-hidden="true" className="h-4 w-4 text-info" />}
      badge={<StatusPill tone={hasKey || surplusWallet ? "green" : "neutral"}>{surplusWallet ? "Isolated Base Wallet" : hasKey ? "API Key Saved" : "Not configured"}</StatusPill>}
      subtitle="Access discounted zero-retention inference across 500+ models via Base USDC x402 or an optional Surplus API key. Uses a strictly isolated Base wallet separate from Venice."
      actions={
        <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5"
          disabled={!canReachCloud || busy === "probe" || Boolean(uncertainPayment)}
          onClick={() => void run("probe", async () => {
            setProbeResult(null);
            const result = await cloakIpc.probeSurplusRoute(state.chatModels.surplus || SURPLUS_DEFAULT_MODEL);
            setProbeResult(result); onAnnounce(result.summary);
          })}>
          <Play aria-hidden="true" className="h-3.5 w-3.5" />{busy === "probe" ? "Testing route…" : "Test Route ($0.05 cap)"}
        </button>
      }
      className="p-5 space-y-4"
    >
      {uncertainPayment && (
        <AlertBanner tone="warn" role="alert" title="Surplus payment status uncertain"
          actions={<button type="button" className="cloak-btn-secondary shrink-0" onClick={() => updateSettings({ clearSurplusUncertainPayment: true }, "Cleared Surplus uncertain payment guard.")}>Clear alert</button>}>
          <p className="text-sec">A signed x402 payment up to {formatMicroUsd(uncertainPayment.amountMicroUsd)} did not confirm cleanly. Check your Surplus Base USDC balance before clearing to prevent accidental double spend.</p>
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
              <CopyButton value={surplusWallet.address} label="Copy" ariaLabel="Copy Surplus Base wallet address" onAnnounce={onAnnounce} announceMsg="Copied Surplus wallet address." />
              <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => onShowWalletQr(surplusWallet)}><QrCode aria-hidden="true" className="h-3 w-3" />QR</button>
              <button type="button" className="cloak-btn-secondary" onClick={() => onRevealWalletKey(surplusWallet)}>Export Key…</button>
            </div>
          )}
        </div>
        {surplusWallet && <p className="font-mono-cloak text-[11.5px] break-all select-text text-sec">{surplusWallet.address}</p>}
      </SubtlePanel>

      <div className="flex flex-wrap items-end gap-2">
        <label className="min-w-[220px] flex-1 space-y-1">
          <span className="flex items-center gap-1.5 text-[12px] font-medium text-sec"><KeyRound aria-hidden="true" className="h-3.5 w-3.5" />Optional Surplus API key {hasKey ? "(saved)" : ""}</span>
          <input type="password" autoComplete="off" value={apiKeyDraft} onChange={(e) => setApiKeyDraft(e.target.value)}
            placeholder={hasKey ? "Saved — enter new key to replace or leave blank to clear" : "si_live_… (optional when using Base USDC x402)"} className="cloak-input w-full" />
        </label>
        <button type="button" className="cloak-btn-secondary" disabled={busy === "key" || (!apiKeyDraft.trim() && !hasKey)}
          onClick={() => void run("key", async () => {
            const next = await cloakIpc.setSurplusApiKey(apiKeyDraft.trim() || null);
            onCredentialsUpdated(next); setApiKeyDraft("");
            onAnnounce(next.hasSurplusKey ? "Saved Surplus API key." : "Cleared Surplus API key.");
          })}>
          {busy === "key" ? "Saving…" : apiKeyDraft.trim() ? "Save key" : "Clear key"}
        </button>
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <SubtlePanel className="flex items-center justify-between gap-3 rounded-[9px]">
          <div>
            <p className="text-[12.5px] font-medium">Require Zero Data Retention</p>
            <p className="text-[11.5px] text-sec">Routes via <code className="font-mono-cloak">/zdr/v1/chat/completions</code> + <code className="font-mono-cloak">x-si-require: data.zdr</code>.</p>
          </div>
          <Switch id="surplus-zdr-switch" label="Require Zero Data Retention" checked={state.surplusRequireZdr ?? true}
            onChange={(v) => updateSettings({ surplusRequireZdr: v }, v ? "Surplus ZDR required." : "Surplus ZDR relaxed.")} />
        </SubtlePanel>
        <SubtlePanel className="flex items-center justify-between gap-3 rounded-[9px]">
          <div>
            <p className="text-[12.5px] font-medium">Trusted providers only</p>
            <p className="text-[11.5px] text-sec">Prefer verified upstream partners in the Surplus marketplace.</p>
          </div>
          <Switch id="surplus-trusted-switch" label="Trusted providers only" checked={state.surplusTrustedOnly ?? true}
            onChange={(v) => updateSettings({ surplusTrustedOnly: v })} />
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
            <SegmentedControl ariaLabel="Surplus minimum privacy tier" value={state.surplusPrivacyLevel ?? "zero_retention"} options={PRIVACY_LEVELS}
              onChange={(v) => updateSettings({ surplusPrivacyLevel: v })} />
          </div>
          <div className="space-y-1.5">
            <span className="block text-[12px] font-medium text-sec">Route objective</span>
            <SegmentedControl ariaLabel="Surplus route objective" value={state.surplusRouteObjective ?? "price"} options={ROUTE_OBJECTIVES}
              onChange={(v) => updateSettings({ surplusRouteObjective: v })} />
          </div>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <label className="space-y-1">
              <span className="block text-[12px] font-medium text-sec">Per-turn cap (USD)</span>
              <div className="flex gap-1.5">
                <input type="text" inputMode="decimal" value={capDraft} onChange={(e) => setCapDraft(e.target.value)} className="cloak-input w-full" placeholder="0.25" />
                <button type="button" className="cloak-btn-secondary shrink-0" onClick={() => {
                  const micros = parseUsdToMicro(capDraft);
                  if (!micros || micros <= 0) return setError("Enter a positive USD amount (e.g. 0.25).");
                  updateSettings({ surplusMaxTurnMicroUSD: micros }, `Updated Surplus per-turn cap to ${formatMicroUsd(micros)}.`);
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
                  updateSettings({ surplusMinDiscountPct: parsed }, "Updated Surplus minimum discount.");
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
                  onClick={() => updateSettings({ surplusProviderPin: providerPinDraft.trim() || null }, "Updated Surplus provider pin.")}>Set</button>
              </div>
            </label>
          </div>

          <SubtlePanel className="rounded-[9px] space-y-2.5">
            <div className="flex items-center justify-between gap-3">
              <div>
                <p className="text-[12.5px] font-medium">Prefer Permit2 exact-usage billing (upto)</p>
                <p className="text-[11.5px] text-sec">Off by default (gasless EIP-3009 exact). Turn on to pay exact actual tokens via one-time Uniswap Permit2 approval on Base.</p>
              </div>
              <Switch id="surplus-permit2-switch" label="Prefer Permit2 exact-usage billing" checked={state.surplusPreferPermit2Upto ?? false}
                onChange={(v) => updateSettings({ surplusPreferPermit2Upto: v })} />
            </div>
            {surplusWallet && (
              <div className="flex flex-wrap items-center justify-between gap-2 pt-1 text-[12px]">
                <span className="text-sec">
                  {permit2 ? `Base USDC: ${formatMicroUsd(permit2.usdcBalanceMicroUsd)} · Permit2 allowance: ${formatMicroUsd(permit2.allowanceMicroUsd)}` : "Check Base USDC & Permit2 allowance status"}
                </span>
                <div className="flex items-center gap-1.5">
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" disabled={busy === "permit2" || !canReachCloud}
                    onClick={() => void run("permit2", async () => { setPermit2(await cloakIpc.surplusPermit2Status()); onAnnounce("Checked Surplus Permit2 allowance."); })}>
                    <RefreshCw aria-hidden="true" className="h-3 w-3" />Check Allowance
                  </button>
                  <button type="button" className="cloak-btn-secondary" disabled={busy === "permit2" || !canReachCloud}
                    onClick={() => void run("permit2", async () => {
                      const tx = await cloakIpc.surplusPermit2Approve(50_000_000);
                      setPermit2(await cloakIpc.surplusPermit2Status());
                      onAnnounce(`Approved Permit2 upto allowance (${tx.slice(0, 12)}…).`);
                    })}>Approve $50 Permit2</button>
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
