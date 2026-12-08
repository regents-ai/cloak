import { useEffect, useId, useMemo, useRef, useState } from "react";
import { Copy, Info, Loader2, Lock, Sparkles } from "lucide-react";
import { StatusPill } from "./Controls";
import { AlertBanner, FormRow, MetricStrip, PresetChips, SectionCard, ShieldedQuoteReviewCard, SubtlePanel, TechnicalErrorBanner, useQuoteCountdown } from "./primitives";
import { useAsyncAction } from "../lib/hooks";
import type { PrivateAiFundExecuteResponseDto, PrivateAiFundingTarget, PrivateAiFundQuoteResponseDto, ShieldedChainId, SupportedChainInfoDto, TransportMode } from "../types/shieldedWallet";
import { chainDisplayName, isQuoteExpired, shortShieldedAddress } from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";

const AI_TARGETS: Array<{ id: PrivateAiFundingTarget; title: string; badge: string; subtitle: string; defaultSourceToken: string }> = [
  { id: "zkapiEth", title: "zkAPI (Anon Inference)", badge: "Ethereum ETH", defaultSourceToken: "ETH", subtitle: "Fresh one-time ETH deposit address for zero-knowledge AI keys over Tor." },
  { id: "veniceBaseUsdc", title: "Venice (Base USDC · x402)", badge: "Base USDC", defaultSourceToken: "USDC", subtitle: "Fresh one-time Base USDC address for Venice x402 prepaid USD credit without linking your main EOA (separate from Venice account DIEM credits)." },
  { id: "boundlessTempoUsdce", title: "Boundless (Tempo USDC.e)", badge: "Tempo USDC.e", defaultSourceToken: "USDC", subtitle: "Fresh one-time Tempo USDC.e address for pay-per-prompt funding without linking your main EOA." },
];
const presetsFor = (symbol: string) => (["ETH", "WETH"].includes(symbol.trim().toUpperCase()) ? ["0.005", "0.01", "0.05"] : ["5", "15", "50"]);

export function ShieldedFundAiPanel({
  chains, activeChainId, transportMode, onlineAllowed, sidecarVerified, canSend, onCopyAddress, onCompleted, onAnnounce,
}: {
  chains: SupportedChainInfoDto[]; activeChainId: ShieldedChainId; transportMode: TransportMode;
  onlineAllowed: boolean; sidecarVerified: boolean; canSend: boolean;
  onCopyAddress: (addr: string, label: string) => void; onCompleted?: () => void; onAnnounce: (msg: string) => void;
}) {
  const sourceChains = useMemo(() => chains.filter((c) => c.hasNativeRailgunPool && c.enabled), [chains]);
  const [target, setTarget] = useState<PrivateAiFundingTarget>("veniceBaseUsdc");
  const [sourceChainId, setSourceChainId] = useState<ShieldedChainId>(() => sourceChains.some((c) => c.chainId === activeChainId) ? activeChainId : (sourceChains[0]?.chainId ?? 1));
  const [sourceToken, setSourceToken] = useState("USDC");
  const [amount, setAmount] = useState("25");
  const [destinationDepositAddress, setDestinationDepositAddress] = useState("");
  const [quoteResp, setQuoteResp] = useState<PrivateAiFundQuoteResponseDto | null>(null);
  const [receipt, setReceipt] = useState<PrivateAiFundExecuteResponseDto | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  const idPrefix = useId(), prevActiveRef = useRef(activeChainId);

  const activeTarget = AI_TARGETS.find((t) => t.id === target) ?? AI_TARGETS[0];
  const quote = quoteResp?.quote ?? null, verification = quoteResp?.verification ?? null;
  const { nowUnix, secondsLeft } = useQuoteCountdown(quote?.expiresAtUnix);
  const expired = quote ? isQuoteExpired(quote.expiresAtUnix, nowUnix) : false;

  const quoteAct = useAsyncAction(async () => {
    setReceipt(null); setConfirmed(false); setQuoteResp(null);
    const resp = await shieldedWalletIpc.fundAiQuote({
      target, sourceChainId, sourceTokenSymbol: sourceToken, sourceTokenAddress: null, sourceAmountDecimal: amount.trim(),
      maxSlippageBps: 50, requireIsolatedTorCircuit: true, destinationDepositAddress: destinationDepositAddress.trim() || null,
    });
    setQuoteResp(resp);
    if (resp.verification) onAnnounce(resp.verification.approved ? `Fresh ephemeral address prepared for ${activeTarget.title}` : "AI funding quote blocked by local fail-closed verifier");
  });
  const execAct = useAsyncAction(async () => {
    if (!quote || !verification?.approved || expired || !confirmed) return;
    const res = await shieldedWalletIpc.fundAiExecute({ quoteId: quote.quoteId, exactQuoteSha256: quote.exactQuoteSha256, freshEphemeralAddress: quote.freshEphemeralAddress, isolatedTorCircuitId: quote.isolatedTorCircuitId });
    setQuoteResp(null); setReceipt(res); setConfirmed(false); onCompleted?.(); onAnnounce(`Private AI funding submitted (${res.status})`);
  });

  const invalidateQuote = () => { setQuoteResp(null); setReceipt(null); setConfirmed(false); quoteAct.clearError(); execAct.clearError(); };
  useEffect(() => {
    if (prevActiveRef.current === activeChainId) return;
    prevActiveRef.current = activeChainId;
    if (sourceChains.some((c) => c.chainId === activeChainId)) { setSourceChainId(activeChainId); invalidateQuote(); }
  }, [activeChainId, sourceChains]);

  const selectTarget = (next: (typeof AI_TARGETS)[number]) => {
    setTarget(next.id); setSourceToken(next.defaultSourceToken);
    const p = presetsFor(next.defaultSourceToken); setAmount(p[1] ?? p[0]); setDestinationDepositAddress("");
    invalidateQuote();
  };
  const canCheck = Boolean(verification?.approved && !expired && canSend);

  return (
    <div className="space-y-4">
      <SectionCard title="1-Click Fund Private AI From Shielded Pool" className="p-5 space-y-4"
        subtitle="Top up zkAPI, Venice, or Boundless directly from your RAILGUN shielded balance using a fresh single-use deposit address over an isolated Tor circuit."
        actions={<StatusPill tone={transportMode === "tor" ? "green" : "amber"} icon={<Lock aria-hidden="true" className="h-3 w-3" />}>{transportMode === "tor" ? "Isolated Tor circuit" : "Tor required for isolation"}</StatusPill>}>
        <div role="radiogroup" aria-label="Private AI funding destination" className="grid grid-cols-1 gap-2.5 sm:grid-cols-3">
          {AI_TARGETS.map((item) => (
            <button key={item.id} type="button" role="radio" aria-checked={target === item.id} disabled={execAct.busy} onClick={() => selectTarget(item)}
              className={`rounded-[9px] p-3 text-left space-y-1.5 cursor-pointer transition-colors duration-150 ${target === item.id ? "bg-active border-[1.5px] border-strong" : "bg-subtle border border-hairline"}`}>
              <span className="block text-[13px] font-semibold">{item.title}</span>
              <span className="inline-block rounded-full bg-card border border-hairline px-2 py-0.5 text-[10.5px] font-semibold text-sec">{item.badge}</span>
              <p className="text-[11.5px] leading-snug text-sec">{item.subtitle}</p>
            </button>
          ))}
        </div>

        <form onSubmit={(e) => { e.preventDefault(); if (!quoteAct.busy && !execAct.busy) void quoteAct.run(); }} className="space-y-3">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <FormRow label="Source shielded pool" htmlFor={`${idPrefix}-src-chain`}>
              <select id={`${idPrefix}-src-chain`} className="cloak-input w-full" disabled={execAct.busy} value={sourceChainId} onChange={(e) => { setSourceChainId(Number(e.target.value) as ShieldedChainId); invalidateQuote(); }}>
                {sourceChains.map((c) => <option key={c.chainId} value={c.chainId}>{c.name}</option>)}
              </select>
            </FormRow>
            <FormRow label="Source asset" htmlFor={`${idPrefix}-src-token`}>
              <select id={`${idPrefix}-src-token`} className="cloak-input w-full" disabled={execAct.busy} value={sourceToken} onChange={(e) => { const n = e.target.value; setSourceToken(n); const p = presetsFor(n); setAmount(p[1] ?? p[0]); invalidateQuote(); }}>
                {["USDC", "ETH", "WETH"].map((sym) => <option key={sym} value={sym}>{sym}</option>)}
              </select>
            </FormRow>
            <FormRow label={`Amount (${sourceToken})`} htmlFor={`${idPrefix}-amount`}>
              <input id={`${idPrefix}-amount`} type="text" inputMode="decimal" autoComplete="off" spellCheck={false} disabled={execAct.busy} value={amount} onChange={(e) => { setAmount(e.target.value); invalidateQuote(); }} className="cloak-input w-full font-mono-cloak tabular-nums" />
            </FormRow>
          </div>
          <FormRow label="Provider deposit address (optional · 2-hop auto-activate)" htmlFor={`${idPrefix}-dest`}>
            <input id={`${idPrefix}-dest`} type="text" autoComplete="off" spellCheck={false} disabled={execAct.busy} value={destinationDepositAddress} onChange={(e) => { setDestinationDepositAddress(e.target.value); invalidateQuote(); }} placeholder="0x… EIP-55 (leave empty for ephemeral-only)" className="cloak-input w-full font-mono-cloak text-[12px]" />
          </FormRow>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-[11.5px] text-sec">Presets:</span>
              <PresetChips options={presetsFor(sourceToken)} selected={amount} format={(p) => `${p} ${sourceToken}`} onSelect={(p) => { if (!execAct.busy) { setAmount(p); invalidateQuote(); } }} />
            </div>
            <button type="submit" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!onlineAllowed || !sidecarVerified || quoteAct.busy || execAct.busy || !amount.trim()}>
              {quoteAct.busy ? <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : <Sparkles aria-hidden="true" className="h-3.5 w-3.5" />}
              <span>{quoteAct.busy ? "Preparing quote…" : `Quote ${activeTarget.title}`}</span>
            </button>
          </div>
        </form>
      </SectionCard>

      <TechnicalErrorBanner error={execAct.error ?? quoteAct.error} />
      {quoteResp?.status === "unavailable" && (
        <section role="status" className="cloak-card p-4 flex items-start gap-2.5 text-[12.5px] text-sec">
          <Info aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" /><p>{quoteResp.reason ?? "1-click Private AI funding is unavailable in this cloak-wallet build."}</p>
        </section>
      )}

      {quote && verification && (
        <ShieldedQuoteReviewCard ariaLabel="1-click Private AI funding review" approved={verification.approved} expired={expired} secondsLeft={secondsLeft}
          titles={{ expired: "Funding quote expired — request a fresh quote", approved: "Fresh ephemeral address & quote verified on this PC", blocked: "Blocked by fail-closed AI funding verifier" }}
          approvedDetail={`SHA-256: ${quote.exactQuoteSha256.slice(0, 16)}… · Circuit: ${quote.isolatedTorCircuitId}`} reasons={verification.reasons}
          confirmLabel={`Fund ${activeTarget.title} from ${chainDisplayName(quote.sourceChainId)} shielded pool to ${shortShieldedAddress(quote.freshEphemeralAddress)}`}
          confirmed={confirmed} onConfirmedChange={setConfirmed} canCheck={canCheck} canConfirm={Boolean(canCheck && confirmed && onlineAllowed && sidecarVerified && !execAct.busy)}
          executing={execAct.busy} busyLabel="Funding…" actionLabel="Confirm 1-click AI funding" onExecute={() => void execAct.run()}>
          <SubtlePanel className="rounded-[9px] p-3.5 space-y-1.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2"><span className="text-[12px] font-semibold">Fresh 1-time deposit address (#{quote.addressIndex})</span><StatusPill tone="green">Never reused · Not your main EOA</StatusPill></div>
              <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]" onClick={() => onCopyAddress(quote.freshEphemeralAddress, "Ephemeral deposit address")}><Copy aria-hidden="true" className="h-3 w-3" /><span>Copy</span></button>
            </div>
            <code className="block font-mono-cloak text-[12px] break-all select-text">{quote.freshEphemeralAddress}</code>
            <p className="text-[11.5px] text-sec">{quote.routeSummary}</p>
          </SubtlePanel>
          <MetricStrip cols="grid-cols-1 sm:grid-cols-4" items={[
            { label: "Est. AI credits", value: `$${quote.estimatedAiCreditsUsd} USD`, mono: true },
            { label: "Minimum received", value: `${quote.minReceivedDecimal} ${quote.destinationTokenSymbol}`, mono: true },
            { label: "Estimated fee", value: `${quote.feeDecimal} ${quote.sourceTokenSymbol}`, mono: true },
            { label: `Chainlink (${quote.chainlinkOracle.pairLabel})`, value: quote.chainlinkReferenceRateDecimal, mono: true },
          ]} />
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            {[
              { title: "What this hides", cls: "cloak-tone-ok", textCls: "text-ok", items: quote.privacyGuarantees },
              { title: "Residual risks (honest disclosure)", cls: "cloak-tone-warn", textCls: "text-warn", items: quote.residualRisks },
            ].map((b) => (
              <div key={b.title} className={`rounded-[8px] p-3 space-y-1.5 ${b.cls}`}>
                <p className={`text-[12px] font-semibold ${b.textCls}`}>{b.title}</p>
                <ul className="list-disc pl-4 space-y-1 text-[11.5px] text-sec">{b.items.map((line, i) => <li key={i}>{line}</li>)}</ul>
              </div>
            ))}
          </div>
        </ShieldedQuoteReviewCard>
      )}

      {receipt && (
        <AlertBanner tone="ok" role="status" title={`Private AI funding submitted (${receipt.status})`}>
          <p className="font-mono-cloak text-[11.5px] text-sec">Ephemeral: {shortShieldedAddress(receipt.freshEphemeralAddress)} · Tx: {shortShieldedAddress(receipt.txHash)}</p>
        </AlertBanner>
      )}
    </div>
  );
}
