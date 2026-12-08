import { useEffect, useId, useMemo, useRef, useState } from "react";
import { ArrowLeftRight, Info, Loader2, RefreshCw } from "lucide-react";
import { StatusPill } from "./Controls";
import { AlertBanner, FormRow, MetricStrip, PresetChips, PrivacyHintsList, SectionCard, ShieldedQuoteReviewCard, useQuoteCountdown } from "./primitives";
import { useAsyncAction } from "../lib/hooks";
import type { PrivateSwapExecuteResponseDto, PrivateSwapQuoteResponseDto, ShieldedBridgeRail, ShieldedChainId, SupportedChainInfoDto, TransportMode } from "../types/shieldedWallet";
import { chainDisplayName, evaluatePhase3SwapHints, formatBpsPercent, isQuoteExpired, railBadgeLabel, shortShieldedAddress } from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";

const SLIPPAGE_PRESETS_BPS = [30, 50, 100, 200] as const;
const RAIL_OPTIONS: Array<{ value: ShieldedBridgeRail | "auto"; label: string }> = [
  { value: "auto", label: "Auto (CoW / Across)" }, { value: "cow", label: "CoW Protocol" },
  { value: "across", label: "Across Protocol" }, { value: "cctp", label: "Circle CCTP" },
];

export function ShieldedPrivateSwapPanel({
  chains, activeChainId, transportMode, onlineAllowed, sidecarVerified, canSend, onCompleted, onAnnounce,
}: {
  chains: SupportedChainInfoDto[]; activeChainId: ShieldedChainId; transportMode: TransportMode;
  onlineAllowed: boolean; sidecarVerified: boolean; canSend: boolean; onCompleted?: () => void; onAnnounce: (msg: string) => void;
}) {
  const sourceChains = useMemo(() => chains.filter((c) => c.hasNativeRailgunPool && c.enabled), [chains]);
  const destChains = useMemo(() => chains.filter((c) => c.enabled), [chains]);
  const [sourceChainId, setSourceChainId] = useState<ShieldedChainId>(() => sourceChains.some((c) => c.chainId === activeChainId) ? activeChainId : (sourceChains[0]?.chainId ?? 1));
  const [destChainId, setDestChainId] = useState<ShieldedChainId>(8453);
  const [sellToken, setSellToken] = useState("USDC");
  const [buyToken, setBuyToken] = useState("ETH");
  const [sellAmount, setSellAmount] = useState("100");
  const [maxSlippageBps, setMaxSlippageBps] = useState(50);
  const [preferredRail, setPreferredRail] = useState<ShieldedBridgeRail | "auto">("auto");
  const [recipient, setRecipient] = useState("");
  const [quoteResp, setQuoteResp] = useState<PrivateSwapQuoteResponseDto | null>(null);
  const [receipt, setReceipt] = useState<PrivateSwapExecuteResponseDto | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  const idPrefix = useId(), prevActiveRef = useRef(activeChainId);

  const quote = quoteResp?.quote ?? null, verification = quoteResp?.verification ?? null;
  const { nowUnix, secondsLeft } = useQuoteCountdown(quote?.expiresAtUnix);
  const expired = quote ? isQuoteExpired(quote.expiresAtUnix, nowUnix) : false;
  const sourceTokens = chains.find((c) => c.chainId === sourceChainId)?.supportedTokens ?? ["USDC", "ETH", "WETH"];
  const destTokens = chains.find((c) => c.chainId === destChainId)?.supportedTokens ?? ["ETH", "USDC", "USDC.e"];
  const swapHints = useMemo(() => (quote ? evaluatePhase3SwapHints({
    sellAmountDecimal: quote.sellAmountDecimal, sellSymbol: quote.sellTokenSymbol,
    sourceChainId: quote.sourceChainId, destinationChainId: quote.destinationChainId,
    transportMode, hasIsolatedTorCircuit: Boolean(quote.isolatedTorCircuitId), priceImpactBps: quote.priceImpactBps,
  }) : []), [quote, transportMode]);

  const quoteAct = useAsyncAction(async () => {
    setReceipt(null); setConfirmed(false); setQuoteResp(null);
    const resp = await shieldedWalletIpc.privateSwapQuote({
      sourceChainId, destinationChainId: destChainId, sellTokenSymbol: sellToken, sellTokenAddress: null,
      buyTokenSymbol: buyToken, buyTokenAddress: null, sellAmountDecimal: sellAmount.trim(),
      maxSlippageBps, preferredRail: preferredRail === "auto" ? null : preferredRail, recipientAddress: recipient.trim() || null,
    });
    setQuoteResp(resp);
    if (resp.verification) onAnnounce(resp.verification.approved ? "Verified private swap quote ready for review" : "Swap quote blocked by local fail-closed verifier");
  });
  const execAct = useAsyncAction(async () => {
    if (!quote || !verification?.approved || expired || !confirmed) return;
    const res = await shieldedWalletIpc.privateSwapExecute({ quoteId: quote.quoteId, exactQuoteSha256: quote.exactQuoteSha256, isolatedTorCircuitId: quote.isolatedTorCircuitId });
    setQuoteResp(null); setReceipt(res); setConfirmed(false); onCompleted?.(); onAnnounce(`Private swap submitted (${res.status})`);
  });
  const invalidateQuote = () => { setQuoteResp(null); setReceipt(null); setConfirmed(false); quoteAct.clearError(); execAct.clearError(); };
  useEffect(() => {
    if (prevActiveRef.current === activeChainId) return;
    prevActiveRef.current = activeChainId;
    if (sourceChains.some((c) => c.chainId === activeChainId)) { setSourceChainId(activeChainId); invalidateQuote(); }
  }, [activeChainId, sourceChains]);

  const errorMsg = execAct.error ?? quoteAct.error, canCheck = Boolean(verification?.approved && !expired && canSend);

  return (
    <div className="space-y-4">
      <SectionCard title="Verified Private Swaps" className="p-5 space-y-4"
        subtitle="Swap or bridge from your RAILGUN shielded pool via CoW Protocol, Across, or Circle CCTP. Every quote is independently checked against Chainlink oracle freshness, slippage ceilings, EIP-55 checksums, and Tor circuit isolation before signing."
        actions={<StatusPill tone="neutral" icon={<ArrowLeftRight aria-hidden="true" className="h-3 w-3" />}>CoW · Across · CCTP</StatusPill>}>
        <form onSubmit={(e) => { e.preventDefault(); if (!quoteAct.busy) void quoteAct.run(); }} className="space-y-3.5">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <FormRow label="Source shielded pool" htmlFor={`${idPrefix}-src-chain`}>
              <select id={`${idPrefix}-src-chain`} className="cloak-input w-full" disabled={execAct.busy} value={sourceChainId} onChange={(e) => { setSourceChainId(Number(e.target.value) as ShieldedChainId); invalidateQuote(); }}>
                {sourceChains.map((c) => <option key={c.chainId} value={c.chainId}>{c.name} (Native RAILGUN)</option>)}
              </select>
            </FormRow>
            <FormRow label="Destination chain" htmlFor={`${idPrefix}-dst-chain`}>
              <select id={`${idPrefix}-dst-chain`} className="cloak-input w-full" disabled={execAct.busy} value={destChainId} onChange={(e) => { setDestChainId(Number(e.target.value) as ShieldedChainId); invalidateQuote(); }}>
                {destChains.map((c) => <option key={c.chainId} value={c.chainId}>{c.name} ({c.availableRails.map(railBadgeLabel).join(", ")})</option>)}
              </select>
            </FormRow>
            <FormRow label="Sell asset" htmlFor={`${idPrefix}-sell-token`}>
              <select id={`${idPrefix}-sell-token`} className="cloak-input w-full" disabled={execAct.busy} value={sellToken} onChange={(e) => { setSellToken(e.target.value); invalidateQuote(); }}>
                {sourceTokens.map((sym) => <option key={sym} value={sym}>{sym}</option>)}
              </select>
            </FormRow>
            <FormRow label="Receive asset" htmlFor={`${idPrefix}-buy-token`}>
              <select id={`${idPrefix}-buy-token`} className="cloak-input w-full" disabled={execAct.busy} value={buyToken} onChange={(e) => { setBuyToken(e.target.value); invalidateQuote(); }}>
                {destTokens.map((sym) => <option key={sym} value={sym}>{sym}</option>)}
              </select>
            </FormRow>
            <FormRow label={`Amount to swap (${sellToken})`} htmlFor={`${idPrefix}-amount`}>
              <input id={`${idPrefix}-amount`} type="text" inputMode="decimal" autoComplete="off" spellCheck={false} disabled={execAct.busy} value={sellAmount} onChange={(e) => { setSellAmount(e.target.value); invalidateQuote(); }} placeholder="100" className="cloak-input w-full font-mono-cloak tabular-nums" />
            </FormRow>
            <FormRow label="Preferred settlement rail" htmlFor={`${idPrefix}-rail`}>
              <select id={`${idPrefix}-rail`} className="cloak-input w-full" disabled={execAct.busy} value={preferredRail} onChange={(e) => { setPreferredRail(e.target.value as ShieldedBridgeRail | "auto"); invalidateQuote(); }}>
                {RAIL_OPTIONS.map((opt) => <option key={opt.value} value={opt.value}>{opt.label}</option>)}
              </select>
            </FormRow>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
            <fieldset className="flex flex-wrap items-center gap-1.5" disabled={execAct.busy}>
              <legend className="sr-only">Maximum slippage tolerance</legend>
              <span className="text-[12px] font-medium mr-1 text-sec">Max slippage:</span>
              <PresetChips options={SLIPPAGE_PRESETS_BPS} selected={maxSlippageBps} format={formatBpsPercent} onSelect={(bps) => { setMaxSlippageBps(bps); invalidateQuote(); }} />
              <span className="text-[11px] text-muted">(hard cap 3.00%)</span>
            </fieldset>
            <div className="flex-1 min-w-[200px] max-w-[320px]">
              <label htmlFor={`${idPrefix}-recipient`} className="sr-only">Optional destination address (EIP-55 checked)</label>
              <input id={`${idPrefix}-recipient`} type="text" autoComplete="off" spellCheck={false} disabled={execAct.busy} value={recipient} onChange={(e) => { setRecipient(e.target.value); invalidateQuote(); }} placeholder="Optional 0x recipient (defaults to shielded pool)" className="cloak-input w-full font-mono-cloak text-[12px]" />
            </div>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
            <p className="text-[11.5px] text-muted">Quoting never signs or broadcasts a transaction.</p>
            <button type="submit" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!onlineAllowed || !sidecarVerified || quoteAct.busy || execAct.busy || !sellAmount.trim()}>
              {quoteAct.busy ? <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : <RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />}
              <span>{quoteAct.busy ? "Checking quote…" : "Review verified quote"}</span>
            </button>
          </div>
        </form>
      </SectionCard>

      {errorMsg && <AlertBanner tone="err" role="alert"><span>{errorMsg}</span></AlertBanner>}
      {quoteResp?.status === "unavailable" && (
        <section role="status" className="cloak-card p-4 flex items-start gap-2.5 text-[12.5px] text-sec">
          <Info aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" /><p>{quoteResp.reason ?? "Private swap quoting is unavailable in this cloak-wallet build."}</p>
        </section>
      )}

      {quote && verification && (
        <ShieldedQuoteReviewCard ariaLabel="Verified swap quote review" approved={verification.approved} expired={expired} secondsLeft={secondsLeft}
          titles={{ expired: "Quote expired — request a fresh quote", approved: "Independently verified on this PC", blocked: "Blocked by fail-closed quote verifier" }}
          approvedDetail={<>SHA-256: {quote.exactQuoteSha256.slice(0, 16)}…{verification.oracleDeviationBps !== null ? ` · Oracle spread ${formatBpsPercent(verification.oracleDeviationBps)}` : ""}</>}
          reasons={verification.reasons} confirmLabel={`I verified the minimum received (${quote.minBuyAmountDecimal} ${quote.buyTokenSymbol}) and Chainlink rate`}
          confirmed={confirmed} onConfirmedChange={setConfirmed} canCheck={canCheck} canConfirm={Boolean(canCheck && confirmed && onlineAllowed && sidecarVerified && !execAct.busy)}
          executing={execAct.busy} busyLabel="Submitting…" actionLabel="Confirm private swap" onExecute={() => void execAct.run()}>
          <MetricStrip cols="grid-cols-1 sm:grid-cols-2" items={[
            { label: "Settlement venue & route", value: `${railBadgeLabel(quote.rail)} · ${chainDisplayName(quote.sourceChainId)} → ${chainDisplayName(quote.destinationChainId)}` },
            { label: "Isolated Tor circuit", value: quote.isolatedTorCircuitId ? `Isolated (${quote.isolatedTorCircuitId})` : "Not isolated (direct)", mono: Boolean(quote.isolatedTorCircuitId) },
            { label: "Expected output", value: `${quote.expectedBuyAmountDecimal} ${quote.buyTokenSymbol}`, mono: true },
            { label: "Minimum received (hard floor)", value: `${quote.minBuyAmountDecimal} ${quote.buyTokenSymbol}`, mono: true },
            { label: "Estimated fee", value: `${quote.feeDecimal} ${quote.sellTokenSymbol}`, mono: true },
            { label: "Slippage / price impact", value: `${formatBpsPercent(quote.slippageBps)} max · ${formatBpsPercent(quote.priceImpactBps)} impact`, mono: true },
            { label: `Chainlink oracle (${quote.chainlinkOracle.pairLabel})`, value: `${quote.chainlinkOracle.referenceRateDecimal} · feed ${shortShieldedAddress(quote.chainlinkOracle.feedAddress)}`, mono: true },
            { label: "Oracle freshness", value: `${Math.max(0, nowUnix - quote.chainlinkOracle.updatedAtUnix)}s old (heartbeat ${quote.chainlinkOracle.heartbeatSeconds}s)` },
          ]} />
          <PrivacyHintsList hints={swapHints} title="Privacy hints" />
        </ShieldedQuoteReviewCard>
      )}

      {receipt && (
        <AlertBanner tone="ok" role="status" title={`Private swap submitted (${receipt.status})`}>
          <p className="font-mono-cloak text-[11.5px] text-sec">Tx: {shortShieldedAddress(receipt.txHash)} · Quote SHA-256: {receipt.exactQuoteSha256.slice(0, 16)}…</p>
        </AlertBanner>
      )}
    </div>
  );
}
